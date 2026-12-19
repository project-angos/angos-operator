# Mirror an Upstream Registry

Serve Docker Hub, or any other registry, through a pull-through cache.

## Create the Mirror

Docker Hub limits anonymous pulls, so sign in to it. Create a Secret with the
keys `username` and `password`:

```bash
kubectl -n registry create secret generic docker-hub --type kubernetes.io/basic-auth \
  --from-literal=username=example --from-literal=password=dckr_pat_...
```

```yaml
apiVersion: angos.dev/v1alpha1
kind: Repository
metadata:
  name: hub
  namespace: registry
spec:
  registry: angos
  upstreamNamespace: docker.io
  immutableTags: true
  immutableTagsExclusions: ["^latest$", "^main$", "^stable$", "^nightly.*$"]
  accessPolicy:
    default: allow
  upstreams:
    - url: https://registry-1.docker.io
      credentialsSecret: docker-hub
```

- Images are served under the repository's name: `cr.example.com/hub/library/nginx:1.27`.
- `upstreamNamespace` also serves a mirroring client, which asks for
  `library/nginx` and names `docker.io` in the `ns` parameter. Only one
  repository may mirror a given namespace.
- Immutable tags are served from the cache without asking upstream again.
- `default: allow` lets anyone pull. Narrow it as for any repository.

More upstreams are tried in order, as fallbacks. A private upstream with its own
CA or client certificate takes `ca` and `clientCertificateSecret`:

```yaml
  upstreams:
    - url: https://registry.internal
      ca: { configMap: internal-ca, key: ca.crt }
      clientCertificateSecret: mirror-client-tls
```

## Point containerd at It

On each node, a `hosts.toml` makes containerd pull `docker.io` images through
angos, falling back to Docker Hub:

```toml
# /etc/containerd/certs.d/docker.io/hosts.toml
server = "https://registry-1.docker.io"

[host."https://cr.example.com"]
  capabilities = ["pull", "resolve"]
```

Pods keep their image names, such as `nginx:1.27`.

If the mirror's policy grants by service account, have the
[CredentialProvider](pull-with-service-account-tokens.md) hand tokens to
`docker.io` too, with `extraRegistries: [docker.io]`.

## Check

```bash
docker pull cr.example.com/hub/library/alpine:3.22
kubectl -n registry logs deployment/angos | grep -i upstream | tail
```

The first pull fetches from Docker Hub; the next one is served from the cache.

See [Pull-Through Caching](https://github.com/project-angos/angos/blob/main/doc/explanation/pull-through-caching.md)
for how angos caches.
