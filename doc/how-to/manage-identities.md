# Manage Identities

Create password identities, hand them to clients, and rotate their passwords.

An Identity is a username and password angos checks with Basic authentication.
Workloads in the cluster are better served by their own service-account tokens:
see [Pull with Service-Account Tokens](pull-with-service-account-tokens.md).

## Create One with a Generated Password

```yaml
apiVersion: angos.dev/v1alpha1
kind: Identity
metadata:
  name: ci
  namespace: registry
spec:
  registry: angos
```

The operator writes the Secret `ci-credentials`, holding `username`, `password`
and a `.dockerconfigjson`. Read the password:

```bash
kubectl -n registry get secret ci-credentials -o jsonpath='{.data.password}' | base64 -d
```

Sign in:

```bash
kubectl -n registry get secret ci-credentials -o jsonpath='{.data.password}' \
  | base64 -d | docker login cr.example.com --username ci --password-stdin
```

To sign in under another name than `metadata.name`, set `username`:

```yaml
spec:
  registry: angos
  username: github-actions
```

## Bring Your Own Password

Put the password in a Secret, written by hand or by a secrets manager:

```bash
kubectl -n registry create secret generic replicator-password --from-literal=password='...'
```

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

The operator only reads it. No `-credentials` Secret is generated, and
`status.secretName` names yours.

## Let It Do Something

An Identity grants nothing by itself. Name it in a repository's policy:

```yaml
apiVersion: angos.dev/v1alpha1
kind: Repository
metadata:
  name: apps
  namespace: registry
spec:
  registry: angos
  accessPolicy:
    default: deny
    rules: ["identity.username == 'ci'"]
```

See [Configure Repositories](configure-repositories.md).

## Pull with It from a Pod

The generated Secret is a `kubernetes.io/dockerconfigjson` Secret, signing in
to every name in the Registry's `hostnames` and to its Service. A pod in the
registry's namespace can use it directly:

```yaml
spec:
  imagePullSecrets: [{ name: ci-credentials }]
```

A pod can only name a Secret of its own namespace. Copy it there:

```bash
kubectl -n apps create secret generic ci-pull --type kubernetes.io/dockerconfigjson \
  --from-file=.dockerconfigjson=<(kubectl -n registry get secret ci-credentials \
    -o jsonpath='{.data.\.dockerconfigjson}' | base64 -d)
```

The copy does not follow a rotation.

## Rotate a Password

A generated password: delete its Secret, and touch the Identity so the change
applies at once rather than at the next resync:

```bash
kubectl -n registry delete secret ci-credentials
kubectl -n registry annotate identity ci rotated-at="$(date +%s)" --overwrite
```

Your own password: update the Secret, and touch the Identity the same way:

```bash
kubectl -n registry create secret generic replicator-password --from-literal=password='...' \
  --dry-run=client -o yaml | kubectl apply -f -
kubectl -n registry annotate identity replicator rotated-at="$(date +%s)" --overwrite
```

Without the annotation, the new password applies within five minutes. The old
one stops working as soon as the new hash is live.

## Check

```bash
kubectl -n registry get identities
curl -s -o /dev/null -w '%{http_code}\n' -u "ci:$PASSWORD" https://cr.example.com/v2/
```

`READY` is `True` and `curl` prints `200`, provided the global policy allows
`get-api-version` to signed-in identities. An Identity that reports `Conflict`
shares its username with another identity, or with an OIDC provider name such as
`kube`.

## Delete One

```bash
kubectl -n registry delete identity ci
```

Its ConfigMap and generated Secret go with it, and angos stops accepting the
password within a second.
