# syntax=docker/dockerfile:1
FROM rust:1.99.1-slim-bookworm AS build
WORKDIR /src
COPY . .
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/usr/local/cargo/git \
    --mount=type=cache,target=/src/target \
    cargo build --locked --release --package runner && cp target/release/runner /runner

FROM gcr.io/distroless/cc-debian12:nonroot
ARG GIT_SHA=unknown
ARG BUILD_ID=unknown
ENV GIT_SHA=$GIT_SHA BUILD_ID=$BUILD_ID
COPY --from=build /runner /runner
EXPOSE 8080
ENTRYPOINT ["/runner"]
