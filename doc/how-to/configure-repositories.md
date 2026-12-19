# Configure Repositories

Give a team a repository of its own, with who may do what in it, how long
images stay, and which tags never move.

## Prerequisites

The Registry's global policy must leave repositories to their own policy. angos
requires the global and the repository policy to agree, and a global policy
denying by default denies everything no rule allows:

```yaml
spec:
  config:
    global:
      access_policy:
        default: deny
        rules:
          - "request.action in ['healthz', 'readyz', 'metrics']"
          - "request.action in ['get-token', 'get-api-version'] && (identity.username != null || identity.oidc != null)"
          - "has_repository_policy()"
```

## Create a Repository

```yaml
apiVersion: angos.dev/v1alpha1
kind: Repository
metadata:
  name: team-app
  namespace: registry
spec:
  registry: angos
  name: team/app
  accessPolicy:
    default: deny
    rules:
      - "identity.username == 'ci'"
```

`name` is a namespace prefix: this repository covers `team/app` and everything
under it, such as `team/app/api`. It defaults to `metadata.name`. Two
repositories may not overlap, so `team` and `team/app` cannot both exist; the
newer one reports `Conflict`.

## Decide Who May Do What

Rules are CEL. A few common ones:

```yaml
accessPolicy:
  default: deny
  rules:
    # A password identity
    - "identity.username == 'ci'"
    # A GitHub Actions workflow of one repository, through an auth.oidc provider in spec.config
    - "identity.oidc != null && identity.oidc.claims['repository'] == 'example-org/app'"
    # Pods of the production namespace, pulling only
    - >-
      identity.oidc != null && identity.oidc.provider_name == 'kube' &&
      identity.oidc.claims['sub'].startsWith('system:serviceaccount:production:') &&
      request.action in ['get-manifest', 'get-blob']
```

See the [CEL expressions reference](https://github.com/project-angos/angos/blob/main/doc/reference/cel-expressions.md)
for every variable and action.

## Protect Tags

```yaml
spec:
  immutableTags: true
  immutableTagsExclusions: ["^latest$", "^main$"]
```

A tag, once pushed, cannot be pushed again, except those matching an
exclusion.

## Keep Images for a While

```yaml
spec:
  retentionPolicy:
    rules:
      - "image.tag != null && image.pushed_at > now() - days(30)"
      - "top_pushed(10)"
```

An image matching any rule is kept; `angos prune` removes the rest. Schedule it
with [maintenance](schedule-maintenance.md).

## Scan and Index Images

With a [scanner](scan-images.md):

```yaml
spec:
  scan:
    default: scan
  index:
    default: skip
    rules: ["image.tag == 'latest'"]
```

A `scan` or `index` policy needs `default` or `rules`. Rules reading pull times,
`last_pulled_at` or `top_pulled`, need `global.update_pull_time: true` in the
Registry's `config`.

## Send Events

Declare webhooks in the Registry's `config`, then name them here. The list
replaces the global one for this repository:

```yaml
spec:
  eventWebhooks: [audit]
```

Likewise `authorizationWebhook` names an `auth.webhook` of the Registry's
`config`, and an empty string turns the global one off here.

## Check

```bash
kubectl -n registry get repositories
```

`REASON` is `Rendered`. On `Invalid` or `Conflict`, read the message:

```bash
kubectl -n registry get repository team-app -o jsonpath='{.status.conditions[0].message}'
```

The previous version of the repository, if any, stays in effect until you fix
it.

## Rename or Delete a Repository

Changing `name`, or deleting the Repository, removes the old key from the
configuration. The images under it stay: the operator sets
`global.prune_orphan_namespaces` to `false`, so `prune` leaves a namespace no
repository owns to the global retention policy. Set it to `true` in the
Registry's `config` to have `prune` clear such namespaces.
