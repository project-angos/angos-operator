# Schedule Maintenance

Run `angos prune`, `scrub` and `reconcile` on a schedule, as CronJobs the
operator keeps in step with the registry.

## Schedule Jobs

```yaml
spec:
  maintenance:
    prune: { schedule: "15 * * * *", args: ["-u", "24h"] }
    scrub: { schedule: "45 * * * *" }
    reconcileReplication: { schedule: "0 3 * * *" }
    reconcileScan: { schedule: "0 4 * * *" }
    reconcileIndex: { schedule: "0 5 * * *" }
```

| Job                    | Does                                                                                                |
| ---------------------- | --------------------------------------------------------------------------------------------------- |
| `prune`                | Applies the retention policies and reclaims abandoned uploads; `-u` sets how old an upload must be. |
| `scrub`                | Checks and repairs the store's structure.                                                           |
| `reconcileReplication` | Replicates whatever downstreams are missing.                                                        |
| `reconcileScan`        | Scans the images the scan policies select that are new or due.                                      |
| `reconcileIndex`       | Indexes the layers the index policies select.                                                       |

Each job reads the same configuration as the server, with the same image and
`resources`. A run never overlaps the previous one.

## Preview First

```yaml
spec:
  maintenance:
    prune: { schedule: "15 * * * *", args: ["--dry-run"] }
```

Read what it would do in the Job's log, then remove `--dry-run`.

## Run One Now

```bash
kubectl -n registry create job prune-now --from=cronjob/angos-prune
kubectl -n registry logs -f job/prune-now
```

## Pause One

```yaml
spec:
  maintenance:
    prune: { schedule: "15 * * * *", suspend: true }
```

Remove the entry to delete the CronJob.

## Orphaned Namespaces

Under the operator, `prune` leaves the images of a namespace no repository owns
to the global retention policy, so deleting a Repository does not delete its
images. To have `prune` clear such namespaces, as angos does by default:

```yaml
spec:
  config:
    global:
      prune_orphan_namespaces: true
```

## Check

```bash
kubectl -n registry get cronjobs
kubectl -n registry get jobs --sort-by=.status.startTime
```

See [Run Storage Maintenance](https://github.com/project-angos/angos/blob/main/doc/how-to/run-storage-maintenance.md)
and the [CLI reference](https://github.com/project-angos/angos/blob/main/doc/reference/cli.md)
for each command's options.
