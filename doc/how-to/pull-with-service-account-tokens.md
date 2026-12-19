# Pull with Service-Account Tokens

Let pods pull with their own service-account token instead of an
`imagePullSecret`, on a production cluster. The
[tutorial](../tutorials/pull-with-service-account-tokens.md) walks through the
same on kind.

## Prerequisites

- Kubernetes 1.34 or later
- Nodes running the kubelet as the systemd unit `kubelet`, on amd64 or arm64
- Control over the kubelet's flags, through node bootstrap. A managed node pool
  that does not let you set them cannot run a credential provider.
- The registry reachable from the nodes under its `hostnames`

## Step 1: Trust the Cluster's Tokens

```yaml
spec:
  hostnames: [cr.example.com]
  kubernetesOidc: {}
```

The defaults are the provider name `kube` and the audience `angos`. The
operator discovers the cluster's issuer from the API server. Set it when
discovery is not what you want:

```yaml
spec:
  kubernetesOidc:
    issuer: https://oidc.eks.eu-west-1.amazonaws.com/id/EXAMPLE
```

For an issuer at `kubernetes.default.svc`, angos reads the JWKS with its own
service-account token, through the ClusterRoleBinding the operator creates. For
any other issuer, such as a cloud provider's public one, angos fetches it
anonymously; set `jwksUri` if discovery does not find it.

Check that the registry is still `Configured`:

```bash
kubectl -n registry get registry angos -o jsonpath='{.status.conditions[?(@.type=="Configured")]}'
```

## Step 2: Grant Service Accounts

List them in the Repository's access policy, which must default to `deny`:

```yaml
spec:
  accessPolicy:
    default: deny
    serviceAccounts:
      - namespace: production          # every service account of production
      - namespace: staging
        name: app                      # only staging's app
```

