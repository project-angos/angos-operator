# How the Operator Works

The operator turns four kinds of Kubernetes resource into a running angos and
its configuration. This page explains how, and why it is built that way.

## The Shape of It

```mermaid
flowchart LR
    subgraph You
        R[Registry]
        Repo[Repository]
        Id[Identity]
        CP[CredentialProvider]
    end
    subgraph Operator
        RC[Registry controller]
        CC[CredentialProvider controller]
    end
    subgraph Namespace["Registry namespace"]
        CM[("ConfigMaps<br/>angos.dev/config=angos")]
        S[("Secrets")]
        W[Server, workers,<br/>scanner, CronJobs]
    end
    subgraph Nodes
        K[kubelet + provider]
    end
    R & Repo & Id --> RC
    RC --> CM & S & W
    W -- watches --> CM & S
    R --> CC
    CP --> CC
    CC -- install Jobs --> K
```

One process runs two controllers. The Registry controller owns everything a
registry needs. The CredentialProvider controller puts the kubelet plugin on
nodes, and reads Registries only to learn which hosts it serves.

## angos Configures Itself from Kubernetes

The design rests on what angos 1.14 can do on its own. It reads its
configuration from ConfigMaps selected by label, merges them, follows
references into Secrets, and watches all of it, reloading within a second of a
change without restarting.

So the operator does not have to push configuration into a running process, nor
restart one to change it. It writes ConfigMaps and Secrets, and angos does the
rest. The operator is not in the registry's request path either: if it stops,
the registry keeps serving with the configuration it has.

## One Document per Resource

Each Registry, Repository and Identity becomes one ConfigMap, holding the part
of the configuration it describes. angos merges them.

This could have been one large ConfigMap. Splitting it gives each document an
owner. A Repository's ConfigMap is owned by the Repository, so deleting the
Repository deletes its section, even if the operator is down. Each document can
also be accepted or refused on its own, which is what keeps one team's mistake
from becoming everyone's problem. See
[Keeping the Configuration Valid](configuration-safety.md).

The Registry's document is built in layers: the operator's defaults, then
`spec.config`, then the keys the typed fields own. `spec.config` exists because
angos has far more settings than a CRD should copy. Anything without a typed
field is written there in angos' own keys, and angos' own documentation applies
to it unchanged. Typed fields exist where the operator must make other objects
agree with the configuration: a volume and its mount, a TLS Secret and its
reference, a scanner and its address, a worker pool and the job queue.

## One Pass Sees Everything

Repositories and Identities are not reconciled one by one. Any change to one of
them, to a RepositoryBinding naming the Registry, to a namespace's labels, or to
the Registry itself, triggers a single pass over the Registry and all of its
children. The pass needs that view: whether a repository name is free depends
on every other repository, and a Repository's rules on the bindings it accepts.

A pass runs in a fixed order:

1. Render the Registry's own document and check it. If it fails, stop and
   change nothing.
2. Render and check each Identity and Repository, with the service accounts
   of the RepositoryBindings each one's selector accepts.
3. Arbitrate the names they claim against what is live.
4. Write the generated Secrets: password hashes, signing key, scanner token.
5. Grant the registry read on every Secret the documents reference.
6. Write the accepted documents.
7. Write the workloads: volume, server, workers, scanner, CronJobs.
8. Delete what is no longer wanted.
9. Report each resource's status, RepositoryBindings included.

The order matters. angos must never see a reference to a Secret it may not yet
read, so the Role comes before the documents. A refused document's previous
version is still counted in step 5, since angos still reads it.

Each pass is complete in itself: it computes what should exist and makes the
cluster match. A pass also runs every five minutes, which is how a rotated
password in a Secret the operator does not own is noticed.

## Restarts Only When angos Needs One

Most of angos' configuration reloads in place, but a few settings are read only
at startup: whether TLS is on, the storage backends, whether a job queue is in
use, the tracing sampling rate, and, for workers, how many jobs of each queue
they run at once.

The operator hashes exactly those into an annotation on the pod template. A
change to one of them changes the template and rolls the pods; any other change
leaves the template alone, and angos reloads. That is why you can edit policies,
repositories and identities all day without a single restart.

## What the Operator Generates

Some values have to exist without anyone choosing them: an identity's password,
the token service's signing key, the scanner's token. The operator generates
them once and keeps them in Secrets, so they survive every later pass. It
stores password hashes, not passwords, where angos reads them. See the
[Security Model](security-model.md).

## The Credential Provider

The second controller has a different job: it changes nodes, not a namespace.
It is explained in [The Credential Provider](credential-provider.md).
