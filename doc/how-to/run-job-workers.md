# Run Job Workers

Move cache, replication, scan and index jobs out of the server into worker
pools, and scale them with the queue.

Without workers the server drains its job queues itself. With any pool, the
operator sets `global.job_queue`, the server only enqueues, and the pools drain.

## Add a Pool

```yaml
spec:
  workers:
    - name: background
      queues: [replication, scan, index]
      replicas: 2
      resources:
        requests: { cpu: 100m, memory: 128Mi }
```

This creates the Deployment `<registry>-worker-background`, running
`angos worker --queue replication --queue scan --queue index`. A pool without
`queues` drains every queue. Give every queue you use to at least one pool.

Adding the first pool, or removing the last, restarts the server, since angos
reads `global.job_queue` only at startup.

## Scale with the Queue

With [KEDA](https://keda.sh) installed, and a Prometheus scraping the
registry's `/metrics`:

```yaml
spec:
  workers:
    - name: cache
      queues: [cache]
      autoscaling:
        minReplicas: 0
        maxReplicas: 10
        threshold: 10
        prometheusAddress: http://prometheus.monitoring:9090
```

The operator creates a ScaledObject that scales the pool on
`sum(angos_job_queue_pending{namespace="<namespace>",queue=~"cache"})`, one
replica per 10 pending jobs, down to zero when the queue is empty. Pass your own
`query` if your Prometheus labels differ.

Prometheus must be allowed to scrape: the global access policy needs a rule
such as `request.action == 'metrics'`.

## Tune Concurrency

Per-queue concurrency is angos configuration:

```yaml
spec:
  config:
    global:
      max_concurrent_cache_jobs: 8
      max_concurrent_replication_jobs: 4
```

Workers read these at startup, so a change rolls the worker pods, and only
them.

## On Filesystem Storage

Workers mount the registry's volume, and are scheduled on the node of a server
pod so a `ReadWriteOnce` volume serves them. A pool then cannot spread beyond
the nodes running server pods; use S3 for pools that must.

## Check

```bash
kubectl -n registry get deployments -l app.kubernetes.io/component=worker-background
kubectl -n registry logs deployment/angos-worker-background
kubectl -n registry get scaledobjects
```

See [Enable Durable Cache Jobs](https://github.com/project-angos/angos/blob/main/doc/how-to/durable-cache-jobs.md)
for what the queues hold.
