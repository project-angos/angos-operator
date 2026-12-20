# Operator

The `angos-operator` binary, its deployment and its permissions.

## Commands

| Command                  | Description                                                                                                                           |
| ------------------------ | ------------------------------------------------------------------------------------------------------------------------------------- |
| `angos-operator`         | Serves metrics and probes, and runs the Registry and CredentialProvider controllers while it holds the leader Lease, until `SIGTERM`. |
| `angos-operator crds`    | Prints the five CustomResourceDefinitions, as JSON documents separated by `---`.                                                      |
| `angos-operator install` | The install Job of a CredentialProvider. Not meant to be run by hand.                                                                 |

## Environment

| Variable        | Default        | Description                                                                                                                             |
| --------------- | -------------- | --------------------------------------------------------------------------------------------------------------------------------------- |
| `RUST_LOG`      | `info`         | Log filter, such as `debug` or `angos_operator=debug,kube=info`. Logs are JSON, one object per line.                                    |
| `POD_NAMESPACE` | `angos-system` | Where CredentialProvider install Jobs and ConfigMaps go, and the leader Lease. `deploy/operator.yaml` sets it from the pod's namespace. |
| `POD_NAME`      | none, required | This replica's identity in the leader Lease. `deploy/operator.yaml` sets it from the pod's name.                                        |

The install Job's container reads `VERSION`, `SHA256_AMD64`, `SHA256_ARM64`,
`BASE_URL`, `BIN_DIR`, `CONFIG_PATH` and `CONFIG`, which the operator sets from
the CredentialProvider.

## Timing

| What                                                                      | Interval   |
| ------------------------------------------------------------------------- | ---------- |
| Registry resync, a backstop to the watches                                | 5 minutes  |
| CredentialProvider resync                                                 | 5 minutes  |
| Retry after a failed reconcile                                            | 30 seconds |
| Install Job deadline                                                      | 10 minutes |
| A failed install Job kept for its logs, then retried                      | 1 hour     |
| Leader Lease duration: how long a standby waits for a Lease no one renews | 15 seconds |
| Leader Lease renewal, and a standby's attempt to take it                  | 2 seconds  |
| A leader that has not renewed for this long exits                         | 10 seconds |

## What Triggers a Reconcile

| Controller         | Watches                                                                                                                                                                                                                                                                                                                             |
| ------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Registry           | Registries; Repositories, RepositoryBindings and Identities, mapped to the Registry they name; Deployments, Services, CronJobs, ConfigMaps, Secrets and Roles it owns; namespaces, on a change of labels, which re-runs every Registry; Secrets, by metadata only, mapped to the Registry of each Identity whose password one holds |
| CredentialProvider | CredentialProviders; Jobs and ConfigMaps it owns; every Registry, which re-runs every CredentialProvider; nodes, on a change of boot ID, readiness, labels or taints                                                                                                                                                                |

A password Secret, an Identity's `passwordSecret` or its generated
`<name>-credentials`, applies within seconds of a change. angos follows every
other Secret the configuration references by itself.

## Leader Election

Every replica competes for the Lease `angos-operator`
(`coordination.k8s.io/v1`) in `POD_NAMESPACE`, under its `POD_NAME`. Only the
holder runs the controllers; the others serve metrics and probes, and try to
take the Lease every 2 seconds. A standby takes it once no one holds it, or
once its holder has not renewed it for 15 seconds, as told by the standby's
clock against the Lease's `renewTime`.

The leader exits with status 1 when another replica holds the Lease, or when
it has not renewed it for 10 seconds, so that it stops before a standby may
take it. Its container restarts as a standby. On `SIGTERM` the leader finishes
its reconciles and exits without releasing the Lease, so a standby takes over
within 15 seconds.

```bash
kubectl -n angos-system get lease angos-operator -o jsonpath='{.spec.holderIdentity}'
```

## Metrics and Probes

Every replica serves on port 8080, named `metrics`:

| Path       | Answers                                                  |
| ---------- | -------------------------------------------------------- |
| `/metrics` | Prometheus text format                                   |
| `/healthz` | `200` while the process serves HTTP; the liveness probe  |
| `/readyz`  | `200` while the process serves HTTP; the readiness probe |

Neither probe depends on leading, or a standby would never be ready, and a
rollout would wait for it. A leader that loses the Lease exits instead of
failing a probe.

| Metric                                      | Type      | Labels                 | Description                                                                                        |
| ------------------------------------------- | --------- | ---------------------- | -------------------------------------------------------------------------------------------------- |
| `angos_operator_reconciles_total`           | counter   | `controller`, `result` | Reconciles. `controller` is `registry` or `credential_provider`; `result` is `success` or `error`. |
| `angos_operator_reconcile_duration_seconds` | histogram | `controller`           | How long reconciles take, with Prometheus' default buckets, 5 ms to 10 s.                          |
| `angos_operator_leader`                     | gauge     |                        | 1 while this replica holds the leader Lease, 0 otherwise.                                          |

