# Pull Images with Service-Account Tokens

In this tutorial you let pods pull from your registry with no password and no
`imagePullSecret`: the kubelet presents the token of the pod's own service
account, and the registry's policy decides by the account's name.

It continues the cluster of [Your First Registry](your-first-registry.md), and
takes about ten minutes.

## What You'll Learn

By the end of this tutorial, you will have:

- Made the registry trust this cluster's service-account tokens
- Allowed one service account to pull from a repository
- Installed the kubelet credential provider on the node with a
  `CredentialProvider`
- Watched one pod pull and another be refused

## Prerequisites

- The cluster, registry and pushed image of [Your First Registry](your-first-registry.md),
  up to and including Step 6
- `curl` and `shasum`

## Step 1: Trust the Cluster's Tokens

Add `kubernetesOidc` to the Registry:

```bash
kubectl -n registry patch registry angos --type merge -p '{"spec":{"kubernetesOidc":{}}}'
```

An empty `kubernetesOidc` takes every default: the provider is named `kube`, and
a token must carry the audience `angos`. The operator asked the API server for
its token issuer and rendered it. See for yourself:

```bash
kubectl -n registry get configmap angos-config-registry -o jsonpath='{.data.config\.toml}'
```

Among the other sections:

```toml
[auth.oidc.kube]
bearer_token_file = "/var/run/secrets/kubernetes.io/serviceaccount/token"
issuer = "https://kubernetes.default.svc.cluster.local"
jwks_uri = "https://kubernetes.default.svc.cluster.local/openid/v1/jwks"
required_audience = "angos"
server_ca_bundle = "/var/run/secrets/kubernetes.io/serviceaccount/ca.crt"
```

## Step 2: Allow One Service Account

A token proves which service account sent it, in its `sub` claim. Create a file
named `demo.yaml` that lets the account `puller` of the `default` namespace read
from `demo`:

```yaml
apiVersion: angos.dev/v1alpha1
kind: Repository
metadata:
  name: demo
  namespace: registry
spec:
  registry: angos
  accessPolicy:
    default: deny
    rules:
      - "identity.username == 'alice'"
      - >-
        identity.oidc != null && identity.oidc.provider_name == 'kube' &&
        identity.oidc.claims['sub'] == 'system:serviceaccount:default:puller' &&
        request.action in ['get-manifest', 'get-blob']
```

```bash
kubectl apply -f demo.yaml
kubectl -n registry get repository demo
```

`REASON` is `Rendered`.

## Step 3: Install the Credential Provider

The kubelet pulls a pod's image before the pod has a filesystem, so it cannot
read the pod's token from it. It asks a credential provider plugin instead, and
the plugin has to be on the node. A `CredentialProvider` puts it there.

The operator installs a binary only if it matches a checksum you give. Download
the release for both architectures and compute them:

```bash
for arch in amd64 arm64; do
  curl -sfL -o provider-$arch \
    https://github.com/project-angos/angos-kubelet-credential-provider/releases/download/v1.0.0/angos-credential-provider-linux-$arch
  shasum -a 256 provider-$arch
done
```

```
f3e8db5f2995c41beef965476ef0cd7f0c129b5edc71a49a640cd995083f1d97  provider-amd64
3a2e1543cdcec97ff89f7985482ac626c1f1b27a727c666c4cae5780359155ff  provider-arm64
```

Create a file named `credential-provider.yaml`:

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
  installerImage: localhost/angos-operator:dev
```

`installerImage` is the operator image you built, which also does the
installing. Apply it and watch:

```bash
kubectl apply -f credential-provider.yaml
kubectl get credentialprovider angos --watch
```

Within half a minute `READY` turns `True`. Press Ctrl+C, and read the status:

```bash
kubectl get credentialprovider angos -o jsonpath='{.status}'
```

```json
{"conditions":[{"message":"installed on 1 of 1 nodes","reason":"Installed","status":"True","type":"Ready",...}],
 "configMap":"angos-system/angos-credential-provider-angos",
 "installed":{"angos-tutorial-control-plane":"0399d9df34b51acf"},
 "registries":["localhost:30500"]}
