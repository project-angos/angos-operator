# Install the Operator

Install, upgrade and remove the operator on a cluster.

## Prerequisites

- Kubernetes 1.34 or later (1.35 or later to run a scanner)
- `kubectl` with cluster-admin rights: the operator creates ClusterRoles,
  ClusterRoleBindings and, for a CredentialProvider, privileged Jobs
- KEDA, only if you will autoscale workers

## Install a Release

Each release carries `crds.yaml` and `operator.yaml`. Apply the CRDs
server-side, then the operator:

```bash
VERSION=v0.1.0
kubectl apply --server-side -f https://github.com/project-angos/angos-operator/releases/download/$VERSION/crds.yaml
kubectl apply -f https://github.com/project-angos/angos-operator/releases/download/$VERSION/operator.yaml
kubectl -n angos-system rollout status deployment/angos-operator
```

The operator runs in the namespace `angos-system`. To use another one, edit the
Namespace, the ServiceAccount's and the Deployment's namespaces, and the
subjects of both ClusterRoleBindings in `operator.yaml` before applying it.

### Verify the Image

Release images are signed with cosign by the repository's CI workflow, keyless:

```bash
cosign verify ghcr.io/project-angos/angos-operator:${VERSION#v} \
  --certificate-identity-regexp '^https://github.com/project-angos/angos-operator/\.github/workflows/ci\.yaml@' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

This matters most if you will use a CredentialProvider, whose installer runs
this image privileged on every node.

## Install from Source

From a checkout, build the image, push it where the cluster can pull it, and
point the Deployment at it:

```bash
docker build -t registry.example.com/angos-operator:dev .
docker push registry.example.com/angos-operator:dev
kubectl apply --server-side -f deploy/crds.yaml
kubectl apply -f deploy/operator.yaml
kubectl -n angos-system set image deployment/angos-operator operator=registry.example.com/angos-operator:dev
```

The Dockerfile cross-compiles: add `--platform linux/amd64,linux/arm64` with
buildx for a multi-arch image. A CredentialProvider defaults its installer to
the release image of the operator's version, so set its `installerImage` to the
same image.

## Check It Runs

```bash
kubectl -n angos-system logs deployment/angos-operator
kubectl get crd | grep angos.dev
```

The five CRDs are `registries`, `repositories`, `repositorybindings`,
`identities` and `credentialproviders`. `kubectl get angos -A` lists every
resource of all five.

## Upgrade

Apply the new release's CRDs, then the operator:

```bash
VERSION=v0.2.0
kubectl apply --server-side -f https://github.com/project-angos/angos-operator/releases/download/$VERSION/crds.yaml
kubectl apply -f https://github.com/project-angos/angos-operator/releases/download/$VERSION/operator.yaml
```

The operator restarts with the `Recreate` strategy. Registries keep serving
while it does: the operator is not in their request path. Once it is back, it
re-renders every document, which changes nothing unless the new version renders
differently.

A CredentialProvider without `installerImage` moves to the new operator image,
which changes every node's install key, so each node runs one more install.
Since the files on the node are unchanged, that costs a checksum and no kubelet
restart.

To upgrade angos itself, change `Registry.spec.image`. See the
[angos upgrade notes](https://github.com/project-angos/angos/blob/main/doc/how-to/upgrade.md).

## Uninstall

Delete the resources while the operator still runs, so the Registries'
finalizer can remove their cluster-scoped bindings:

```bash
kubectl delete credentialproviders --all
kubectl delete registries,repositories,repositorybindings,identities --all-namespaces --all
kubectl delete -f https://github.com/project-angos/angos-operator/releases/download/$VERSION/operator.yaml
kubectl delete -f https://github.com/project-angos/angos-operator/releases/download/$VERSION/crds.yaml
```

What is left:

- Each filesystem Registry's PersistentVolumeClaim `<registry>-data`, and so its
  images. Delete it when you no longer need them.
- On each node a CredentialProvider installed to, the binary and the kubelet
  configuration. Remove the kubelet flags from node bootstrap first; the files
  are then inert.

If the operator is already gone and a Registry hangs in deletion, remove its
finalizer and its binding by hand:

```bash
kubectl -n registry patch registry angos --type json -p '[{"op":"remove","path":"/metadata/finalizers"}]'
kubectl delete clusterrolebinding angos-issuer-discovery-registry-angos
```
