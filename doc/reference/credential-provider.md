# CredentialProvider

Installs [angos-kubelet-credential-provider](https://github.com/project-angos/angos-kubelet-credential-provider)
on nodes, so pods pull from the matched registries with their own
service-account token instead of an `imagePullSecret`.

| Property    | Value                     |
| ----------- | ------------------------- |
| API version | `angos.dev/v1alpha1`      |
| Scope       | Cluster                   |
| Short name  | `acp`                     |
| Categories  | `angos`                   |
| Columns     | `Version`, `Ready`, `Age` |

## Spec

| Field             | Type         | Default                                                                                | Description                                                                                                                                                                                  |
| ----------------- | ------------ | -------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `version`         | string       | required                                                                               | Release of angos-kubelet-credential-provider to install, such as `v1.0.0`.                                                                                                                   |
| `checksums.amd64` | string       | none                                                                                   | SHA-256 of `angos-credential-provider-linux-amd64`.                                                                                                                                          |
| `checksums.arm64` | string       | none                                                                                   | SHA-256 of `angos-credential-provider-linux-arm64`.                                                                                                                                          |
| `baseUrl`         | string       | `https://github.com/project-angos/angos-kubelet-credential-provider/releases/download` | Where `<version>/angos-credential-provider-linux-<arch>` is downloaded from.                                                                                                                 |
| `providerName`    | string       | `kube`                                                                                 | The `kubernetesOidc.providerName` this provider serves, passed as `--provider`.                                                                                                              |
| `audience`        | string       | `angos`                                                                                | The `kubernetesOidc.audience` this provider serves; the audience of the tokens the kubelet requests.                                                                                         |
| `extraRegistries` | [string]     | `[]`                                                                                   | Hosts served beside the Registries' host names, such as `docker.io` for a containerd mirror pointing at angos.                                                                               |
| `binDir`          | string       | `/var/lib/kubelet/credential-providers`                                                | The kubelet's `--image-credential-provider-bin-dir`.                                                                                                                                         |
| `configPath`      | string       | none                                                                                   | Host path of the kubelet's `--image-credential-provider-config`. When set, the installer writes the config there; otherwise node bootstrap copies it from the ConfigMap named in the status. |
| `installerImage`  | string       | `ghcr.io/project-angos/angos-operator:<operator version>`                              | The operator image, whose `install` command does the work.                                                                                                                                   |
| `nodeSelector`    | map          | `{}`                                                                                   | The nodes to install on.                                                                                                                                                                     |
| `tolerations`     | [Toleration] | tolerate every taint                                                                   | The taints the install Jobs tolerate. A node with any other taint is skipped.                                                                                                                |

A node whose architecture has no checksum refuses to install. Only `amd64` and
`arm64` nodes are supported.

## Served Hosts

The provider serves the union, lowercased, of:

- `extraRegistries`
- the `hostnames` of every Registry, in any namespace, whose `kubernetesOidc`
  has the same `providerName` and `audience`

When that union is empty the operator deletes the install Jobs and the
ConfigMap, and reports `NoRegistries`: the kubelet refuses a provider matching
no image.

## The Kubelet Configuration

Written to the ConfigMap `angos-credential-provider-<name>` in the operator's
namespace, key `credential-provider-config.yaml`, and to `configPath` when set:

```yaml
apiVersion: kubelet.config.k8s.io/v1
kind: CredentialProviderConfig
providers:
  - name: angos-credential-provider
    matchImages: ["cr.example.com", "docker.io"]
    defaultCacheDuration: "0s"
    apiVersion: credentialprovider.kubelet.k8s.io/v1
    args: ["--provider", "kube", "--registry", "cr.example.com", "--registry", "docker.io"]
    tokenAttributes:
      serviceAccountTokenAudience: "angos"
      cacheType: Token
      requireServiceAccount: true
```

The kubelet flags that load it are left to node bootstrap:

```
--image-credential-provider-config=<configPath>
--image-credential-provider-bin-dir=<binDir>
```

## Target Nodes

A node is a target when it is `Ready`, carries every label of `nodeSelector`,
and has no taint, other than `PreferNoSchedule`, that `tolerations` does not
tolerate.

Each target has an install key: a digest of the kubelet configuration, the
installer's settings and image, and the node's boot ID. A target whose key
differs from `status.installed` gets an install Job.

## Install Jobs

One Job `angos-credential-provider-<digest>` per node and install key, in the
operator's namespace, one at a time across the cluster. Each Job:

- runs `angos-operator install` from `installerImage`, privileged, with the
  host's root at `/host` and `hostPID`, pinned to its node
- has the priority class `system-node-critical`, no service-account token,
  `backoffLimit: 3`, `activeDeadlineSeconds: 600` and
  `ttlSecondsAfterFinished: 3600`
- carries the annotations `angos.dev/node` and `angos.dev/install-key`

The installer:

1. Downloads the binary, unless the one in `binDir` already has the expected
   checksum, and refuses one that does not match it.
2. Reads the kubelet configuration, if `configPath` is set, and compares it with
   the one on the node.
3. Stops if nothing differs, leaving the kubelet alone.
4. Checks that the node has a `kubelet` systemd unit.
5. Writes each changed file beside its target and renames it into place.
6. Restarts the kubelet with the node's `systemctl`.

A running Job is never cut short. A succeeded Job is recorded in
`status.installed` and deleted. A failed Job is kept for its logs until its TTL
removes it, then retried.

## Other Objects

| Object             | Name                               | Description                                               |
| ------------------ | ---------------------------------- | --------------------------------------------------------- |
| ClusterRole        | `angos-credential-provider-<name>` | `request-serviceaccounts-token-audience` on the audience. |
| ClusterRoleBinding | `angos-credential-provider-<name>` | Binds it to the group `system:nodes`.                     |

From Kubernetes 1.33 a kubelet may otherwise request tokens only for audiences
its pods already mount. All of these objects are owned by the CredentialProvider
and deleted with it; the files on the nodes are not.

## Status

| Field                | Type        | Description                                                              |
| -------------------- | ----------- | ------------------------------------------------------------------------ |
| `observedGeneration` | int         |                                                                          |
| `conditions`         | [Condition] | One condition, `Ready`.                                                  |
| `registries`         | [string]    | The hosts the provider hands tokens to.                                  |
| `configMap`          | string      | `<namespace>/<name>` of the ConfigMap holding the kubelet configuration. |
| `installed`          | map         | Node name to the install key it was last brought to.                     |

### The `Ready` Condition

The message reads `installed on <n> of <m> nodes`, followed by the failed nodes
and their Jobs.

| Status  | Reason          | Meaning                                        |
| ------- | --------------- | ---------------------------------------------- |
| `True`  | `Installed`     | Every target node is at its install key.       |
| `False` | `Installing`    | Some target nodes are not yet.                 |
| `False` | `InstallFailed` | An install failed on at least one target node. |
| `False` | `NoNodes`       | No node is a target.                           |
| `False` | `NoRegistries`  | No host to serve.                              |

Each change of the condition's status or reason is also recorded as an
[Event](operator.md#events) on the CredentialProvider, in the `default`
namespace.

## Requirements

- Kubernetes 1.34 or later, where `tokenAttributes` is beta and on by default.
- Nodes running the kubelet as the systemd unit `kubelet`, on `amd64` or `arm64`.
- Control over the kubelet's flags, through node bootstrap.

## Example

See [`deploy/samples/credential-provider.yaml`](../../deploy/samples/credential-provider.yaml).
