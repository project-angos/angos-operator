# Rendered Configuration

What the operator writes for angos, in what order, and what it checks first.

## Sources

The server, every worker and every maintenance job run angos with one source:

```
angos -c configmap-selector:angos.dev/config=<registry> <command>
```

angos merges every ConfigMap carrying that label, in name order, and reloads
within a second of a change to one of them or to a Secret they reference.

The scanner reads its own ConfigMap only:

```
angos -c configmap:<registry>-scanner-config/config.toml scanner <engine>
```

## Documents

One ConfigMap per resource, each holding the key `config.toml`:

| Resource   | ConfigMap                                      | Owner          |
| ---------- | ---------------------------------------------- | -------------- |
| Registry   | `<registry>-config-registry`                   | The Registry   |
| Repository | `<registry>-config-repository-<metadata.name>` | The Repository |
| Identity   | `<registry>-config-identity-<metadata.name>`   | The Identity   |

Each carries the label `angos.dev/config=<registry>` and the annotation
`angos.dev/claims`, the names it takes in the merged configuration.

angos also merges a ConfigMap with that label that the operator did not write.
The operator neither validates it, nor counts its names, nor grants the Secrets
it references.

## The Registry's Document

Built in three layers, each merged over the last as angos merges sources:
tables merge, scalars and arrays are replaced.

1. **The operator's defaults**, which `spec.config` may override:

| Key                              | Value   | Why                                                                                                      |
| -------------------------------- | ------- | -------------------------------------------------------------------------------------------------------- |
| `global.prune_orphan_namespaces` | `false` | A deleted Repository does not take its images with it at the next `prune`. angos' own default is `true`. |

2. **`spec.config`**, which must be a table.

3. **What the typed fields own.** These keys are written last, so a value
   `spec.config` gives them is overwritten. `spec.config` may still add other
   keys beside them in the same table, except where the table is replaced
   whole.

| Key                                                    | Value                                  | When                    |
| ------------------------------------------------------ | -------------------------------------- | ----------------------- |
| `server.bind_address`                                  | `"0.0.0.0"`                            | Always                  |
| `server.port`                                          | `8000`                                 | Always                  |
| `blob_store`                                           | The `fs` or `s3` table, replaced whole | `storage` is set        |
| `server.tls`                                           | Replaced whole                         | `tls` is set            |
| `auth.token_service.secret_key`, `.realm`, `.ttl_secs` | From `tokenService`                    | `tokenService` is set   |
| `auth.oidc.<providerName>.*`                           | From `kubernetesOidc`                  | `kubernetesOidc` is set |
| `global.job_queue`                                     | `{}`                                   | `workers` is not empty  |
| `global.scan.url`, `global.scan.token`                 | The managed scanner                    | `scanner` is set        |
| `auth.identity.angos-scanner`                          | The scanner's identity                 | `scanner` is set        |

## The Scanner's Grants

With a `scanner`, the operator adds read rules for the identity
`angos-scanner`, because angos requires the global and the repository policy to
agree:

| Policy                           | Rule added                                                                                                               | When                                                                  |
| -------------------------------- | ------------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------- |
| `global.access_policy`           | `identity.username == 'angos-scanner' && request.action in ['get-api-version', 'get-token', 'get-manifest', 'get-blob']` | Its `default` is not `allow`. Created if absent.                      |
| `repository.<key>.access_policy` | `identity.username == 'angos-scanner' && request.action in ['get-manifest', 'get-blob']`                                 | The repository has an `access_policy` whose `default` is not `allow`. |

The second applies to Repositories and to repositories written in `spec.config`.

## Service Account Rules

A Repository's `accessPolicy.serviceAccounts`, and the service accounts of the
[RepositoryBindings](repository-binding.md) its `bindingNamespaceSelector`
accepts, become rules ahead of the Repository's own `rules`: one per namespace,
however many entries and bindings name it. A rule that fails to evaluate ends
evaluation with a deny; these never fail, so a faulty rule of yours cannot
block them. `<provider>` is the Registry's `kubernetesOidc.providerName`,
`kube` by default.

| Namespace granted                   | Rule                                                                                                                                                                                                       |
| ----------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Named service accounts              | `identity.oidc != null && identity.oidc.provider_name == "<provider>" && identity.oidc.claims["sub"] in ["system:serviceaccount:<namespace>:<name>", …] && request.action in ["get-manifest", "get-blob"]` |
| Every service account, by any grant | The same, with `identity.oidc.claims["sub"].startsWith("system:serviceaccount:<namespace>:")`                                                                                                              |

The operator quotes values as CEL string literals, so no namespace or name can
change a rule. The provider check keeps out tokens of other clusters, whose `sub` has the
same form.

## Credential References

A value of the form `{ from_secret = "NAME", key = "KEY" }`, a table with
exactly those two keys, anywhere in a live document, names a Secret the
registry reads. The Role `<registry>` grants `get`, `list` and `watch` on
exactly those Secrets, by name, and on every ConfigMap of the namespace. The
Role is updated before any document that needs it is written.

The typed fields reference these keys:

| Field                                                                          | Secret keys                                                                    |
| ------------------------------------------------------------------------------ | ------------------------------------------------------------------------------ |
| `storage.s3.credentialsSecret`                                                 | `access-key-id`, `secret-key`                                                  |
| `tls.secretName`                                                               | `tls.crt`, `tls.key`                                                           |
| `tokenService.signingKey`                                                      | as given; or `<registry>-generated`, `token-signing-key`                       |
| `upstreams[].credentialsSecret`, `downstreams[].credentialsSecret`             | `username`, `password`                                                         |
| `upstreams[].clientCertificateSecret`, `downstreams[].clientCertificateSecret` | `tls.crt`, `tls.key`                                                           |
| Identity                                                                       | `<registry>-generated`, `identity-<metadata.name>`                             |
| `scanner`                                                                      | `<registry>-scanner`, `token`; `<registry>-generated`, `scanner-password-hash` |

