# Operator

The `angos-operator` binary, its deployment and its permissions.

## Commands

| Command                  | Description                                                                      |
| ------------------------ | -------------------------------------------------------------------------------- |
| `angos-operator`         | Runs the Registry and CredentialProvider controllers until `SIGTERM`.            |
| `angos-operator crds`    | Prints the four CustomResourceDefinitions, as JSON documents separated by `---`. |
| `angos-operator install` | The install Job of a CredentialProvider. Not meant to be run by hand.            |

## Environment

| Variable        | Default        | Description                                                                                                       |
| --------------- | -------------- | ----------------------------------------------------------------------------------------------------------------- |
| `RUST_LOG`      | `info`         | Log filter, such as `debug` or `angos_operator=debug,kube=info`. Logs are JSON, one object per line.              |
| `POD_NAMESPACE` | `angos-system` | Where CredentialProvider install Jobs and ConfigMaps go. `deploy/operator.yaml` sets it from the pod's namespace. |

The install Job's container reads `VERSION`, `SHA256_AMD64`, `SHA256_ARM64`,
`BASE_URL`, `BIN_DIR`, `CONFIG_PATH` and `CONFIG`, which the operator sets from
the CredentialProvider.

## Timing

| What                                                            | Interval   |
| --------------------------------------------------------------- | ---------- |
| Registry resync, which also picks up a rotated `passwordSecret` | 5 minutes  |
| CredentialProvider resync                                       | 5 minutes  |
| Retry after a failed reconcile                                  | 30 seconds |
| Install Job deadline                                            | 10 minutes |
| A failed install Job kept for its logs, then retried            | 1 hour     |

## What Triggers a Reconcile

| Controller         | Watches                                                                                                                                                                                                                                |
| ------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Registry           | Registries; Repositories, RepositoryBindings and Identities, mapped to the Registry they name; Deployments, Services, CronJobs, ConfigMaps, Secrets and Roles it owns; namespaces, on a change of labels, which re-runs every Registry |
| CredentialProvider | CredentialProviders; Jobs and ConfigMaps it owns; every Registry, which re-runs every CredentialProvider; nodes, on a change of boot ID, readiness, labels or taints                                                                   |

A change to a Secret the operator does not own, such as a `passwordSecret`,
triggers nothing: it applies at the next resync.

## Deployment

[`deploy/operator.yaml`](../../deploy/operator.yaml) installs:

| Kind                            | Name                                                                            |
| ------------------------------- | ------------------------------------------------------------------------------- |
| Namespace                       | `angos-system`                                                                  |
| ServiceAccount                  | `angos-operator`                                                                |
| ClusterRole, ClusterRoleBinding | `angos-operator`                                                                |
| ClusterRoleBinding              | `angos-operator-issuer-discovery`, to `system:service-account-issuer-discovery` |
| ClusterRole                     | `angos-repository-binder`, aggregated to `admin` and `edit`: RepositoryBindings |
| Deployment                      | `angos-operator`                                                                |

The Deployment runs one replica with the `Recreate` strategy, since there is no
leader election. The container runs as UID 65532, with a read-only root
filesystem and no capabilities, requesting 50m CPU and 64 MiB, limited to 256
MiB.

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

- A rotated `passwordSecret` applies at the next resync, within five minutes,
  or as soon as the Identity changes.
- The operator runs as a single replica, without leader election.
- The operator does not run `angos validate`. A reload angos rejects shows only
  in the registry's log, as `Failed to reload the configuration`, while angos
  keeps the previous configuration.
- Nothing uninstalls the credential provider from nodes.
