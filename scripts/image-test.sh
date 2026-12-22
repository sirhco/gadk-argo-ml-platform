#!/usr/bin/env bash
# Builds the image and checks it from the outside. Set IMAGE to test one already built.
set -euo pipefail
cd "$(dirname "$0")/.."

if ! docker info >/dev/null 2>&1; then
  if [ -n "${CI:-}" ]; then
    echo "image test: Docker is required in CI" >&2
    exit 1
  fi
  echo "image test: skipped, Docker is not available"
  exit 0
fi

# Unique, so that runs in several checkouts do not use each other's image or containers.
name="runner-image-test-$$-$RANDOM"
built=
cleanup() {
  docker rm --force --volumes "$name-runner" "$name-db" "$name-files" >/dev/null 2>&1 || true
  docker network rm "$name" >/dev/null 2>&1 || true
  [ -z "$built" ] || docker image rm "$built" >/dev/null 2>&1 || true
}
trap cleanup EXIT
if [ -z "${IMAGE:-}" ]; then
  IMAGE="$name:latest"
  built=$IMAGE
  # Without --load, some builders keep the image in their cache only.
  docker build --load --tag "$IMAGE" .
fi
fail() {
  echo "image test: $1" >&2
  docker logs "$name-runner" >&2 2>/dev/null || true
  exit 1
}

user=$(docker image inspect --format '{{.Config.User}}' "$IMAGE")
case "$user" in "" | 0 | 0:* | root | root:*) fail "runs as root ('$user')" ;; esac
# The unpacked files: depending on its image store, `docker image inspect` gives the compressed size.
docker create --name "$name-files" "$IMAGE" >/dev/null
size=$(docker export "$name-files" | wc -c | tr -d ' ')
[ "$size" -lt 150000000 ] || fail "is $size bytes, over 150 MB"
if docker run --rm --entrypoint /bin/sh "$IMAGE" -c true >/dev/null 2>&1; then
  fail "has a shell"
fi

docker run --rm --volume "$PWD/examples/team:/team:ro" "$IMAGE" validate \
  --agent /team/agents/support-bot --models /team/models.yaml --tools /team/tools.yaml \
  || fail "examples/team is not valid"

docker network create "$name" >/dev/null
docker run --detach --name "$name-db" --network "$name" \
  --env POSTGRES_HOST_AUTH_METHOD=trust postgres:17-alpine >/dev/null
for _ in $(seq 60); do
  # Over TCP: during its setup the container answers only on a socket.
  docker exec "$name-db" pg_isready --host 127.0.0.1 --quiet && break
  sleep 0.5
done
docker run --detach --name "$name-runner" --network "$name" --publish 127.0.0.1::8080 \
  --env SESSION_DATABASE_URL="postgres://postgres@$name-db/postgres" --env MODEL_KEY=unused \
  --volume "$PWD/crates/runner/tests/fixtures/image:/team:ro" "$IMAGE" serve \
  --agent /team/agent --models /team/models.yaml --tools /team/tools.yaml \
  --platform /team/platform.yaml >/dev/null
url="http://$(docker port "$name-runner" 8080/tcp | head -n 1)"

status() { curl --silent --output /dev/null --write-out '%{http_code}' "$@" || true; }
for _ in $(seq 60); do
  [ "$(status "$url/readyz")" = 200 ] && break
  sleep 0.5
done
[ "$(status "$url/readyz")" = 200 ] || fail "is not ready"
[ "$(status "$url/healthz")" = 200 ] || fail "is not healthy"
[ "$(status --request POST --data '{}' "$url/run")" = 401 ] || fail "ran without credentials"

# The runner is PID 1, which gets no default signal handling. After 60 seconds Docker kills it.
docker stop --time 60 "$name-runner" >/dev/null
code=$(docker inspect --format '{{.State.ExitCode}}' "$name-runner")
[ "$code" = 0 ] || fail "exited with $code on SIGTERM"
echo "image test: ok ($size bytes unpacked, user $user)"
