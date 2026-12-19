# The Credential Provider

Why pods need a kubelet plugin to pull with their own token, and why the
operator installs it the way it does.

## Why a Plugin

A pod that talks to the registry itself can present its service-account token:
the kubelet mounts one in its filesystem. An image pull cannot, because the
kubelet pulls the image before the pod has a filesystem. The kubelet would need
to fetch a token for the pod's service account and present that.

Since Kubernetes 1.33 it can, and by default since 1.34, through a credential
provider plugin: for an image
whose host the plugin matches, the kubelet requests a token for the pod's
service account, with the audience the plugin asks for, and hands it to the
plugin, which turns it into registry credentials.
[angos-kubelet-credential-provider](https://github.com/project-angos/angos-kubelet-credential-provider)
returns the token as the password, under the provider's name, which is what
angos expects for an OIDC identity.

A pull then carries the workload's identity instead of a shared secret: there is
no secret to distribute or rotate, and policies grant by service account.

## What Has to Happen on Each Node

Three things, of which the operator does two:

1. Put the plugin binary in the kubelet's plugin directory.
2. Write a `CredentialProviderConfig` telling the kubelet which images go to
   the plugin, and with what audience.
3. Point the kubelet at both, with two flags.

The flags belong to however the node is bootstrapped, which differs on every
distribution and cloud, and which the operator should not reach into. So the
operator leaves them to you, and keeps the files current.

## Why Jobs, Not a DaemonSet

The usual way to put a file on every node is a DaemonSet. Here it would mean a
privileged pod, with the node's root filesystem mounted, running on every node
all the time, to do something that happens once per node and version.

Instead the operator runs one Job per node when there is something to install,
and deletes it when it is done. Between installs, nothing runs on the nodes.

## Deciding Whether a Node Needs an Install

The operator records, per node, an install key: a digest of everything the
install leaves on the node, the configuration, the version and checksums, the
paths and the installer image, and of the node's boot ID.

A node whose key differs from the recorded one gets a Job. So does:

- a node that joins, since it has no key yet;
- a node that is reimaged, or reboots, since its boot ID changes. A reimaged
  node lost its files; a rebooted one probably did not, and its install is then
  a checksum comparison that changes nothing.

The installer compares before it writes. If the binary already has the right
checksum and the configuration is already the same, it leaves the node and the
kubelet alone. The kubelet reads both files only at startup, so a change does
need a restart, and the installer restarts it only then.

## One Node at a Time

Every real install restarts a kubelet. While it restarts, its node starts no
pods. Doing that on every node at once would briefly freeze the cluster, so the
operator runs one install Job at a time across all nodes.

That makes a stuck install expensive: it would hold up every node behind it. So
the operator only targets nodes that can make progress:

- **Ready nodes.** A node that is down would hold a Job that never runs.
- **Nodes whose taints the Jobs tolerate.** A Job that cannot be scheduled
  would wait forever. By default the Jobs tolerate every taint, so this only
  matters once you narrow `tolerations`.

And a Job that runs ten minutes is failed, so a node that vanishes mid-install
fails its Job instead of holding the queue.

A running Job is never cut short, even when it is no longer wanted: it may have
written its files and not yet restarted the kubelet, which would leave a node
whose files read as current but whose kubelet never loaded them. For the same
reason the installer checks that the node has a kubelet unit before it writes
anything.

A failed Job is kept for an hour, so its log can be read, and the install is
retried once it is gone.

The cost of only targeting ready nodes is that a node whose kubelet cannot start
is never helped. That is the case of a new node whose bootstrap sets the flags
before the files exist, since the kubelet refuses to start with a missing file.
Node bootstrap has to provide the files for nodes that join later.

## Which Hosts Get Tokens

The provider serves the `hostnames` of every Registry whose `kubernetesOidc`
matches its provider name and audience, in any namespace, plus
`extraRegistries`. Adding a Registry, or a host name to one, updates the
configuration, and so installs on every node again.

Each host appears twice in the configuration: in `matchImages`, which decides
which pulls reach the plugin, and as `--registry`, which decides which ones the
plugin answers with a token. The second is the safety net. A token is a bearer
credential: whoever receives one can replay it against the registry. If someone
widened `matchImages`, the plugin would still refuse to send a token to a host
not listed.

`defaultCacheDuration: 0s` and `cacheType: Token` make the kubelet cache by
token, not by service account, for as long as the token lives, so a pod pulling
several images costs one plugin run.

## Why the Audience Grant

From Kubernetes 1.33, a kubelet may request tokens only for audiences that pods
on its node already mount. No pod mounts the provider's audience, so every token
request would be refused. The operator grants `system:nodes` the permission to
request tokens for that one audience, and nothing more.

## What It Does Not Do

- It does not set the kubelet flags.
- It does not uninstall. Deleting a CredentialProvider removes its objects in
  the cluster, not the files on the nodes, which are inert once the flags are
  gone.
- It does not support nodes without systemd, or other architectures than amd64
  and arm64.
