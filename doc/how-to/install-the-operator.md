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
Namespace, the namespaces of the ServiceAccount, the Role, the RoleBinding and
the Deployment, and the subjects of the RoleBinding and both
ClusterRoleBindings in `operator.yaml` before applying it.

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

Two replicas run; the one holding the Lease `angos-operator` leads, and logs
`leading`. Read its log:

```bash
kubectl -n angos-system get pods -l app.kubernetes.io/name=angos-operator
kubectl -n angos-system logs "$(kubectl -n angos-system get lease angos-operator -o jsonpath='{.spec.holderIdentity}')"
kubectl get crd | grep angos.dev
```

The five CRDs are `registries`, `repositories`, `repositorybindings`,
`identities` and `credentialproviders`. `kubectl get angos -A` lists every
resource of all five.

## Scrape the Metrics

Every replica serves Prometheus metrics on its port `metrics`, 8080, at
`/metrics`. With the Prometheus Operator, a PodMonitor selects them:

```yaml
apiVersion: monitoring.coreos.com/v1
kind: PodMonitor
metadata:
  name: angos-operator
  namespace: angos-system
spec:
  selector:
    matchLabels:
      app.kubernetes.io/name: angos-operator
  podMetricsEndpoints:
    - port: metrics
```

A Prometheus that discovers pods by annotation instead needs these on the pod
template:

```bash
kubectl -n angos-system patch deployment angos-operator --type merge -p \
  '{"spec":{"template":{"metadata":{"annotations":{"prometheus.io/scrape":"true","prometheus.io/port":"8080"}}}}}'
```

The standby reports only `angos_operator_leader 0`. To alert when no replica
leads, use `sum(angos_operator_leader) < 1`. The metrics are listed in
[Operator](../reference/operator.md#metrics-and-probes).

## Upgrade

Apply the new release's CRDs, then the operator:

```bash
VERSION=v0.2.0
kubectl apply --server-side -f https://github.com/project-angos/angos-operator/releases/download/$VERSION/crds.yaml
kubectl apply -f https://github.com/project-angos/angos-operator/releases/download/$VERSION/operator.yaml
```

The operator replaces its two replicas one at a time. While leadership moves,
for up to 15 seconds, no replica reconciles, but registries keep serving: the
operator is not in their request path. The new leader re-renders every
document, which changes nothing unless the new version renders differently.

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