## Validation

Before writing a document, the operator checks it for what would make angos
refuse the merged configuration.

The checks marked *(apply time)* are also in the CRDs' schemas, as validation
rules and enums on a Registry's or a Repository's typed fields: the API server
rejects an object that breaks one at `kubectl apply`, before the operator sees
it. The [Registry](registry.md#validation) and
[Repository](repository.md#validation) references list the rules. The operator
runs them all the same: they do not reach into `spec.config`, and an object
stored before its CRD carried them may still break them.

### Registry

A failure refuses the Registry's whole pass: nothing is written.

- `spec.config` is a table.
- `storage` sets exactly one of `fs` and `s3`. *(apply time)*
- `tls.clientAuth: required` comes with `tls.clientCa`. *(apply time)*
- `tls.clientAuth: required` does not come with a `scanner`. *(apply time)*
- Every `KeyRef` names exactly one of `secret` and `configMap`. *(apply time)*
- `kubernetesOidc` has an issuer: given, or discovered from the API server.
- `global.job_queue` comes with at least one worker pool.
- Under `tls`, a `scanner` has `hostnames` or `scanner.registryUrl`.
  *(apply time)*
- Every check of the next section, on `spec.config`.

### Every Document

A failure refuses that document, which reports `Invalid`.

- A repository name is not empty and neither starts nor ends with `/`.
  *(apply time)*
- `access_policy.default` is `allow` or `deny`; `scan.default` is `scan` or
  `skip`; `index.default` is `index` or `skip`; `retention_policy` has no
  `default`. Globally and per repository. *(apply time)*
- Every policy rule is non-empty and parses as CEL.
- A Repository with `accessPolicy.serviceAccounts` or
  `bindingNamespaceSelector` belongs to a Registry with `kubernetesOidc`, its
  `accessPolicy.default` is not `allow` *(apply time)*, and its selector is a
  valid label selector. Bindings play no part in these checks.
- A `scan` or `index` policy sets `default` or `rules`, except `global.scan`.
  *(apply time)*
- No `scan` or `index` rule reads `last_pulled_at` or `top_pulled` unless
  `global.update_pull_time` is `true`.
- A repository with a `scan` policy has a scanner or `global.scan`.
- `immutable_tags_exclusions`, `downstream[].namespace_filter` and
  `event_webhook.<name>.repository_filter` patterns compile as regexes.
- `downstream[].mode` is `event+reconcile`, `event-only` or `reconcile-only`.
  *(apply time)*
- Every name in `event_webhooks`, global or per repository, is an
  `event_webhook` of the Registry's document.
- A repository's `authorization_webhook`, unless empty, is an `auth.webhook` of
  the Registry's document.
- The document is representable as TOML, in at most 512 KiB. Bindings add to
  a Repository's document; one that grows past the limit is refused on its
  own instead of failing the ConfigMap write of the whole pass.

The operator does not run `angos validate`. A configuration it accepts may still
be refused by angos, which then logs `Failed to reload the configuration` and
keeps the previous one.

## Claims

Each document claims names that no other document may take:

| Claim              | Taken by                                                                      | Conflicts with                                                                                                      |
| ------------------ | ----------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------- |
| Repository         | Every `repository.<key>`                                                      | The same key, or one that contains it or lies inside it: `team` and `team/app` conflict, `team` and `teams` do not. |
| Mirrored namespace | Every `repository.<key>.namespace`                                            | The same namespace.                                                                                                 |
| Username           | Every `auth.identity.<table>.username`, and every `auth.oidc.<provider>` name | The same name.                                                                                                      |
| Identity table     | Every `auth.identity.<table>`                                                 | The same table.                                                                                                     |

OIDC provider names are usernames because angos reads a Basic credential whose
username names a provider as that provider's token.

### Arbitration

The live claims are those recorded on the ConfigMaps of documents still wanted.
The proposals are considered in order: the Registry's document first, then the
Repositories and Identities by creation time, then name. Each is accepted only
if its claims conflict with no other document's current claims, and then
becomes current itself.

- A refused Repository or Identity reports `Conflict` and keeps its live
  version, if it has one.
- A refused Registry document reports `Configured: False`, reason `Invalid`,
  with a message starting `spec.config:`, and nothing is written.

## Restarts

The server and worker pod templates carry the annotation
`angos.dev/restart-hash`: a digest of the settings angos reads only at startup.
A change to one of them, and only that, rolls the pods. Every other change
reloads in place.

| Input                                    | Server | Workers |
| ---------------------------------------- | ------ | ------- |
| `server.tls` present                     | ✓      | ✓       |
| `blob_store` backend                     | ✓      | ✓       |
| `metadata_store` backend                 | ✓      | ✓       |
| `global.job_queue` present               | ✓      | ✓       |
| `observability.tracing.sampling_rate`    | ✓      | ✓       |
| `global.max_concurrent_cache_jobs`       |        | ✓       |
| `global.max_concurrent_replication_jobs` |        | ✓       |
| `global.max_concurrent_scan_jobs`        |        | ✓       |
| `global.max_concurrent_index_jobs`       |        | ✓       |

A change to the pod template itself, such as `image`, `resources` or `pod`,
rolls the pods as any Deployment change does.
