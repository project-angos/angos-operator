# angos-operator Documentation

The angos operator runs [angos](https://github.com/project-angos/angos)
registries on Kubernetes. You describe a registry, its repositories and its
identities as Kubernetes resources; the operator runs the registry, its
workers, scanner and maintenance jobs, and renders their configuration. It can
also install the kubelet credential provider, so pods pull with their own
service-account token.

The documentation follows [Diátaxis](https://diataxis.fr): tutorials to learn,
how-to guides to get a task done, reference to look things up, and explanations
to understand.

## Tutorials

Start here if you are new to the operator.

- [Your First Registry](tutorials/your-first-registry.md): run a registry on kind, push and pull an image, and see how mistakes are caught
- [Pull Images with Service-Account Tokens](tutorials/pull-with-service-account-tokens.md): let pods pull with no password at all

## How-To Guides

### Setting Up

- [Install the Operator](how-to/install-the-operator.md)
- [Configure Storage](how-to/configure-storage.md)
- [Expose the Registry](how-to/expose-the-registry.md)
- [Configure TLS](how-to/configure-tls.md)

### Access

- [Manage Identities](how-to/manage-identities.md)
- [Configure Repositories](how-to/configure-repositories.md)
- [Pull with Service-Account Tokens](how-to/pull-with-service-account-tokens.md)

### Content

- [Mirror an Upstream Registry](how-to/mirror-an-upstream-registry.md)
- [Replicate to Another Registry](how-to/replicate-to-another-registry.md)
- [Scan Images](how-to/scan-images.md)

### Operations

- [Run Job Workers](how-to/run-job-workers.md)
- [Schedule Maintenance](how-to/schedule-maintenance.md)
- [Set angos Options](how-to/set-angos-options.md)
- [Troubleshoot](how-to/troubleshoot.md)

### Contributing

- [Develop and Release](how-to/develop-and-release.md)

## Reference

- [Registry](reference/registry.md)
- [Repository](reference/repository.md)
- [RepositoryBinding](reference/repository-binding.md)
- [Identity](reference/identity.md)
- [CredentialProvider](reference/credential-provider.md)
- [Rendered Configuration](reference/rendered-configuration.md): precedence, owned keys, validation, claims, restarts
- [Generated Objects](reference/generated-objects.md): every object the operator creates, and when it goes
- [Operator](reference/operator.md): commands, environment, permissions, events, requirements

## Explanation

- [How the Operator Works](explanation/architecture.md)
- [Keeping the Configuration Valid](explanation/configuration-safety.md)
- [Security Model](explanation/security-model.md)
- [The Credential Provider](explanation/credential-provider.md)

## angos Itself

The operator renders angos' configuration but does not replace its
documentation. For CEL policies, configuration keys, the CLI and the APIs, see
the [angos documentation](https://github.com/project-angos/angos/blob/main/doc/index.md).
