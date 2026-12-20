# Troubleshoot

Find out why a resource is not doing what you asked.

## Start with the Status

```bash
kubectl get angos -A
```

Every kind reports a `Ready` condition; a Registry also reports `Configured`.
The reason says what kind of problem it is, and the message says which:

```bash
kubectl -n registry get repository team-app -o jsonpath='{.status.conditions[0].message}'
kubectl -n registry get registry angos -o jsonpath='{range .status.conditions[*]}{.type}={.status} {.reason}: {.message}{"\n"}{end}'
```

Each change of a condition's status or reason is also recorded as an Event, a
`Warning` when the condition is `False`. Events show when a resource turned
bad, and what it reported then:

```bash
kubectl -n registry describe repository team-app
kubectl events -A --types=Warning
```

## `kubectl apply` Rejects a Resource

The CRDs' schemas carry the checks that need only the resource's own fields,
so the API server rejects a resource that fails one before the operator sees
it:

```
The Repository "team-app" is invalid: spec.accessPolicy: Invalid value: serviceAccounts and bindingNamespaceSelector need a deny default: under allow, a matching rule denies
```

The path names the field and the message names the rule. See the validation
rules of the [Registry](../reference/registry.md#validation) and the
[Repository](../reference/repository.md#validation).

## A Registry Reports `Configured: False`

Reason `Invalid`. The Registry's own configuration was refused, and the operator
changed nothing: every object, Repositories' and Identities' included, stays as
it was. The message names the problem, such as:

| Message                                                      | Fix                                                                                                          |
| ------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------ |
| `spec.storage sets exactly one of fs and s3`                 | Remove one.                                                                                                  |
| `tls.clientAuth required needs tls.clientCa`                 | Add `clientCa`.                                                                                              |
| `the scanner cannot present a client certificate; ...`       | Use `clientAuth: optional`, or drop the scanner.                                                             |
| `under TLS the scanner pulls by host name; ...`              | Set `hostnames` or `scanner.registryUrl`.                                                                    |
| `the cluster's service-account issuer is unknown; ...`       | Set `kubernetesOidc.issuer`; the operator could not discover it.                                             |
| `global.job_queue stops the server draining its queues; ...` | Add a worker pool, or remove `global.job_queue`.                                                             |
| `spec.config: ... conflicts with ...`                        | A name in `spec.config`, such as a repository or identity, is taken by a Repository or Identity. Rename one. |
| `... is not CEL: ...`                                        | Fix the rule at the path given.                                                                              |

The CRD rejects the first four at `kubectl apply`; they show here only for a
Registry stored before the CRD carried those rules.

## A Registry Reports `Ready: False`

Reason `Unavailable`: no server pod is ready.

```bash
kubectl -n registry get pods -l app.kubernetes.io/component=server
kubectl -n registry describe pod -l app.kubernetes.io/component=server
kubectl -n registry logs deployment/angos
```

- **Readiness probe fails with 401.** The global access policy denies
  `readyz`. Add `request.action in ['healthz', 'readyz', 'metrics']`.
- **Pod pending.** On filesystem storage, check the claim:
  `kubectl -n registry get pvc angos-data`.
- **angos exits at startup.** Its log names the setting.

## A Repository or Identity Reports `Invalid` or `Conflict`

The previous version, if any, is still in effect.

- `Invalid`: the message lists every error, with its path in the configuration.
  See [Validation](../reference/rendered-configuration.md#validation).
- `Conflict`: the message names the other document, as
  `<registry>-config-repository-<name>`. The older resource keeps the name.
  Rename one, or delete the older one; the newer one is then accepted at the
  next pass.

An Identity with `passwordSecret` also reports `Invalid` when the Secret or key
is missing.

## A Repository or Identity Has No Status

Its `spec.registry` names no Registry in its namespace. They must be in the same
namespace.

## A Change Does Not Apply

The resource reports `Rendered`, but angos behaves as before.

1. Check the ConfigMap holds the change:
   ```bash
   kubectl -n registry get configmap angos-config-repository-team-app -o jsonpath='{.data.config\.toml}'
   ```
2. Check angos accepted it:
   ```bash
   kubectl -n registry logs deployment/angos | grep -i 'reload'
   ```
   `Failed to reload the configuration` means angos refused the merged
   configuration, which the operator's checks did not catch. angos keeps the
   previous one, for every resource, until the cause is fixed. The log line says
   what it refused.

## A Login Fails

```bash
curl -s -o /dev/null -w '%{http_code}\n' -u "ci:$PASSWORD" https://cr.example.com/v2/
```

- `401` for every identity: the global access policy does not allow
  `get-api-version` (and `get-token`, with a token service) to signed-in
  identities.
- `401` for one identity: check its `READY`, and that the password is the one in
  `status.secretName`.

## A CredentialProvider Is Not `Installed`

| Reason          | Means                                                                                                                    | Do                                  |
| --------------- | ------------------------------------------------------------------------------------------------------------------------ | ----------------------------------- |
| `NoRegistries`  | No Registry has `hostnames` and a `kubernetesOidc` with this provider name and audience, and `extraRegistries` is empty. | Add them.                           |
| `NoNodes`       | No ready node matches `nodeSelector` and tolerates its taints.                                                           | Check the labels and `tolerations`. |
| `Installing`    | Jobs are still running, one node at a time.                                                                              | Wait.                               |
| `InstallFailed` | An install Job failed; the message names it.                                                                             | Read its log, below.                |

```bash
kubectl -n angos-system logs job/angos-credential-provider-<digest>
```

| Log                                | Fix                                                              |
| ---------------------------------- | ---------------------------------------------------------------- |
| `no checksum configured for ...`   | Add the node's architecture to `checksums`.                      |
| `... has sha256 ..., expected ...` | The checksum or `version` is wrong.                              |
| `no kubelet unit on this node`     | The node does not run the kubelet as the systemd unit `kubelet`. |
| `unsupported architecture`         | Only amd64 and arm64 are supported.                              |

A failed Job is kept for an hour, then retried.

## Pods Still Need a Pull Secret

The provider is installed, but pulls are anonymous:

- The kubelet flags are not set: check `ps -o args -C kubelet` on the node.
- The image's host is not in `status.registries`.
- The node's kubelet got its flags after the install, and was not restarted
  since.

## A New Node Never Becomes Ready

Its kubelet log reads `Failed to register CRI auth plugins ... no such file or
directory`: node bootstrap set the credential provider flags, but the files they
name are not there yet, and the operator installs only on ready nodes. Have
node bootstrap write the binary and configuration itself. See
[Pull with Service-Account Tokens](pull-with-service-account-tokens.md#step-4-set-the-kubelet-flags).

## Read the Operator's Log

The replica holding the Lease `angos-operator` leads; the other only waits for
it:

```bash
kubectl -n angos-system logs "$(kubectl -n angos-system get lease angos-operator -o jsonpath='{.spec.holderIdentity}')"
```

Logs are JSON. Set `RUST_LOG=debug` on the Deployment for more. A failing
reconcile logs `registry reconcile failed` or `credential provider reconcile
failed`, and retries every 30 seconds.