```

The provider serves `localhost:30500`: the `hostnames` of every Registry that
has `kubernetesOidc`. A Job ran on the node, wrote the binary and the kubelet's
configuration, restarted the kubelet, and was removed. Look at what it left:

```bash
docker exec angos-tutorial-control-plane cat /etc/kubernetes/angos-credential-provider.yaml
```

```yaml
apiVersion: kubelet.config.k8s.io/v1
kind: CredentialProviderConfig
providers:
  - name: angos-credential-provider
    matchImages: ["localhost:30500"]
    defaultCacheDuration: "0s"
    apiVersion: credentialprovider.kubelet.k8s.io/v1
    args: ["--provider", "kube", "--registry", "localhost:30500"]
    tokenAttributes:
      serviceAccountTokenAudience: "angos"
      cacheType: Token
      requireServiceAccount: true
```

## Step 4: Point the Kubelet at It

The kubelet reads that file only if its flags say so. On a real cluster node
bootstrap sets them; here you set them by hand. While you are on the node, also
tell containerd that `localhost:30500` speaks plain HTTP:

```bash
docker exec -i angos-tutorial-control-plane sh -s <<'EOF'
sed -i 's|"$| --image-credential-provider-config=/etc/kubernetes/angos-credential-provider.yaml --image-credential-provider-bin-dir=/var/lib/kubelet/credential-providers"|' \
  /var/lib/kubelet/kubeadm-flags.env
mkdir -p /etc/containerd/certs.d/localhost:30500
cat > /etc/containerd/certs.d/localhost:30500/hosts.toml <<'HOSTS'
server = "http://localhost:30500"
[host."http://localhost:30500"]
  capabilities = ["pull", "resolve"]
HOSTS
systemctl restart kubelet
EOF
kubectl wait --for=condition=Ready node --all
```

## Step 5: Pull from a Pod

Create two service accounts: `puller`, which the policy names, and `stranger`,
which it does not.

```bash
kubectl create serviceaccount puller
kubectl create serviceaccount stranger
```

Create a file named `pods.yaml` with one pod for each:

```yaml
apiVersion: v1
kind: Pod
metadata:
  name: puller
spec:
  serviceAccountName: puller
  containers:
    - name: alpine
      image: localhost:30500/demo/alpine:3.22
      command: [sleep, infinity]
---
apiVersion: v1
kind: Pod
metadata:
  name: stranger
spec:
  serviceAccountName: stranger
  containers:
    - name: alpine
      image: localhost:30500/demo/alpine:3.22
      command: [sleep, infinity]
```

```bash
kubectl apply -f pods.yaml
kubectl get pods --watch
```

```
NAME       READY   STATUS             RESTARTS   AGE
puller     1/1     Running            0          20s
stranger   0/1     ImagePullBackOff   0          20s
```

`stranger` alternates between `ErrImagePull` and `ImagePullBackOff`. Neither pod
has an `imagePullSecret`. Find out why `stranger` was refused:

```bash
kubectl get events --field-selector involvedObject.name=stranger,reason=Failed
```

```
... unexpected status from HEAD request to http://localhost:30500/v2/demo/alpine/manifests/3.22: 401 Unauthorized
```

The kubelet sent the registry the token of `stranger`, and the policy does not
name that account.

## What You've Built

Pods on this cluster now pull from your registry as themselves. There is no
shared password to leak or rotate: each pull carries a short-lived token of the
pod's service account, and repository policies grant by account.

Delete the cluster when you are done:

```bash
kind delete cluster --name angos-tutorial
docker logout localhost:30500
rm provider-amd64 provider-arm64
```

## What's Next?

- [Pull with Service-Account Tokens in Production](../how-to/pull-with-service-account-tokens.md): node bootstrap, staged rollout, mirrors
- [The Credential Provider](../explanation/credential-provider.md): why it is installed the way it is
- [Configure Repositories](../how-to/configure-repositories.md): policies for real teams
