# angos-operator

A Kubernetes operator for [angos](https://github.com/project-angos/angos) 1.14.0 or later. It runs
the registry and its workers, scanner and maintenance jobs, and renders their configuration from
four custom resources. It also installs the kubelet credential provider on nodes, so pods pull with
their own service-account token.

It is built on the Kubernetes-native configuration of angos 1.14. Each resource becomes one
ConfigMap labelled `angos.dev/config=<registry>`. angos merges every matching ConfigMap through
`configmap-selector:`, reads credentials by `{ from_secret = ..., key = ... }`, and reloads either
within a second, without a restart.

See the [documentation](doc/index.md): tutorials, how-to guides, reference and explanations.

## Resources

| Kind                 | Scope     | Renders                                                                                                                                                                                                                                                                                 |
| -------------------- | --------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `Registry`           | Namespace | The server Deployment and Service, storage, `[server]`, `[server.tls]`, `[auth.token_service]`, `[auth.oidc.<kube>]`, `[global.job_queue]` and worker Deployments, the `angos scanner` service and `[global.scan]`, maintenance CronJobs, and any other angos key through `spec.config` |
| `Repository`         | Namespace | One `[repository."<name>"]`: upstreams, downstreams, access, retention, scan and index policies, immutable tags, webhooks                                                                                                                                                               |
| `RepositoryBinding`  | Namespace | Pull rules for its namespace's service accounts, in a Repository of any namespace that selects it                                                                                                                                                                                       |
| `Identity`           | Namespace | One `[auth.identity.<name>]`, with a generated password and pull secret, or your own password                                                                                                                                                                                           |
| `CredentialProvider` | Cluster   | The node installer for `angos-credential-provider`, the kubelet's `CredentialProviderConfig`, and the node audience grant                                                                                                                                                               |

Repositories and Identities name their Registry in `spec.registry` and live in its namespace.
RepositoryBindings live in the namespace whose service accounts they grant, and name the Registry
and repository key they ask to pull from.

### How each angos primitive is covered

| angos                                                                                                               | Operator                                                                                                                        |
| ------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| `angos server`                                                                                                      | `Registry`: Deployment `<name>`, Service `<name>` on port 8000                                                                  |
| `angos worker [--queue ...]`                                                                                        | `Registry.spec.workers[]`: one Deployment per pool, optionally a KEDA `ScaledObject` on `angos_job_queue_pending`               |
| `angos scanner grype\|trivy`                                                                                        | `Registry.spec.scanner`: Deployment and Service, the scanner image as an image volume, a generated token and pull identity      |
| `angos prune`, `scrub`, `reconcile replication\|scan\|index`                                                        | `Registry.spec.maintenance`: one CronJob each                                                                                   |
| `blob_store.fs` / `blob_store.s3`                                                                                   | `Registry.spec.storage`: a PersistentVolumeClaim, or S3 with credentials from a Secret                                          |
| `server.tls` with mTLS                                                                                              | `Registry.spec.tls`: a `kubernetes.io/tls` Secret, reloaded when cert-manager renews it                                         |
| `auth.token_service`                                                                                                | `Registry.spec.tokenService`, with a generated signing key                                                                      |
| `auth.oidc` for this cluster                                                                                        | `Registry.spec.kubernetesOidc`: issuer discovered, JWKS read with the registry's own token, issuer-discovery ClusterRoleBinding |
| `auth.identity`                                                                                                     | `Identity`: Argon2id hash computed by the operator                                                                              |
| `repository.*` with `upstream`, `downstream`                                                                        | `Repository`                                                                                                                    |
| Anything else (`global.*`, `auth.oidc`, `auth.webhook`, `event_webhook`, `cache.redis`, `observability`, `ui`, ...) | `Registry.spec.config`, in angos' own keys                                                                                      |
| [angos-kubelet-credential-provider](https://github.com/project-angos/angos-kubelet-credential-provider)             | `CredentialProvider`                                                                                                            |

## Install

```bash
kubectl apply --server-side -f deploy/crds.yaml
kubectl apply -f deploy/operator.yaml
```

Then see [`deploy/samples/`](deploy/samples): a production-shaped Registry, hosted, pull-through and
replicated Repositories, Identities, and a CredentialProvider.

A minimal registry on S3:

```yaml
apiVersion: angos.dev/v1alpha1
kind: Registry
metadata: { name: angos, namespace: registry }
spec:
  storage:
    s3: { endpoint: https://s3.example.com, bucket: registry, region: us-east-1, credentialsSecret: registry-s3 }
  config:
    global:
      access_policy:
        default: deny
        rules:
          - "request.action in ['healthz', 'readyz', 'metrics']"
          - "request.action == 'get-api-version' && identity.username != null"
          - "has_repository_policy()"
---
apiVersion: angos.dev/v1alpha1
kind: Identity
metadata: { name: ci, namespace: registry }
spec: { registry: angos }
---
apiVersion: angos.dev/v1alpha1
kind: Repository
metadata: { name: apps, namespace: registry }
spec:
  registry: angos
  accessPolicy: { default: deny, rules: ["identity.username == 'ci'"] }
```

`kubectl get secret ci-credentials` then holds the `ci` password and a `.dockerconfigjson`.

## How the configuration is rendered

- **One document per resource.** A ConfigMap named `<registry>-config-registry`,
  `<registry>-config-repository-<name>` or `<registry>-config-identity-<name>`, holding
  `config.toml`. angos runs with `-c configmap-selector:angos.dev/config=<registry>`.
- **`spec.config` sits between defaults and what the operator owns.** It overrides the operator's
  defaults, but it cannot override the listener, storage, TLS, token-service key, scanner wiring or
  job queue that typed fields set.
- **One bad resource does not block the rest.** angos refuses a merged configuration if any part
  of it is invalid, and then keeps the previous one for everybody. So the operator checks each
  document before it is written: CEL rules parse, regexes compile, policy defaults are valid,
  webhook names exist, and a scan policy has a scanner. It also arbitrates the names each document
  takes: repository prefixes (`team` overlaps `team/app`), mirrored namespaces, usernames, identity
  tables and OIDC provider names. A refused resource keeps its last rendered version live and
  reports `Invalid` or `Conflict` on its `Ready` condition. The other resources keep applying.
- **Credentials are referenced, never copied.** The registry's Role grants `get/list/watch` on
  exactly the Secrets the rendered documents reference, including those in `spec.config`. It is
  updated before any document that needs it. The Role also grants read on every ConfigMap in the
  namespace, because the selector needs it.
- **Restarts only when angos needs one.** Pod templates carry a hash of the settings angos reads at
  startup (TLS on or off, storage backend, job queue, tracing sampling rate, and worker pool sizes
  for workers). Everything else reloads in place.

## Security notes

- Run each Registry in a namespace of its own. Anyone who can create a labelled ConfigMap there,
  or a Repository or Identity, can change what the registry allows.
- Generated passwords are 32 random alphanumerics. The operator stores only their Argon2id hash
  (angos' own parameters) where angos reads it, in `<registry>-generated`, alongside the
  resourceVersion of the password's Secret. It stores nothing derived from the password that would
  be cheaper to brute-force.
- The scanner gets a pull-only identity. The operator adds a read rule for it to every access
  policy that denies by default, and it may read only its own ConfigMap and Secret.
- `global.prune_orphan_namespaces` defaults to `false` under the operator, so deleting a
  Repository does not erase its images at the next `prune`. Set it to `true` in `spec.config` to
  restore angos' default.
- The data PersistentVolumeClaim of a filesystem registry is not deleted with the Registry.

## Kubelet credential provider

A `CredentialProvider` installs `angos-credential-provider` with one Job per node, in the
operator's namespace and from the operator's own image (`angos-operator install`). Nothing stays
running on the nodes. The Job downloads the pinned `version`, verifies its checksum, and writes the
binary to `binDir`. With `configPath` set, it also writes a `CredentialProviderConfig` there. It
restarts the kubelet with the node's `systemctl`, its only requirement on the node, and only when
one of the two changed.

The status records the install key each node was brought to: a digest of the install and of the
node's boot. A node that joins, is reimaged or reboots gets a new Job; after a reboot that costs a
checksum and no kubelet restart. Jobs run one node at a time, on ready nodes matching
`nodeSelector` whose taints `tolerations` allow. A failed Job is kept for an hour for its logs,
then retried.

The config matches the `hostnames` of every Registry whose `kubernetesOidc` uses the same provider
name and audience, plus `extraRegistries`. The provider also binds `system:nodes` to
`request-serviceaccounts-token-audience` for the audience: from Kubernetes 1.33, a kubelet may
otherwise request tokens only for audiences its pods already mount
(`ServiceAccountNodeAudienceRestriction`). The kubelet flags stay with node bootstrap:

```
--image-credential-provider-config=<configPath>
--image-credential-provider-bin-dir=/var/lib/kubelet/credential-providers
```

Kubernetes 1.34 or later is needed, where `tokenAttributes` is beta and enabled by default.

## Requirements

- angos 1.14.0 or later (the default image is `ghcr.io/project-angos/angos:1.14.0`).
- Kubernetes 1.34 or later; 1.35 or later for the scanner, which mounts its image as an image volume.
- KEDA, only for `workers[].autoscaling`.

## Limitations

- A rotated `passwordSecret` applies at the next resync, within five minutes, or as soon as the
  Identity changes.
- The operator runs as a single replica, without leader election.
- The operator checks what it can, but does not run `angos validate`, so angos remains the final
  judge: a rejected reload shows only in the registry's log, as `Failed to reload the
  configuration`, and angos keeps the previous configuration while it retries.

## Development

```bash
cargo test                       # rendering, arbitration, validation, object builders
cargo run -- crds > deploy/crds.yaml

docker build -t localhost/angos-operator:e2e .
test/e2e.sh                      # kind, end to end, including a kubelet pull with a pod's own token
ANGOS_IMAGE=localhost/angos:dev test/e2e.sh   # against a local build of ../angos instead
```

CI (`.github/workflows/ci.yaml`) runs the checks above and the kind e2e against the operator's default
angos image, `ghcr.io/project-angos/angos:1.14.0`, on every push and pull request. Pushes to `main` and version tags then publish a signed
multi-arch image to GHCR. A tag also creates a GitHub release carrying `deploy/crds.yaml` and
`deploy/operator.yaml`, after checking that `Cargo.toml` and `deploy/operator.yaml` are at the
tag's version.
