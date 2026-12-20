# Develop and Release

Build, test and release the operator.

## Prerequisites

- Rust 1.88 or later
- Docker and kind, for the end-to-end test
- A checkout of [angos](https://github.com/project-angos/angos) beside this one,
  to test against an unreleased angos

## Run the Checks

The same as CI's `checks` job:

```bash
cargo fmt -- --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo run -q -- crds | diff -u deploy/crds.yaml -
```

`cargo test` covers rendering, arbitration, validation and the object builders,
without a cluster.

## Change the API

The CRDs are generated from `src/crd.rs`. After changing a type, regenerate
them, and commit the result:

```bash
cargo run -- crds > deploy/crds.yaml
```

CI fails when `deploy/crds.yaml` does not match the code.

## Run the End-to-End Test

```bash
docker build -t localhost/angos-operator:e2e .
test/e2e.sh
```

The Registry runs the operator's default angos image, which the node pulls, as
in CI. To test a local build of angos instead, which the script loads into kind:

```bash
docker build -t localhost/angos:dev ../angos
ANGOS_IMAGE=localhost/angos:dev test/e2e.sh
```

The script creates the kind cluster `angos-operator-e2e` unless it exists, and
changes its node's kubelet flags, so do not point `KIND_CLUSTER` at a cluster
you use. On failure it prints the operator's and registry's logs and keeps the
namespaces for inspection.

| Variable           | Default                                    |
| ------------------ | ------------------------------------------ |
| `KIND_CLUSTER`     | `angos-operator-e2e`                       |
| `ANGOS_IMAGE`      | none: the operator's default angos image   |
| `OPERATOR_IMAGE`   | `localhost/angos-operator:e2e`             |
| `PROVIDER_VERSION` | `v1.0.0`                                   |
| `KIND_NODE_IMAGE`  | `kindest/node:v1.35.0`                     |
| `PORT`             | `18000`, the local end of the port-forward |

`KIND_NODE_IMAGE` applies only when the script creates the cluster; to test
another Kubernetes version, name a new cluster with `KIND_CLUSTER`. CI runs the
test on Kubernetes 1.34, the oldest the operator supports, and on 1.35, each on
the `kindest/node` image built for CI's kind version, pinned by digest. The
test deploys no scanner, the only part that needs 1.35.

## Release

1. Set the version in `Cargo.toml`, and the image tag in
   `deploy/operator.yaml`, to the same version.
2. Merge to `main`.
3. Tag it, and push the tag:
   ```bash
   git tag v0.2.0
   git push origin v0.2.0
   ```

CI then checks that `Cargo.toml` and `deploy/operator.yaml` are at the tag's
version, publishes a signed multi-arch image to GHCR, and creates a GitHub
release with `deploy/crds.yaml` and `deploy/operator.yaml`.

The version matters beyond the image tag: a CredentialProvider without
`installerImage` installs with the operator image of the operator's own
`Cargo.toml` version.
