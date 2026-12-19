# Configure Storage

Store a registry's images on S3, on a volume, or on anything else angos
supports.

## On S3

Create a Secret with the keys `access-key-id` and `secret-key`. angos uses the
values verbatim, so keep them free of trailing newlines:

```bash
kubectl -n registry create secret generic registry-s3 \
  --from-literal=access-key-id=AKIA... \
  --from-literal=secret-key=...
```

Name it in the Registry:

```yaml
spec:
  storage:
    s3:
      endpoint: https://s3.eu-west-1.amazonaws.com
      bucket: example-registry
      region: eu-west-1
      keyPrefix: angos/        # optional
      credentialsSecret: registry-s3
```

Any S3-compatible store works; set `endpoint` to it.

### Rotate the Keys

Update the Secret. angos reads the new value within a second, without a
restart:

```bash
kubectl -n registry create secret generic registry-s3 \
  --from-literal=access-key-id=AKIA... --from-literal=secret-key=... \
  --dry-run=client -o yaml | kubectl apply -f -
```

The Secret may equally be written by External Secrets Operator, Vault or
sealed-secrets: angos only needs the two keys.

## On a Volume

```yaml
spec:
  storage:
    fs:
      size: 50Gi
      storageClassName: fast-ssd    # optional
      accessModes: [ReadWriteOnce]  # the default
```

The operator creates the PersistentVolumeClaim `<registry>-data` and mounts it
at `/var/lib/angos`. Worker and maintenance pods are scheduled on the node of a
server pod, so a `ReadWriteOnce` volume serves them all. The server Deployment
uses the `Recreate` strategy, so an update briefly stops the registry.

For more than one server replica, use a `ReadWriteMany` class:

```yaml
spec:
  replicas: 3
  storage:
    fs:
      size: 50Gi
      storageClassName: nfs
      accessModes: [ReadWriteMany]
```

The claim is not deleted with the Registry, so its images survive a delete and
re-create.

### Grow the Volume

Raise `size`. The claim grows if its StorageClass allows volume expansion.
`storageClassName` and `accessModes` cannot change on a bound claim: the
operator's update is refused and retried every 30 seconds, and its log says
why.

## Anything Else

Omit `storage` and write `blob_store`, and `metadata_store` if you want one, in
`config`, with angos' own keys. Reference credentials with `from_secret`; the
operator grants the registry read on each Secret named:

```yaml
spec:
  config:
    blob_store:
      s3:
        endpoint: https://s3.example.com
        bucket: registry
        region: us-east-1
        access_key_id: { from_secret: registry-s3, key: access-key-id }
        secret_key: { from_secret: registry-s3, key: secret-key }
```

See [Storage Backends](https://github.com/project-angos/angos/blob/main/doc/explanation/storage-backends.md)
for what angos supports.

## Switching Backends

A change of backend restarts the server and workers, since angos reads it only
at startup. It does not move any data: copy the store yourself first.