Each entry becomes a rule that lets its service accounts pull, and only pull.
See [what it renders](../reference/rendered-configuration.md#service-account-rules).

The global policy must also let OIDC identities through `get-api-version` and
`get-token`, and defer to the repository with `has_repository_policy()`.

### Let Teams Grant Their Own

Instead of listing every team's service accounts, let the namespaces you choose
ask for pulls themselves, with a
[RepositoryBinding](../reference/repository-binding.md). Select them in the
Repository, by a label only cluster admins can set on a namespace:

```yaml
spec:
  accessPolicy:
    default: deny
    bindingNamespaceSelector:
      matchLabels: { angos.dev/pulls-from: registry-angos }
```

```bash
kubectl label namespace production angos.dev/pulls-from=registry-angos
```

A team then grants its own service accounts, in its own namespace. The
operator's install aggregates the permission to the `admin` and `edit` roles:

```yaml
apiVersion: angos.dev/v1alpha1
kind: RepositoryBinding
metadata:
  name: team-app
  namespace: production
spec:
  registryRef: { namespace: registry, name: angos }
  repository: team/app
  serviceAccounts: [app]
```

```bash
kubectl -n production get repositorybinding team-app
```

`Rendered` means its service accounts may pull; `NotAllowed` means the
Repository does not select the namespace. To stop accepting bindings from a
namespace, remove its label: its grants go with the next reconcile. Cap how
many bindings a namespace can make with a ResourceQuota on
`count/repositorybindings.angos.dev`.

## Step 3: Install the Provider

Pick a release of
[angos-kubelet-credential-provider](https://github.com/project-angos/angos-kubelet-credential-provider/releases),
download both binaries, and verify their signatures:

```bash
VERSION=v1.0.0
for arch in amd64 arm64; do
  asset=angos-credential-provider-linux-$arch
  curl -sfLO https://github.com/project-angos/angos-kubelet-credential-provider/releases/download/$VERSION/$asset
  curl -sfLO https://github.com/project-angos/angos-kubelet-credential-provider/releases/download/$VERSION/$asset.cosign.bundle
  cosign verify-blob --bundle $asset.cosign.bundle \
    --certificate-identity-regexp '^https://github.com/project-angos/angos-kubelet-credential-provider/' \
    --certificate-oidc-issuer https://token.actions.githubusercontent.com $asset
  sha256sum $asset
done
```

Roll it out to a few nodes first, since each one's kubelet restarts. Label
them:

```bash
kubectl label node node-1 angos.dev/credential-provider=true
```

```yaml
apiVersion: angos.dev/v1alpha1
kind: CredentialProvider
metadata:
  name: angos
spec:
  version: v1.0.0
  checksums:
    amd64: f3e8db5f2995c41beef965476ef0cd7f0c129b5edc71a49a640cd995083f1d97
    arm64: 3a2e1543cdcec97ff89f7985482ac626c1f1b27a727c666c4cae5780359155ff
  configPath: /etc/kubernetes/angos-credential-provider.yaml
  nodeSelector:
    angos.dev/credential-provider: "true"
```

Install Jobs run one node at a time. Follow them:

```bash
kubectl get credentialprovider angos --watch
kubectl -n angos-system get jobs -l app.kubernetes.io/instance=angos
```

Once `READY` is `True`, label the remaining nodes, or remove `nodeSelector`.

### Without `configPath`

If node bootstrap writes the kubelet configuration itself, leave `configPath`
out and copy the file from the ConfigMap the status names:

```bash
kubectl get credentialprovider angos -o jsonpath='{.status.configMap}'
kubectl -n angos-system get configmap angos-credential-provider-angos \
  -o jsonpath='{.data.credential-provider-config\.yaml}'
```

It changes whenever a matching Registry's `hostnames` do.

### Tainted Nodes

By default the Jobs tolerate every taint. With `tolerations` set, a node with a
taint they do not tolerate is skipped rather than waited for.

## Step 4: Set the Kubelet Flags

In node bootstrap, for every node:

```
--image-credential-provider-config=/etc/kubernetes/angos-credential-provider.yaml
--image-credential-provider-bin-dir=/var/lib/kubelet/credential-providers
```

The installer restarts the kubelet only when it changed one of the two files; a
node that gets its flags later needs its own kubelet restart.

The kubelet exits at startup if the configuration file or the binary these flags
name is missing, and the operator installs only on ready nodes. A new node whose
bootstrap sets the flags before the files exist therefore never becomes ready,
and is never installed to. For nodes that join later, such as an autoscaled
pool, have node bootstrap put both files in place itself, from the release and
from the ConfigMap the status names; the CredentialProvider then keeps them
current.

## Step 5: Pull Through a containerd Mirror Too

A containerd mirror keeps the image's own name, so a pod pulling `nginx:1.27`
through an angos mirror of Docker Hub asks for credentials under `docker.io`.
Serve that host as well:

```yaml
spec:
  extraRegistries: [docker.io]
```

See [Mirror an Upstream Registry](mirror-an-upstream-registry.md).

## Check

Run a pod with a granted service account and no `imagePullSecrets`:

```bash
kubectl -n production run pull-check --image=cr.example.com/team/app:1.0 \
  --overrides='{"spec":{"serviceAccountName":"app"}}' --restart=Never
kubectl -n production get events --field-selector involvedObject.name=pull-check
```

`Pulled` means it worked. A `401` means the registry refused the request:
either the kubelet sent no token, because it did not run the provider (check
its flags, and `journalctl -u kubelet` on the node), or the policy does not
grant the account (check the rule, and that `audience` matches on both sides).

## Pods That Talk to the Registry Themselves

A pod pushing images, such as a build job, can sign in with a projected token of
the audience `angos`, as username `kube`:

```yaml
spec:
  containers:
    - name: build
      volumeMounts:
        - { name: angos-token, mountPath: /var/run/secrets/angos, readOnly: true }
  volumes:
    - name: angos-token
      projected:
        sources:
          - serviceAccountToken: { audience: angos, expirationSeconds: 3600, path: token }
```

```bash
docker login cr.example.com --username kube --password-stdin < /var/run/secrets/angos/token
```

## Remove It

Remove the kubelet flags from node bootstrap and restart the kubelets, then
delete the CredentialProvider. The binary and configuration stay on the nodes,
unused.
