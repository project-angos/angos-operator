# Repository

One `[repository."<name>"]` section of a Registry in the same namespace,
rendered into the ConfigMap `<registry>-config-repository-<metadata.name>`.

| Property    | Value                                        |
| ----------- | -------------------------------------------- |
| API version | `angos.dev/v1alpha1`                         |
| Scope       | Namespaced                                   |
| Short name  | `arepo`                                      |
| Categories  | `angos`                                      |
| Columns     | `Registry`, `Name`, `Ready`, `Reason`, `Age` |

## Spec

| Field                     | Type                          | Default         | angos key                   | Description                                                                                                                              |
| ------------------------- | ----------------------------- | --------------- | --------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------- |
| `registry`                | string                        | required        |                             | Name of the Registry, in this namespace.                                                                                                 |
| `name`                    | string                        | `metadata.name` | the section name            | The repository key: a namespace prefix such as `team/app`. It must not overlap another repository's.                                     |
| `upstreamNamespace`       | string                        | none            | `namespace`                 | The registry namespace a pull-through repository mirrors, such as `docker.io`, as clients name it in `?ns=`. Unique across the registry. |
| `immutableTags`           | bool                          | angos' default  | `immutable_tags`            |                                                                                                                                          |
| `immutableTagsExclusions` | [string]                      | `[]`            | `immutable_tags_exclusions` | Regex patterns of tags that stay mutable.                                                                                                |
| `upstreams`               | [[Endpoint](#endpoint)]       | `[]`            | `upstream`                  | Pull-through upstreams, tried in order.                                                                                                  |
| `downstreams`             | [[Downstream](#downstream)]   | `[]`            | `downstream`                | Registries this repository's changes replicate to.                                                                                       |
| `accessPolicy`            | [AccessPolicy](#accesspolicy) | none            | `access_policy`             | `default` is `allow` or `deny`; rules decide the opposite.                                                                               |
| `retentionPolicy`         | `{rules}`                     | none            | `retention_policy`          | CEL rules; takes no `default`.                                                                                                           |
| `scan`                    | [Policy](#policy)             | none            | `scan`                      | `default` is `scan` or `skip`. Needs a [scanner](registry.md#scanner) or `global.scan`.                                                  |
| `index`                   | [Policy](#policy)             | none            | `index`                     | `default` is `index` or `skip`.                                                                                                          |
| `authorizationWebhook`    | string                        | none            | `authorization_webhook`     | An `auth.webhook` name of the Registry's `config`. An empty string disables the global one here.                                         |
| `eventWebhooks`           | [string]                      | `[]`            | `event_webhooks`            | `event_webhook` names of the Registry's `config`, replacing the global list.                                                             |

### Endpoint

| Field                     | Type                         | angos key                                  | Description                                                                                    |
| ------------------------- | ---------------------------- | ------------------------------------------ | ---------------------------------------------------------------------------------------------- |
| `url`                     | string                       | `url`                                      | Required.                                                                                      |
| `credentialsSecret`       | string                       | `username`, `password`                     | A Secret with the keys `username` and `password`, such as a `kubernetes.io/basic-auth` Secret. |
| `ca`                      | [KeyRef](registry.md#keyref) | `server_ca_bundle`                         | A CA bundle trusted for this endpoint, beside the system roots.                                |
| `clientCertificateSecret` | string                       | `client_certificate`, `client_private_key` | A `kubernetes.io/tls` Secret presented as a client certificate.                                |
| `maxRedirect`             | int                          | `max_redirect`                             |                                                                                                |
| `connectTimeoutSecs`      | int                          | `connect_timeout_secs`                     |                                                                                                |
| `readTimeoutSecs`         | int                          | `read_timeout_secs`                        |                                                                                                |

### Downstream

Every [Endpoint](#endpoint) field, plus:

| Field                 | Type     | Default           | angos key               | Description                                                                   |
| --------------------- | -------- | ----------------- | ----------------------- | ----------------------------------------------------------------------------- |
| `name`                | string   | required          | `name`                  | Identifier in logs and in the `downstream` metric label.                      |
| `mode`                | string   | `event+reconcile` | `mode`                  | `event+reconcile`, `event-only` or `reconcile-only`.                          |
| `namespaceFilter`     | [string] | `[]`              | `namespace_filter`      | Regex patterns; only matching namespaces replicate.                           |
| `maxConcurrentPushes` | int ≥ 1  | angos' default    | `max_concurrent_pushes` |                                                                               |
| `prune`               | bool     | angos' default    | `prune`                 | Delete downstream-only tags on reconcile. Unsafe between active-active peers. |

### AccessPolicy

| Field                      | Type                                      | Description                                                                                                                                                                                                                                                                                           |
| -------------------------- | ----------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `default`                  | string                                    | `allow` or `deny`. angos denies when it is omitted.                                                                                                                                                                                                                                                   |
| `rules`                    | [string]                                  | CEL expressions that decide the opposite of `default`.                                                                                                                                                                                                                                                |
| `serviceAccounts`          | [[ServiceAccountRef](#serviceaccountref)] | Service accounts of this cluster that may pull, with the token a [CredentialProvider](credential-provider.md) presents. They become [rules](rendered-configuration.md#service-account-rules). Needs the Registry's [`kubernetesOidc`](registry.md#kubernetesoidc) and a `default` other than `allow`. |
| `bindingNamespaceSelector` | LabelSelector                             | Namespaces whose [RepositoryBindings](repository-binding.md) may grant pulls to their own service accounts. None when omitted; `{}` selects every namespace. Needs the same as `serviceAccounts`.                                                                                                     |

### ServiceAccountRef

| Field       | Type   | Description                                                               |
| ----------- | ------ | ------------------------------------------------------------------------- |
| `namespace` | string | Required.                                                                 |
| `name`      | string | One service account. Every service account of the namespace when omitted. |

### Policy

The type of `scan` and `index`.

| Field     | Type     | Description                                            |
| --------- | -------- | ------------------------------------------------------ |
| `default` | string   | What no rule matches.                                  |
| `rules`   | [string] | CEL expressions that decide the opposite of `default`. |

A `scan` or `index` policy must set `default`, `rules`, or both. Rules that read
`last_pulled_at` or `top_pulled` need `global.update_pull_time = true` in the
Registry's `config`.

The CEL language and its variables are angos': see the
[CEL expressions reference](https://github.com/project-angos/angos/blob/main/doc/reference/cel-expressions.md).

## Validation

The CRD's schema carries these rules, so the API server rejects a Repository
that breaks one at `kubectl apply`, with the field's path and the rule. A value
outside a list is reported as `Unsupported value`, with the supported ones:

| Field                                          | Rule                                                                            |
| ---------------------------------------------- | ------------------------------------------------------------------------------- |
| `spec.name`                                    | Not empty, and neither starts nor ends with `/`.                                |
| `spec.downstreams[].mode`                      | `event+reconcile`, `event-only` or `reconcile-only`.                            |
| `spec.upstreams[].ca`, `spec.downstreams[].ca` | Names exactly one of `secret` and `configMap`.                                  |
| `spec.accessPolicy.default`                    | `allow` or `deny`.                                                              |
| `spec.accessPolicy`                            | With `serviceAccounts` or `bindingNamespaceSelector`, `default` is not `allow`. |
| `spec.scan`, `spec.index`                      | Sets `default`, `rules` or both.                                                |
| `spec.scan.default`                            | `scan` or `skip`.                                                               |
| `spec.index.default`                           | `index` or `skip`.                                                              |

The operator checks the rest when it renders the Repository, and reports a
failure as `Invalid`: rules that do not parse as CEL, patterns that do not
compile, and whatever depends on the Registry. See
[Validation](rendered-configuration.md#validation).

## What the Operator Adds

When the Registry has a `scanner` and this repository's `accessPolicy` does not
default to `allow`, the rendered policy gains one more rule, letting the
scanner read:

```
identity.username == 'angos-scanner' && request.action in ['get-manifest', 'get-blob']
```

`accessPolicy.serviceAccounts` and the RepositoryBindings it accepts also
become rules, ahead of `rules`: see
[Service Account Rules](rendered-configuration.md#service-account-rules).

## Status

| Field                | Type        | Description                                                                             |
| -------------------- | ----------- | --------------------------------------------------------------------------------------- |
| `observedGeneration` | int         |                                                                                         |
| `conditions`         | [Condition] | One condition, `Ready`.                                                                 |
| `renderedName`       | string      | The repository key live in the configuration. A refused change leaves the previous one. |

### The `Ready` Condition

| Status  | Reason     | Meaning                                                                                  |
| ------- | ---------- | ---------------------------------------------------------------------------------------- |
| `True`  | `Rendered` | Rendered into its ConfigMap, which the message names.                                    |
| `False` | `Invalid`  | The repository fails validation. The message lists every error.                          |
| `False` | `Conflict` | Its name or mirrored namespace collides with another document's. The message names both. |

On `Invalid` or `Conflict`, a repository that was rendered before keeps that
version live, and the message ends with
`the previously rendered version stays in effect`.

Each change of the condition's status or reason is also recorded as an
[Event](operator.md#events) on the Repository.

A Repository whose `registry` names no Registry of its namespace is not
reconciled, and has no status.

## Example

```yaml
apiVersion: angos.dev/v1alpha1
kind: Repository
metadata:
  name: team-app
  namespace: registry
spec:
  registry: angos
  name: team/app
  immutableTags: true
  immutableTagsExclusions: ["^latest$"]
  accessPolicy:
    default: deny
    rules: ["identity.username == 'ci'"]
```

See [`deploy/samples/repositories.yaml`](../../deploy/samples/repositories.yaml)
for hosted, pull-through and replicated repositories.
