FROM rust:1.100-slim AS builder
WORKDIR /src
ARG GIT_SHA=dev
ARG BUILD_ID=local
ENV GIT_SHA=${GIT_SHA}
ENV BUILD_ID=${BUILD_ID}
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release --locked

FROM gcr.io/distroless/cc-debian12:nonroot
COPY --from=builder /src/target/release/webhook-ingestor /usr/local/bin/webhook-ingestor
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/webhook-ingestor"]
