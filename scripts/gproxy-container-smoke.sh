#!/usr/bin/env bash
# Start an image on an empty data directory and check that it serves.
# Usage: scripts/gproxy-container-smoke.sh IMAGE    (ENGINE=podman to use Podman)
set -euo pipefail

image=${1:?usage: gproxy-container-smoke.sh IMAGE}
engine=${ENGINE:-docker}

id=$("$engine" run --detach --publish 127.0.0.1::8787 \
  --env GPROXY_PUBLIC_BASE_URL=http://127.0.0.1:8787 "$image")
trap '"$engine" rm --force --volumes "$id" >/dev/null' EXIT
address=$("$engine" port "$id" 8787/tcp)

for _ in {1..30}; do
  if curl --silent --fail "http://$address/readyz"; then
    curl --silent --show-error --fail "http://$address/console/" | grep '<title>GPROXY</title>' >/dev/null
    "$engine" stop -t 40 "$id" >/dev/null
    status=$("$engine" inspect --format '{{.State.ExitCode}}' "$id")
    test "$status" = 0 || { echo "gproxy exited with $status on SIGTERM" >&2; exit 1; }
    echo "$image serves and stops cleanly"
    exit 0
  fi
  sleep 1
done
"$engine" logs "$id" >&2
echo "$image did not become ready" >&2
exit 1
