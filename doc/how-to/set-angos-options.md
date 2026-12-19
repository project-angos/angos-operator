# Set angos Options

Configure anything angos supports that the Registry has no field for, through
`spec.config`.

## Write angos' Own Keys

`spec.config` takes angos configuration as YAML, with the keys of the
[angos configuration reference](https://github.com/project-angos/angos/blob/main/doc/reference/configuration.md).
A TOML section `[global.access_policy]` becomes:

```yaml
spec:
  config:
    global:
      access_policy:
        default: deny
```

and `[auth.oidc.github-actions]`:

```yaml
spec:
  config:
    auth:
      oidc:
        github-actions:
          issuer: https://token.actions.githubusercontent.com
          required_claims: [repository, actor]
```

## Reference Secrets

Never write a credential into `spec.config`. Reference a key of a Secret in the
registry's namespace instead:

```yaml
spec:
  config:
    event_webhook:
      audit:
        url: https://audit.example.com/angos
        policy: async
        events: [manifest.push, manifest.delete, tag.delete]
        token: { from_secret: audit-webhook, key: token }
    cache:
      redis:
        url: { from_secret: registry-redis, key: url }
        key_prefix: angos
```

The operator grants the registry read on exactly the Secrets referenced, before
the configuration naming them is written. A rotated value applies within a
second. `from_configmap` reads a ConfigMap key the same way.

## Know What You Cannot Override

`spec.config` overrides the operator's defaults, such as
`global.prune_orphan_namespaces`, but not what a typed field owns: the listener,
`blob_store` under `storage`, `server.tls` under `tls`, the token service's
key, the Kubernetes OIDC provider, `global.job_queue` and the scanner's wiring.
Use the typed field. See [Rendered Configuration](../reference/rendered-configuration.md)
for the full list.

`global.job_queue` without workers is refused, since the server would stop
draining its queues and nothing would.

## Common Settings

```yaml
spec:
  config:
    global:
      update_pull_time: true
      trusted_proxies: ["10.0.0.0/8"]
      retention_policy:
        rules: ["image.pushed_at > now() - days(90)", "top_pulled(10)"]
    observability:
      tracing:
        endpoint: http://otel-collector.monitoring:4317
        sampling_rate: 0.1
    ui:
      enabled: true
      name: Example Registry
```

The web UI needs its actions allowed by the global access policy, such as
`request.action in ['ui-asset', 'ui-config']`.

## Know What Restarts

Most changes reload in place. These roll the server and workers, since angos
reads them only at startup:

- `observability.tracing.sampling_rate`
- `metadata_store`'s backend, and `blob_store`'s
- `global.job_queue` present or not

and these the workers only:

- `global.max_concurrent_cache_jobs`, `_replication_jobs`, `_scan_jobs`, `_index_jobs`

## Check

```bash
kubectl -n registry get registry angos -o jsonpath='{.status.conditions[?(@.type=="Configured")]}'
kubectl -n registry get configmap angos-config-registry -o jsonpath='{.data.config\.toml}'
```

`Configured` is `True` with reason `Rendered`, and the ConfigMap shows the merged
document.
