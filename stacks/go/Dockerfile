FROM golang:1.27-alpine AS builder
WORKDIR /src
ARG GIT_SHA=dev
ARG BUILD_ID=local
COPY go.mod ./
COPY cmd ./cmd
COPY internal ./internal
RUN CGO_ENABLED=0 GOOS=linux go build -trimpath \
    -ldflags "-s -w -X main.gitSHA=${GIT_SHA} -X main.buildID=${BUILD_ID}" \
    -o /out/webhook-ingestor ./cmd/webhook-ingestor

FROM gcr.io/distroless/static-debian12:nonroot
COPY --from=builder /out/webhook-ingestor /usr/local/bin/webhook-ingestor
EXPOSE 8080
ENTRYPOINT ["/usr/local/bin/webhook-ingestor"]
