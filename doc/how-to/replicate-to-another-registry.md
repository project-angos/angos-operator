# Replicate to Another Registry

Copy every push, tag and delete of a repository to a second registry, such as
one in another region.

## On the Receiving Registry

Give the sender an identity, with a password you hold, and let it write the
repository:

```bash
kubectl -n registry create secret generic replicator-password --from-literal=password='...'
```

```yaml
apiVersion: angos.dev/v1alpha1
kind: Identity
metadata:
  name: replicator
  namespace: registry
spec:
  registry: angos
  passwordSecret: { name: replicator-password, key: password }
---
apiVersion: angos.dev/v1alpha1
kind: Repository
metadata:
  name: platform
  namespace: registry
spec:
  registry: angos
  accessPolicy:
    default: deny
    rules: ["identity.username == 'replicator'"]
```

## On the Sending Registry

Store the same credentials with the keys `username` and `password`:

```bash
kubectl -n registry create secret generic replicator-eu --type kubernetes.io/basic-auth \
  --from-literal=username=replicator --from-literal=password='...'
```

Add a downstream to the repository:

```yaml
apiVersion: angos.dev/v1alpha1
kind: Repository
metadata:
  name: platform
  namespace: registry
spec:
  registry: angos
  accessPolicy:
    default: deny
    rules: ["identity.username == 'admin'"]
  downstreams:
    - name: eu-west
      url: https://cr-eu.example.com
      credentialsSecret: replicator-eu
      ca: { secret: cr-eu-ca, key: ca.crt }   # only for a private CA
      mode: event+reconcile
      namespaceFilter: ["^platform/.*"]
```

| `mode`            | Replicates                                                                      |
| ----------------- | ------------------------------------------------------------------------------- |
| `event+reconcile` | Each change as it happens, and whatever a reconcile finds missing. The default. |
| `event-only`      | Each change as it happens.                                                      |
| `reconcile-only`  | Only what a reconcile finds.                                                    |

## Reconcile on a Schedule

Events are delivered as jobs, and a downstream that was down catches up on the
next reconcile. Schedule one:

```yaml
spec:
  maintenance:
    reconcileReplication: { schedule: "0 3 * * *" }
```

Replication jobs are drained by the server, or by [workers](run-job-workers.md)
with the `replication` queue.

## Check

```bash
kubectl -n registry create job replicate-now --from=cronjob/angos-reconcile-replication
kubectl -n registry logs job/replicate-now
```

Push to the sending registry and pull from the receiving one. See
[Bi-Directional Replication](https://github.com/project-angos/angos/blob/main/doc/explanation/replication.md)
for conflicts between active-active peers, and why `prune` is unsafe there.
