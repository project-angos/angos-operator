# syntax=docker/dockerfile:1
# A static musl binary on scratch, built as the angos image is.
FROM --platform=$BUILDPLATFORM rust:bookworm AS build
ARG TARGETARCH
RUN dpkg --add-architecture "$TARGETARCH" && apt-get update && \
    apt-get install -y "musl-tools:$TARGETARCH" "crossbuild-essential-$TARGETARCH" && \
    case "$TARGETARCH" in amd64) echo x86_64-unknown-linux-musl ;; arm64) echo aarch64-unknown-linux-musl ;; esac > /target && \
    rustup target add "$(cat /target)"
# aws-lc-sys needs these for cross-compilation.
ENV CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-Clink-self-contained=yes -Clinker=rust-lld"
ENV CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="-Clink-self-contained=yes -Clinker=rust-lld"
WORKDIR /buildroot
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/buildroot/target \
    cargo build --release --target "$(cat /target)" && \
    cp "target/$(cat /target)/release/angos-operator" /angos-operator

FROM scratch
# For the credential provider installer's download.
COPY --from=build /etc/ssl/certs/ca-certificates.crt /etc/ssl/certs/ca-certificates.crt
COPY --from=build /angos-operator /angos-operator
USER 65532:65532
ENTRYPOINT ["/angos-operator"]