A standby reports only `angos_operator_leader`. A Registry's reconcile covers
its Repositories, Identities and RepositoryBindings. A refused configuration is
a `success`, reported in a status; an `error` is a reconcile that failed, such
as on an API error, and is retried after 30 seconds. See
[Scrape the Metrics](../how-to/install-the-operator.md#scrape-the-metrics).

## Deployment

[`deploy/operator.yaml`](../../deploy/operator.yaml) installs:

| Kind                            | Name                                                                            |
| ------------------------------- | ------------------------------------------------------------------------------- |
| Namespace                       | `angos-system`                                                                  |
| ServiceAccount                  | `angos-operator`                                                                |
| ClusterRole, ClusterRoleBinding | `angos-operator`                                                                |
| ClusterRoleBinding              | `angos-operator-issuer-discovery`, to `system:service-account-issuer-discovery` |
| ClusterRole                     | `angos-repository-binder`, aggregated to `admin` and `edit`: RepositoryBindings |
| Role, RoleBinding               | `angos-operator`, in `angos-system`: the leader Lease                           |
| Deployment                      | `angos-operator`                                                                |

The Deployment runs two replicas with the `RollingUpdate` strategy: one leads,
the other stands by. It sets `POD_NAMESPACE` and `POD_NAME` from the pod,
exposes port 8080 as `metrics`, and probes `/healthz` for liveness and `/readyz`
for readiness. It has no PodDisruptionBudget: while no replica leads, the
registries keep serving, and only reconciles wait. The container runs as UID
65532, with a read-only root filesystem and no capabilities, requesting 50m CPU
and 64 MiB, limited to 256 MiB.

## Permissions

| API group                   | Resources                                                              | Verbs                                  | For                                                                    |
| --------------------------- | ---------------------------------------------------------------------- | -------------------------------------- | ---------------------------------------------------------------------- |
| `angos.dev`                 | the five kinds                                                         | get, list, watch, patch, update        | Reconciling, and finalizers                                            |
| `angos.dev`                 | their `/status`                                                        | get, patch, update                     | Status                                                                 |
| `angos.dev`                 | `/finalizers` of all but RepositoryBindings                            | update                                 | Owner references that block deletion                                   |
| core                        | configmaps, secrets, services, serviceaccounts, persistentvolumeclaims | all but deletecollection               | Registry objects                                                       |
| `apps`                      | deployments                                                            | all but deletecollection               | Server, workers, scanner                                               |
| `batch`                     | cronjobs, jobs                                                         | all but deletecollection               | Maintenance; install Jobs                                              |
| core                        | nodes, namespaces                                                      | get, list, watch                       | Install targets; the labels `bindingNamespaceSelector` matches         |
| `rbac.authorization.k8s.io` | roles, rolebindings, clusterroles, clusterrolebindings                 | all but deletecollection               | Registry Roles; issuer discovery; audience grants                      |
| `rbac.authorization.k8s.io` | clusterroles `system:service-account-issuer-discovery`                 | bind                                   | Issuer-discovery bindings                                              |
| core                        | `*`                                                                    | request-serviceaccounts-token-audience | Granting it to `system:nodes`, which RBAC requires the granter to hold |
| `keda.sh`                   | scaledobjects                                                          | all but deletecollection               | Worker autoscaling                                                     |
| `events.k8s.io`             | events                                                                 | create, patch                          | [Events](#events)                                                      |
| `coordination.k8s.io`       | leases, in `angos-system` only                                         | get, create, update                    | Leader election                                                        |

## Events

Each time a condition of a Registry, Repository, Identity, RepositoryBinding or
CredentialProvider changes status or reason, the operator records one Event on
that resource, with the reporting controller `angos-operator`:

| Field  | Value                                                                       |
| ------ | --------------------------------------------------------------------------- |
| Type   | `Warning` when the condition is `False`, `Normal` when it is `True`.        |
| Reason | The condition's reason, such as `Invalid`, `NotAllowed` or `InstallFailed`. |
| Action | The condition's type: `Ready`, or `Configured` on a Registry.               |
| Note   | The condition's message, cut to 1 kB.                                       |

A change of message alone, or a pass that changes nothing, records none. A
CredentialProvider is cluster-scoped: its Events are in the `default`
namespace, as a node's are. An Event the API server refuses is logged as
`recording an event failed`, and not retried.

## Images

| Image          | Default                                          | Set by                                   |
| -------------- | ------------------------------------------------ | ---------------------------------------- |
| Operator       | `ghcr.io/project-angos/angos-operator:<version>` | `deploy/operator.yaml`                   |
| angos          | `ghcr.io/project-angos/angos:1.14.0`             | `Registry.spec.image`                    |
| Scanner engine | `anchore/grype:latest`, `aquasec/trivy:latest`   | `Registry.spec.scanner.image`            |
| Installer      | The operator image of the operator's version     | `CredentialProvider.spec.installerImage` |

Release images are multi-arch (`linux/amd64`, `linux/arm64`) and signed with
cosign, keyless, by the repository's CI workflow.

## Requirements

| Requirement                                    | For                                                                       |
| ---------------------------------------------- | ------------------------------------------------------------------------- |
| angos 1.14.0 or later                          | Everything: Kubernetes configuration sources and `from_secret` references |
| Kubernetes 1.34 or later                       | Everything                                                                |
| Kubernetes 1.35 or later                       | `Registry.spec.scanner`, which mounts the engine as an image volume       |
| KEDA                                           | `workers[].autoscaling`                                                   |
| A systemd kubelet, flags set by node bootstrap | `CredentialProvider`                                                      |

## Limitations

- The operator does not run `angos validate`. A reload angos rejects shows only
  in the registry's log, as `Failed to reload the configuration`, while angos
  keeps the previous configuration.
- Nothing uninstalls the credential provider from nodes.
