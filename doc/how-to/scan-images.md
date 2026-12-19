# Scan Images

Run a Grype or Trivy scanner beside the registry, and attach a vulnerability
report to every image a scan policy selects.

## Prerequisites

- Kubernetes 1.35 or later: the scanner binary is mounted from its own image as
  an image volume
- Not `tls.clientAuth: required`, since the scanner presents no client
  certificate

## Turn It On

```yaml
spec:
  scanner:
    engine: grype
    image: anchore/grype:v0.104.0
    resources:
      requests: { cpu: 500m, memory: 1Gi }
```

Pin `image`: it defaults to `anchore/grype:latest`, or `aquasec/trivy:latest`
for `engine: trivy`.

The operator then:

- runs `angos scanner grype` in the Deployment `<registry>-scanner`, with its
  own Service on port 8766 and its own service account
- generates a token for the registry to call it with, and a pull-only identity,
  `angos-scanner`, for it to pull with
- writes `global.scan` with the scanner's address and token
- adds a read rule for `angos-scanner` to every access policy that denies by
  default

The scanner keeps its database in an `emptyDir`; Grype's is about 2 GB, so leave
room on the node.

## Choose What to Scan

A repository's `scan` policy decides:

```yaml
apiVersion: angos.dev/v1alpha1
kind: Repository
metadata:
  name: team-app
  namespace: registry
spec:
  registry: angos
  scan:
    default: scan
```

Or globally, with rules, in the Registry's `config`:

```yaml
spec:
  config:
    global:
      scan:
        rules: ["image.scanned_at < now() - days(7)"]
```

`global.scan` without rules scans nothing by itself; the operator owns its
`url` and `token`, and you may add the policy beside them.

## Rescan on a Schedule

A new vulnerability database finds new issues in old images. Schedule
`angos reconcile scan`:

```yaml
spec:
  maintenance:
    reconcileScan: { schedule: "0 4 * * *" }
```

Scan jobs are drained by the server, or by [workers](run-job-workers.md) with
the `scan` queue.

## Under TLS

The scanner pulls from `https://<hostnames[0]>`, so the certificate must be
valid for that name, from inside the cluster. Set `scanner.registryUrl` to pull
from somewhere else.

## Check

```bash
kubectl -n registry get deployment angos-scanner
kubectl -n registry logs deployment/angos-scanner
```

Push an image to a scanned repository, then list its referrers:

```bash
curl -su "ci:$PASSWORD" https://cr.example.com/v2/team/app/referrers/sha256:...
```

See [Scan Images](https://github.com/project-angos/angos/blob/main/doc/how-to/scan-images.md)
in the angos documentation for the reports themselves.
