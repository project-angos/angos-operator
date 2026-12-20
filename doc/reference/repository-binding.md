# RepositoryBinding

Asks a [Repository](repository.md), in any namespace, to let service accounts
of this namespace pull. It takes effect once the Repository's
[`accessPolicy.bindingNamespaceSelector`](repository.md#accesspolicy) selects
this namespace, and adds its service accounts to the Repository's
[service-account rules](rendered-configuration.md#service-account-rules). It
renders nothing of its own.

| Property    | Value                                              |
| ----------- | -------------------------------------------------- |
| API version | `angos.dev/v1alpha1`                               |
| Scope       | Namespaced                                         |
| Short name  | `arb`                                              |
| Categories  | `angos`                                            |
| Columns     | `Registry`, `Repository`, `Ready`, `Reason`, `Age` |

## Spec

| Field                   | Type     | Default  | Description                                                                                                 |
| ----------------------- | -------- | -------- | ----------------------------------------------------------------------------------------------------------- |
| `registryRef.namespace` | string   | required | The Registry's namespace.                                                                                   |
| `registryRef.name`      | string   | required | The Registry's name.                                                                                        |
| `repository`            | string   | required | The key of one of the Registry's Repositories, as image references name it: its `name`, or `metadata.name`. |
| `serviceAccounts`       | [string] | none     | Service accounts of this namespace, at most 32. Every service account of the namespace when empty.          |

A binding grants pulls only: `get-manifest` and `get-blob`. It cannot change
whether its Repository is valid: a Repository is checked on its own fields
alone.

## Status

| Field                | Type        | Description             |
| -------------------- | ----------- | ----------------------- |
| `observedGeneration` | int         |                         |
| `conditions`         | [Condition] | One condition, `Ready`. |

### The `Ready` Condition

| Status  | Reason              | Meaning                                                                                                   |
| ------- | ------------------- | --------------------------------------------------------------------------------------------------------- |
| `True`  | `Rendered`          | Its service accounts are in the Repository's rules, in the ConfigMap the message names.                   |
| `False` | `NotAllowed`        | The Repository's `bindingNamespaceSelector` is absent or does not select this namespace.                  |
| `False` | `NotFound`          | No Repository of the Registry has the key `repository`, or the Registry is deleted.                       |
| `False` | `RepositoryRefused` | The Repository reports `Invalid` or `Conflict`. Its previously rendered version, if any, stays in effect. |

The Registry's reconcile writes this status, so a binding naming no existing
Registry has none. The selector is matched against the namespace's labels when
the Registry is reconciled: labeling or unlabeling a namespace applies within
seconds.

Each change of the condition's status or reason is also recorded as an
[Event](operator.md#events) on the RepositoryBinding.

## Example

```yaml
apiVersion: angos.dev/v1alpha1
kind: RepositoryBinding
metadata:
  name: team-app
  namespace: production
spec:
  registryRef: { namespace: registry, name: angos }
  repository: team/app
  serviceAccounts: [app, migrations]
```
