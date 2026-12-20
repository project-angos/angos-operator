# Registry

An angos registry: its server Deployment and Service and, as configured, its
storage volume, job workers, scanner and maintenance CronJobs. The operator
renders its configuration into the ConfigMap `<name>-config-registry`.

| Property    | Value                                  |
| ----------- | -------------------------------------- |
| API version | `angos.dev/v1alpha1`                   |
| Scope       | Namespaced                             |
| Short name  | `areg`                                 |
| Categories  | `angos`                                |
| Columns     | `Ready`, `Replicas`, `Endpoint`, `Age` |

```bash
kubectl get registries      # or: kubectl get areg, kubectl get angos
```

## Spec

| Field             | Type                                                                                                             | Default                              | Description                                                                                 |
| ----------------- | ---------------------------------------------------------------------------------------------------------------- | ------------------------------------ | ------------------------------------------------------------------------------------------- |
| `image`           | string                                                                                                           | `ghcr.io/project-angos/angos:1.14.0` | The angos image, 1.14.0 or later, run by the server, workers, maintenance jobs and scanner. |
| `imagePullPolicy` | string                                                                                                           | Kubernetes' default                  | Pull policy of the server, worker and maintenance containers.                               |
| `replicas`        | int                                                                                                              | `1`                                  | Server replicas. More than one on filesystem storage needs a `ReadWriteMany` volume.        |
| `hostnames`       | [string]                                                                                                         | `[]`                                 | Public host names, with a port where it is not 443. See [Host names](#host-names).          |
| `logLevel`        | string                                                                                                           | `info`                               | `RUST_LOG` of every angos container.                                                        |
| `resources`       | [ResourceRequirements](https://kubernetes.io/docs/reference/kubernetes-api/workload-resources/pod-v1/#resources) | none                                 | Of the server container and of every maintenance job.                                       |
| `pod`             | [PodSettings](#podsettings)                                                                                      | none                                 | Applied to every pod of this registry.                                                      |
| `service`         | [ServiceSettings](#servicesettings)                                                                              | none                                 | The Service `<name>`.                                                                       |
| `storage`         | [Storage](#storage)                                                                                              | none                                 | Blob storage. Omit it to write `blob_store` in `config` instead.                            |
| `tls`             | [Tls](#tls)                                                                                                      | none                                 | TLS terminated by angos.                                                                    |
| `tokenService`    | [TokenService](#tokenservice)                                                                                    | none                                 | Enables `[auth.token_service]`.                                                             |
| `kubernetesOidc`  | [KubernetesOidc](#kubernetesoidc)                                                                                | none                                 | Trusts this cluster's service-account tokens.                                               |
| `workers`         | [[WorkerPool](#workerpool)]                                                                                      | `[]`                                 | `angos worker` pools.                                                                       |
| `scanner`         | [Scanner](#scanner)                                                                                              | none                                 | A managed `angos scanner` service.                                                          |
| `maintenance`     | [Maintenance](#maintenance)                                                                                      | none                                 | Scheduled `prune`, `scrub` and `reconcile` runs.                                            |
| `config`          | object                                                                                                           | none                                 | Any further angos configuration, in angos' own keys. See [`config`](#config).               |

### Host names

`hostnames` are used in three places:

- The `.dockerconfigjson` of every generated [Identity](identity.md) signs in to
  each of them, and to the in-cluster Service `<name>.<namespace>.svc:8000`.
- Under `tls`, the [scanner](#scanner) pulls from `https://<hostnames[0]>`.
- A [CredentialProvider](credential-provider.md) whose provider name and
  audience match `kubernetesOidc` hands tokens to them.

### PodSettings

| Field               | Type         | Description                                                 |
| ------------------- | ------------ | ----------------------------------------------------------- |
| `annotations`       | map          | Added to every pod.                                         |
| `labels`            | map          | Added to every pod.                                         |
| `nodeSelector`      | map          |                                                             |
| `tolerations`       | [Toleration] |                                                             |
| `affinity`          | Affinity     | Replaces the default affinity, see below.                   |
| `priorityClassName` | string       |                                                             |
| `imagePullSecrets`  | [string]     | Names of Secrets to pull the angos and scanner images with. |

On filesystem storage, worker and maintenance pods carry a required pod affinity
to a server pod of the same registry on the same node, so a `ReadWriteOnce`
volume can serve them all. Setting `affinity` replaces it.

### ServiceSettings

| Field         | Type   | Default     | Description                                               |
| ------------- | ------ | ----------- | --------------------------------------------------------- |
| `type`        | string | `ClusterIP` | `ClusterIP`, `NodePort` or `LoadBalancer`.                |
| `annotations` | map    |             | Added to the Service, such as a load balancer's settings. |
| `nodePort`    | int    | allocated   | Node port of a `NodePort` or `LoadBalancer` Service.      |

The Service always exposes port 8000, named `http`.

### Storage

Set exactly one of `fs` and `s3`. The operator replaces `blob_store` as a whole,
so `config` cannot add a second backend. It does not set `metadata_store`.

#### `fs`

A PersistentVolumeClaim `<name>-data` mounted at `/var/lib/angos`, rendered as
`blob_store.fs.root_dir = "/var/lib/angos"`. The claim is not deleted with the
Registry. The server Deployment uses the `Recreate` strategy, since a surge pod
on another node could not attach a `ReadWriteOnce` volume.

| Field              | Type     | Default               | Description                     |
| ------------------ | -------- | --------------------- | ------------------------------- |
| `size`             | string   | required              | Requested size, such as `50Gi`. |
| `storageClassName` | string   | the cluster's default |                                 |
| `accessModes`      | [string] | `[ReadWriteOnce]`     |                                 |

#### `s3`

Rendered as `blob_store.s3`.

| Field               | Type   | Default  | Description                                                                                         |
| ------------------- | ------ | -------- | --------------------------------------------------------------------------------------------------- |
| `endpoint`          | string | required | Such as `https://s3.eu-west-1.amazonaws.com`.                                                       |
| `bucket`            | string | required |                                                                                                     |
| `region`            | string | required |                                                                                                     |
| `keyPrefix`         | string | none     | `key_prefix`.                                                                                       |
| `credentialsSecret` | string | required | A Secret with the keys `access-key-id` and `secret-key`. A rotated value applies without a restart. |

### Tls

Rendered as `server.tls`, which the operator replaces as a whole. The Service
then speaks HTTPS, and `status.endpoint` starts with `https://`.

| Field        | Type                     | Default        | Description                                                                                                      |
| ------------ | ------------------------ | -------------- | ---------------------------------------------------------------------------------------------------------------- |
| `secretName` | string                   | required       | A `kubernetes.io/tls` Secret (`tls.crt`, `tls.key`), such as one cert-manager renews. angos reloads it in place. |
| `clientCa`   | [KeyRef](#keyref)        | none           | CA bundle client certificates are validated against; enables mTLS.                                               |
| `clientAuth` | `optional` or `required` | angos' default | Whether a client certificate is required.                                                                        |

`clientAuth: required` needs `clientCa`, excludes a `scanner` (which cannot
present a certificate), and turns the server's probes into TCP checks, since the
kubelet presents no client certificate.

### KeyRef

A key of a Secret or of a ConfigMap. Set exactly one of `secret` and
`configMap`.

| Field       | Type   | Description                                                      |
| ----------- | ------ | ---------------------------------------------------------------- |
| `secret`    | string | Rendered as `{ from_secret = "<secret>", key = "<key>" }`.       |
| `configMap` | string | Rendered as `{ from_configmap = "<configMap>", key = "<key>" }`. |
| `key`       | string | Required.                                                        |

### TokenService

Rendered as `auth.token_service`.

| Field        | Type          | Default        | Description                                                                                                                                                                         |
| ------------ | ------------- | -------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `realm`      | string        | angos' default | Absolute token URL advertised to clients, ending in `/token`.                                                                                                                       |
| `ttlSecs`    | int           | angos' default | Token lifetime.                                                                                                                                                                     |
| `signingKey` | `{name, key}` | generated      | A Secret key holding a base64 HMAC key of at least 32 bytes. When omitted, the operator generates 32 random bytes into `<name>-generated`, key `token-signing-key`, and keeps them. |

### KubernetesOidc

Rendered as `auth.oidc.<providerName>`.

| Field          | Type   | Default    | Description                                                                                                                        |
| -------------- | ------ | ---------- | ---------------------------------------------------------------------------------------------------------------------------------- |
| `providerName` | string | `kube`     | The `[auth.oidc]` section name, and the username a credential provider presents.                                                   |
| `audience`     | string | `angos`    | `required_audience`: the audience tokens must carry.                                                                               |
| `issuer`       | string | discovered | The `iss` of this cluster's tokens. When omitted, the operator reads it from the API server's `/.well-known/openid-configuration`. |
| `jwksUri`      | string | see below  |                                                                                                                                    |

The section always sets `server_ca_bundle` to the pod's service-account CA. For
an issuer whose host is `kubernetes.default.svc` or under it, it also sets
`bearer_token_file` to the pod's service-account token, and `jwks_uri` defaults
to `<issuer>/openid/v1/jwks`. For any other issuer, angos discovers the JWKS
anonymously unless `jwksUri` is set.

The operator binds `system:service-account-issuer-discovery` to the registry's
service account with the ClusterRoleBinding
`angos-issuer-discovery-<namespace>-<name>`, and removes it when the Registry is
deleted or `kubernetesOidc` is removed.

### WorkerPool

One Deployment `<name>-worker-<pool>` running `angos worker`. Any pool sets
`global.job_queue`, so the server stops draining the queues itself.

| Field          | Type                                      | Default        | Description                      |
| -------------- | ----------------------------------------- | -------------- | -------------------------------- |
| `name`         | string                                    | required       | Suffix of the Deployment name.   |
| `queues`       | [`cache`, `replication`, `scan`, `index`] | all            | Each becomes `--queue <queue>`.  |
| `replicas`     | int                                       | `1`            | Ignored under `autoscaling`.     |
| `pollInterval` | string                                    | angos' default | `--poll-interval`, such as `1s`. |
| `resources`    | ResourceRequirements                      | none           |                                  |
| `autoscaling`  | [Autoscaling](#autoscaling)               | none           | A KEDA ScaledObject.             |

#### Autoscaling

A KEDA `ScaledObject` `<name>-worker-<pool>` with one Prometheus trigger. The
Deployment then has no `replicas`, which KEDA owns.

| Field               | Type   | Default   | Description                                          |
| ------------------- | ------ | --------- | ---------------------------------------------------- |
| `minReplicas`       | int    | `0`       | The pool scales to zero while its queues are empty.  |
| `maxReplicas`       | int    | required  |                                                      |
| `prometheusAddress` | string | required  | A Prometheus that scrapes the registry's `/metrics`. |
| `threshold`         | int    | `10`      | Pending jobs per replica.                            |
| `query`             | string | see below |                                                      |

The default query is
`sum(angos_job_queue_pending{namespace="<namespace>",queue=~"<queues>"})`, where
`<queues>` joins the pool's queues with `|`, or is `.*` when it has none.

### Scanner

A Deployment, Service and ConfigMap `<name>-scanner`, `<name>-scanner` and
`<name>-scanner-config`, running `angos scanner <engine>` with the scanner
binary mounted from its own image. Needs Kubernetes 1.35 or later, for image
volumes.

| Field                | Type                 | Default                                          | Description                                                            |
| -------------------- | -------------------- | ------------------------------------------------ | ---------------------------------------------------------------------- |
| `engine`             | `grype` or `trivy`   | required                                         |                                                                        |
| `image`              | string               | `anchore/grype:latest` or `aquasec/trivy:latest` | Image holding the scanner binary, mounted read-only at `/opt/scanner`. |
| `replicas`           | int                  | `1`                                              |                                                                        |
| `maxConcurrentScans` | int ≥ 1              | angos' default                                   | `scanner.max_concurrent_scans`.                                        |
| `registryUrl`        | string               | see below                                        | Where the scanner pulls images from.                                   |
| `resources`          | ResourceRequirements | none                                             |                                                                        |

`registryUrl` defaults to the Service over HTTP, `http://<name>.<namespace>.svc:8000`,
and under `tls` to `https://<hostnames[0]>`.

The Registry's document gains `global.scan` with the scanner's URL and a
generated token, an identity `angos-scanner` with a generated password, and read
rules for it. See [Rendered Configuration](rendered-configuration.md#the-scanners-grants).

### Maintenance

One CronJob `<name>-<job>` for each job set.

| Field                  | CronJob                        | Command                       |
| ---------------------- | ------------------------------ | ----------------------------- |
| `prune`                | `<name>-prune`                 | `angos prune`                 |
| `scrub`                | `<name>-scrub`                 | `angos scrub`                 |
| `reconcileReplication` | `<name>-reconcile-replication` | `angos reconcile replication` |
| `reconcileScan`        | `<name>-reconcile-scan`        | `angos reconcile scan`        |
| `reconcileIndex`       | `<name>-reconcile-index`       | `angos reconcile index`       |

Each takes:

| Field      | Type     | Default  | Description                                                          |
| ---------- | -------- | -------- | -------------------------------------------------------------------- |
| `schedule` | string   | required | Cron schedule, such as `"45 * * * *"`.                               |
| `suspend`  | bool     | `false`  |                                                                      |
| `args`     | [string] | `[]`     | Appended to the command, such as `["-u", "24h"]` or `["--dry-run"]`. |

Every CronJob has `concurrencyPolicy: Forbid`, keeps one successful and three
failed Jobs, a starting deadline of 600 seconds, a `backoffLimit` of 1, and
`restartPolicy: OnFailure`.

### `config`

A free-form table of angos configuration, with angos' own snake_case keys, such
as `global`, `ui`, `auth.oidc`, `event_webhook`, `cache`, `observability` or
`repository`. It is merged into the Registry's document as angos merges
sources: tables merge, scalars and arrays are replaced.

It overrides the operator's defaults, but not the keys the typed fields above
own. A string value may be `{ from_secret: NAME, key: KEY }` or
`{ from_configmap: NAME, key: KEY }`; the operator grants the registry read on
exactly the Secrets referenced.

See [Rendered Configuration](rendered-configuration.md) for the precedence, the
defaults and the owned keys.

## Validation

The CRD's schema carries these rules, so the API server rejects a Registry
that breaks one at `kubectl apply`, with the field's path and the rule's
message:

| Field                   | Rule                                                                      |
| ----------------------- | ------------------------------------------------------------------------- |
| `spec.storage`          | Sets exactly one of `fs` and `s3`.                                        |
| `spec.tls`              | `clientAuth: required` comes with `clientCa`.                             |
| Every [KeyRef](#keyref) | Names exactly one of `secret` and `configMap`.                            |
| `spec`                  | `tls.clientAuth: required` does not come with a `scanner`.                |
| `spec`                  | Under `tls`, a `scanner` comes with `hostnames` or `scanner.registryUrl`. |

The operator checks the rest when it renders the Registry, and reports a
failure as `Configured: False`: see
[Validation](rendered-configuration.md#validation).

## Status

| Field                | Type        | Description                                                                   |
| -------------------- | ----------- | ----------------------------------------------------------------------------- |
| `observedGeneration` | int         |                                                                               |
| `conditions`         | [Condition] | See below.                                                                    |
| `readyReplicas`      | int         | Ready server replicas.                                                        |
| `endpoint`           | string      | In-cluster URL, `http://<name>.<namespace>.svc:8000`, `https://` under `tls`. |
| `repositories`       | int         | Repositories whose configuration is live.                                     |
| `identities`         | int         | Identities whose configuration is live.                                       |

### Conditions

| Type         | Status  | Reason        | Meaning                                                                                                                  |
| ------------ | ------- | ------------- | ------------------------------------------------------------------------------------------------------------------------ |
| `Configured` | `True`  | `Rendered`    | Every document was rendered and written.                                                                                 |
| `Configured` | `False` | `Invalid`     | The Registry's own configuration was refused; the message says why. Nothing was written, and everything stays as it was. |
| `Ready`      | `True`  | `Available`   | At least one server replica is ready.                                                                                    |
| `Ready`      | `False` | `Unavailable` | No server replica is ready.                                                                                              |

While `Configured` is `False`, `Ready` keeps its last value.

Each change of a condition's status or reason is also recorded as an
[Event](operator.md#events) on the Registry.

## Example

See [`deploy/samples/registry.yaml`](../../deploy/samples/registry.yaml) for a
registry with every feature.
