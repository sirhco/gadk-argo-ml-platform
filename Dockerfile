# syntax=docker/dockerfile:1
# The digests are those of the multi-architecture indexes; Dependabot updates them. When the Rust
# version changes, change mise.toml too.
FROM rust:1.100.1-slim-bookworm@sha256:47145dcd375f5f2a29b245a79009b5a341c6001cf42e9bff5f5e5ab9f4abf16a AS build
WORKDIR /src
COPY . .
# Only downloads are cached: they are stored by version or commit, so they are the same for every
# checkout and architecture. Never cache target/, which Cargo checks by modification time: the
# image could then hold another checkout's code. Cargo's own lock file is outside the mounts, so
# `locked` keeps two builds from writing at once.
RUN --mount=type=cache,id=runner-cargo-registry,sharing=locked,target=/usr/local/cargo/registry \
    --mount=type=cache,id=runner-cargo-git,sharing=locked,target=/usr/local/cargo/git \
    cargo build --locked --release --package runner && cp target/release/runner /runner

FROM gcr.io/distroless/cc-debian12:nonroot@sha256:9dac0a79194e45a7da0158a9c6da57b217585af0786db3845d1f0ec1a0dd182f
# Connects the package on ghcr.io to this repository.
LABEL org.opencontainers.image.source=https://github.com/sirhco/gadk-ml-platform
ARG GIT_SHA=unknown
ARG BUILD_ID=unknown
ENV GIT_SHA=$GIT_SHA BUILD_ID=$BUILD_ID
COPY --from=build /runner /runner
EXPOSE 8080
ENTRYPOINT ["/runner"]
