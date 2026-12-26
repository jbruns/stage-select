#!/bin/bash
# PROTOTYPE for #519. Builds chd-writer and the repo's pinned chdman (the Dockerfile's `chdman` target) for Linux,
# then runs compare.sh for each case in a throwaway container, on a Docker volume so nothing touches the checkout.
#
#   run.sh [CASE[:SCALE[:THREADS]] ...]      default: every case
set -eu
here=$(cd "$(dirname "$0")" && pwd); repo=$(cd "$here/../.." && pwd)
out=${OUT:-/tmp/p519}; mkdir -p "$out/chdman"
[[ -x $out/chdman/chdman ]] || docker buildx build --target chdman --output "type=local,dest=$out/chdman" "$repo"
docker run --rm -v "$here":/src -v p519-cargo:/usr/local/cargo/registry -v p519-target:/target -e CARGO_TARGET_DIR=/target \
  -w /src rust:1.99.1-bookworm sh -c 'cargo build --release --locked -q && cp /target/release/chd-writer /target/chd-writer'
docker build -q -t p519-run - >/dev/null <<'DOCKER'
FROM debian:12-slim
RUN apt-get update && apt-get install -y --no-install-recommends time bc && rm -rf /var/lib/apt/lists/*
DOCKER
cases=("$@")
[[ ${#cases[@]} -gt 0 ]] || cases=(cd-single cd-multi cd-gaps cd-multisession cd-mode2 gd-3 gd-5 dvd cd-single::0 cd-multi::0 gd-5::0 dvd::0 cd-big::0 gd-big::0 dvd-big::0)
for c in "${cases[@]}"; do
  IFS=: read -r name scale threads <<<"$c"
  threads=${threads:-1}; [[ $threads == 0 ]] && threads=$(docker info --format '{{.NCPU}}')
  docker run --rm --privileged -v p519-target:/target:ro -v "$out/chdman":/chdman:ro -v p519-work:/work -v "$here":/src:ro \
    -e PATH=/chdman:/target:/usr/bin:/bin -e KEEP="${KEEP:-}" p519-run /src/compare.sh "$name" "${scale:-1}" "$threads"
done
