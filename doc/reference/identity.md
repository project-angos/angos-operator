# Identity

A password identity, `[auth.identity.<metadata.name>]`, of a Registry in the
same namespace, rendered into the ConfigMap
`<registry>-config-identity-<metadata.name>`.

| Property    | Value                                            |
| ----------- | ------------------------------------------------ |
| API version | `angos.dev/v1alpha1`                             |
| Scope       | Namespaced                                       |
| Short name  | `aid`                                            |
| Categories  | `angos`                                          |
| Columns     | `Registry`, `Username`, `Secret`, `Ready`, `Age` |

## Spec

| Field            | Type          | Default         | Description                                                             |
| ---------------- | ------------- | --------------- | ----------------------------------------------------------------------- |
| `registry`       | string        | required        | Name of the Registry, in this namespace.                                |
| `username`       | string        | `metadata.name` | Unique across the registry's identities and its OIDC provider names.    |
| `passwordSecret` | `{name, key}` | none            | A Secret key holding the plain password. Omit it to have one generated. |

## The Password

### Generated

Without `passwordSecret`, the operator generates 32 random alphanumeric
characters into the Secret `<metadata.name>-credentials`, of type
`kubernetes.io/dockerconfigjson`:

| Key                 | Value                                                                                    |
| ------------------- | ---------------------------------------------------------------------------------------- |
| `username`          | The username.                                                                            |
| `password`          | The password.                                                                            |
| `.dockerconfigjson` | Signs in to each of the Registry's `hostnames` and to `<registry>.<namespace>.svc:8000`. |

The Secret is usable as an `imagePullSecret` in its own namespace. It is owned
by the Identity, and keeps its password across reconciles: delete it to have a
new one generated.

### From a Secret

With `passwordSecret`, the operator reads the password from that key. It never
writes that Secret. A rotated value applies within seconds.

### What angos Reads

Either way, the operator hashes the password with Argon2id, at the parameters of
`angos argon` (19 MiB, 2 iterations, 1 lane), and stores the hash in the
Registry's Secret `<registry>-generated`, key `identity-<metadata.name>`. Beside
it, `identity-<metadata.name>.version` records the resourceVersion of the
password's Secret, so an unchanged password is not hashed again. The rendered
document references the hash:

```toml
[auth.identity.alice]
username = "alice"

[auth.identity.alice.password]
from_secret = "angos-generated"
key = "identity-alice"
```

## Status

| Field                | Type        | Description                                                                               |
| -------------------- | ----------- | ----------------------------------------------------------------------------------------- |
| `observedGeneration` | int         |                                                                                           |
| `conditions`         | [Condition] | One condition, `Ready`.                                                                   |
| `renderedName`       | string      | The username live in the configuration.                                                   |
| `secretName`         | string      | The Secret holding the password: `<metadata.name>-credentials`, or `passwordSecret.name`. |

### The `Ready` Condition

| Status  | Reason     | Meaning                                                                       |
| ------- | ---------- | ----------------------------------------------------------------------------- |
| `True`  | `Rendered` | Rendered into its ConfigMap, which the message names.                         |
| `False` | `Invalid`  | `Secret <name> does not exist`, or `Secret <name> has no key <key>`.          |
| `False` | `Conflict` | The username collides with another identity's, or with an OIDC provider name. |

On `Invalid` or `Conflict`, an identity that was rendered before keeps that
version live.

Each change of the condition's status or reason is also recorded as an
[Event](operator.md#events) on the Identity.

## Example

```yaml
apiVersion: angos.dev/v1alpha1
kind: Identity
metadata:
  name: replicator
  namespace: registry
spec:
  registry: angos
  passwordSecret: { name: replicator-password, key: password }
```
