# angos-operator

A Kubernetes operator for [angos](https://github.com/project-angos/angos) 1.14.0 or later. It runs
the registry and its workers, scanner and maintenance jobs, and renders their configuration from
four custom resources. It also installs the kubelet credential provider on nodes, so pods pull with
their own service-account token.
