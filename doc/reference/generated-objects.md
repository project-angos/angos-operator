# Generated Objects

Every object the operator creates, how it is named, and when it goes away.

## Labels

Every object made for a Registry carries:

| Label                          | Value                |
| ------------------------------ | -------------------- |
| `app.kubernetes.io/name`       | `angos`              |
| `app.kubernetes.io/instance`   | The Registry's name  |
| `app.kubernetes.io/component`  | See the tables below |
| `app.kubernetes.io/managed-by` | `angos-operator`     |
| `angos.dev/registry`           | The Registry's name  |

Configuration ConfigMaps also carry `angos.dev/config=<registry>`, the label
angos selects them by.

The operator deletes any object carrying `angos.dev/registry=<registry>` and
`app.kubernetes.io/managed-by=angos-operator` that it no longer wants, such as
the Deployment of a removed worker pool. Do not put both labels on objects of
your own.

## Annotations

| Annotation               | On                              | Value                                                                                                |
| ------------------------ | ------------------------------- | ---------------------------------------------------------------------------------------------------- |
| `angos.dev/claims`       | Configuration ConfigMaps        | The names the document takes, as JSON. See [Claims](rendered-configuration.md#claims).               |
| `angos.dev/restart-hash` | Server and worker pod templates | A digest of the settings angos reads at startup. See [Restarts](rendered-configuration.md#restarts). |
| `angos.dev/node`         | Install Jobs                    | The node the Job installs on.                                                                        |
| `angos.dev/install-key`  | Install Jobs                    | The install key the Job brings that node to.                                                         |

## Per Registry

In the Registry's namespace, owned by the Registry unless noted.

| Kind                              | Name                                                                                                              | Component       | When                                                       |
| --------------------------------- | ----------------------------------------------------------------------------------------------------------------- | --------------- | ---------------------------------------------------------- |
| Deployment                        | `<name>`                                                                                                          | `server`        | Always                                                     |
| Service                           | `<name>`                                                                                                          | `server`        | Always; port 8000                                          |
| ServiceAccount, Role, RoleBinding | `<name>`                                                                                                          | `server`        | Always                                                     |
| ConfigMap                         | `<name>-config-registry`                                                                                          | `config`        | Always                                                     |
| Secret                            | `<name>-generated`                                                                                                | `server`        | Always                                                     |
| PersistentVolumeClaim             | `<name>-data`                                                                                                     | `server`        | `storage.fs`; not owned, so kept                           |
| Deployment                        | `<name>-worker-<pool>`                                                                                            | `worker-<pool>` | Each worker pool                                           |
| ScaledObject (KEDA)               | `<name>-worker-<pool>`                                                                                            | `worker-<pool>` | Each pool with `autoscaling`                               |
| Deployment, Service               | `<name>-scanner`                                                                                                  | `scanner`       | `scanner`; port 8766                                       |
| ServiceAccount, Role, RoleBinding | `<name>-scanner`                                                                                                  | `scanner`       | `scanner`                                                  |
| ConfigMap                         | `<name>-scanner-config`                                                                                           | `scanner`       | `scanner`                                                  |
| Secret                            | `<name>-scanner`                                                                                                  | `scanner`       | `scanner`                                                  |
| CronJob                           | `<name>-prune`, `<name>-scrub`, `<name>-reconcile-replication`, `<name>-reconcile-scan`, `<name>-reconcile-index` | the job's name  | Each `maintenance` job set                                 |
| ClusterRoleBinding                | `angos-issuer-discovery-<namespace>-<name>`                                                                       | `server`        | `kubernetesOidc`; cluster-scoped, removed by the finalizer |

The server, workers and maintenance jobs run as the service account `<name>`;
the scanner as `<name>-scanner`.

### The Secret `<name>-generated`

| Key                             | Holds                                        | When                                |
| ------------------------------- | -------------------------------------------- | ----------------------------------- |
| `token-signing-key`             | 32 random bytes, base64                      | `tokenService` without `signingKey` |
| `identity-<identity>`           | The Argon2id hash of the Identity's password | Each rendered Identity              |
| `identity-<identity>.version`   | The resourceVersion of the password's Secret | Each rendered Identity              |
| `scanner-password-hash`         | The Argon2id hash of the scanner's password  | `scanner`                           |
| `scanner-password-hash.version` | The resourceVersion of `<name>-scanner`      | `scanner`                           |

### The Secret `<name>-scanner`

| Key        | Holds                                                   |
| ---------- | ------------------------------------------------------- |
| `token`    | The token the registry presents to the scanner service. |
| `password` | The scanner identity's password, for pulling.           |

Both are 32 random alphanumerics, generated once and kept.

## Per Repository

| Kind      | Name                                  | Owner          |
| --------- | ------------------------------------- | -------------- |
| ConfigMap | `<registry>-config-repository-<name>` | The Repository |

## Per Identity

| Kind      | Name                                                        | Owner        | When                |
| --------- | ----------------------------------------------------------- | ------------ | ------------------- |
| ConfigMap | `<registry>-config-identity-<name>`                         | The Identity | Always              |
| Secret    | `<name>-credentials`, type `kubernetes.io/dockerconfigjson` | The Identity | No `passwordSecret` |

The credentials Secret carries the labels `app.kubernetes.io/managed-by` and
`angos.dev/identity=<name>`. It is kept if `passwordSecret` is added later,
until the Identity is deleted.

## Per CredentialProvider

In the operator's namespace, or cluster-scoped, all owned by the
CredentialProvider. They carry `app.kubernetes.io/name=angos-credential-provider`,
`app.kubernetes.io/instance=<name>` and `app.kubernetes.io/managed-by=angos-operator`.

| Kind                            | Name                                                                      |
| ------------------------------- | ------------------------------------------------------------------------- |
| ConfigMap                       | `angos-credential-provider-<name>`, key `credential-provider-config.yaml` |
| ClusterRole, ClusterRoleBinding | `angos-credential-provider-<name>`                                        |
| Job                             | `angos-credential-provider-<digest>`, one per node and install key        |

## Deletion

| Deleted            | What goes                                                                                                                            | What stays                                                                                                                 |
| ------------------ | ------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------- |
| Registry           | Every object it owns, through garbage collection; the issuer-discovery ClusterRoleBinding, through the finalizer `angos.dev/cleanup` | The data PersistentVolumeClaim; its Repositories and Identities, with their ConfigMaps and credentials Secrets             |
| Repository         | Its ConfigMap; angos reloads without it                                                                                              | Its images: `prune` leaves the namespace to the global retention policy, unless `global.prune_orphan_namespaces` is `true` |
| Identity           | Its ConfigMap, its credentials Secret, and its hash at the next pass                                                                 |                                                                                                                            |
| CredentialProvider | Its ConfigMap, Jobs, ClusterRole and ClusterRoleBinding                                                                              | The binary and kubelet configuration on every node, and the kubelet flags                                                  |

Recreating a Registry under the same name in the same namespace picks its
Repositories and Identities up again.
