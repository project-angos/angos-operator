# Security Model

Who can do what through the operator, and what it does to keep secrets secret.

## The Namespace Is the Boundary

A Registry, its Repositories and Identities, and every Secret they reference
live in one namespace, and that namespace is the trust boundary.

Writing any of them changes what the registry allows. Less obviously, writing
them also reaches the namespace's Secrets. The operator grants the registry read
on every Secret its configuration references, and angos sends some of those
values to other servers: an upstream's credentials go to the upstream, an event
webhook's token goes to the webhook. Someone who may edit a Repository can point
an upstream at a server of their own and name any Secret with `username` and
`password` keys. Someone who may edit a Registry can do the same with any key
of any Secret, through `spec.config`.

So treat write access to these resources in a namespace like read access to its
Secrets:

- Run each Registry in a namespace of its own, holding only its own Secrets.
- Grant write on Registries to the registry's operators.
- Grant write on Repositories and Identities only to people you would trust
  with those Secrets. If teams need self-service, put it behind review, such as
  GitOps.
- Restrict who may create ConfigMaps there too. angos merges any ConfigMap with
  the label `angos.dev/config=<registry>`, including one the operator did not
  write and never checks.

### RepositoryBindings Cross It With Consent

A [RepositoryBinding](../reference/repository-binding.md) lives in another
namespace, and asks a Repository to let that namespace's service accounts pull.
It follows the Gateway API's model: the side that owns the resource consents.
A binding does nothing until its Repository's `bindingNamespaceSelector`
selects the binding's namespace, and the selector is written by whoever may
write the Repository.

A binding grants only `get-manifest` and `get-blob`, to service accounts of its
own namespace, the only ones whose `sub` the rendered rule names. Its values
reach the configuration as quoted CEL literals, never as expressions. It cannot
make its Repository invalid, since only the Repository's own fields are
checked, and a Repository that grows too large is refused alone.

Select namespaces by a label that their own admins cannot set. The built-in
`admin` and `edit` roles do not include updating namespaces, so a label set by
cluster admins, or `kubernetes.io/metadata.name`, which the API server sets,
holds. A selector of `{}` accepts every namespace of the cluster.

## Least Privilege for the Registry

The registry's service account may read every ConfigMap in its namespace, since
a label selector cannot be limited by name. For Secrets, it may read exactly the
ones its live configuration references, by name, and no others. The list is
recomputed on every pass and applied before the documents are written, so a new
reference is readable by the time angos sees it, and a grant goes once nothing
references its Secret.

The scanner gets less: its own ConfigMap and its own Secret. It pulls with an
identity of its own, `angos-scanner`, whose rules allow reading manifests and
blobs and nothing else.

Credentials are referenced, never copied: the configuration holds
`from_secret` references, and angos reads the values itself. A rotated
credential applies within a second, and is never written anywhere else.

## Passwords

A generated password is 32 alphanumerics drawn uniformly, about 190 bits. The
plain password lives only in the Identity's `-credentials` Secret, for whoever
needs to sign in with it.

What angos reads is an Argon2id hash, at angos' own parameters, in the Secret
`<registry>-generated`. Beside the hash the operator records only the
resourceVersion of the Secret holding the password, to know when to hash again.
It stores nothing derived from the password that would be cheaper to
brute-force than the hash. The same holds for a password you supply.

## Trusting the Cluster's Tokens

`kubernetesOidc` makes angos accept this cluster's service-account tokens. On
most clusters, reading the issuer's discovery document and keys needs the role
`system:service-account-issuer-discovery`. The operator binds it to the
registry's own service account, one binding per Registry, rather than to
`system:unauthenticated`, which would publish the cluster's signing keys to
anyone who can reach the API server.

angos then presents its own token to fetch them, but only to an issuer whose
host is `kubernetes.default.svc`. To any other issuer, such as a cloud
provider's public one, it presents nothing: a token sent there could be replayed
against this cluster.

A token must carry the audience `angos`, or the one you set, so a token minted
for another service is refused.

## The Credential Provider

A CredentialProvider is the most privileged thing the operator does. Its install
Jobs run privileged, with the node's root filesystem mounted, and restart the
kubelet. Several things contain that:

- **Who may create one.** CredentialProviders are cluster-scoped, and anyone who
  may create one chooses `installerImage`, which then runs as root on every
  matching node. Grant write on them to cluster administrators only.
- **What runs.** The default installer is the operator's own image, which
  releases sign with cosign. Verify it, and pin `installerImage` by digest if
  you prefer.
- **What is installed.** The installer refuses a binary whose SHA-256 does not
  match the one in the spec, and refuses to install at all on an architecture
  with no checksum.
- **How long it runs.** As long as an install: each Job ends and is removed,
  and nothing privileged runs on the node between installs.
- **Where tokens go.** The kubelet configuration matches only the served hosts,
  and passes each one to the plugin as `--registry`, so the plugin refuses to
  hand a token to any other host even if `matchImages` were widened.

To get tokens for a pull, a kubelet needs permission to request them for the
audience, since Kubernetes 1.33 restricts kubelets to the audiences their pods
mount. The operator grants `request-serviceaccounts-token-audience` on the
provider's audience to `system:nodes`. To grant it, the operator holds that
permission itself, as RBAC requires; only the node authorizer checks it.

## The Operator's Own Privileges

The operator reads and writes Secrets, Roles and RoleBindings in every
namespace, creates ClusterRoles and ClusterRoleBindings, and creates privileged
Jobs in its own namespace. Treat its service account, and write access to
`angos-system`, as cluster-admin.

## Data Is Kept by Default

Two defaults lean towards keeping data:

- A filesystem registry's PersistentVolumeClaim is not deleted with the
  Registry, as a StatefulSet keeps its volumes.
- `global.prune_orphan_namespaces` is `false`, unlike angos' default, so
  deleting or renaming a Repository does not erase its images at the next
  `prune`.

See [Security Model](https://github.com/project-angos/angos/blob/main/doc/explanation/security-model.md)
in the angos documentation for angos' own boundaries.
