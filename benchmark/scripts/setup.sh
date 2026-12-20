#!/usr/bin/env bash
# Build the pinned Daddy's Router. Never source a provider credential here.
set -euo pipefail
out=${1:?usage: setup.sh ARTIFACT_DIRECTORY}
[[ $(uname -sm) == 'Linux x86_64' ]]
mkdir -p "$out"
out=$(cd "$out" && pwd)
sha=96aad60c5ec182f0bd30e380d4837c9ec2d2c992
if [[ ! -d $out/router/.git ]]; then
  git clone https://github.com/solana-dad/router "$out/router"
fi
(cd "$out/router"; git checkout --detach "$sha"; test -z "$(git status --porcelain)"; { time cargo build --release --locked -j2 -p dad-router-bin; } 2>&1 | tee "$out/dad-build.log")
# The other routers are yours to fetch: put each release in its own directory under
# "$out", check it against its publisher's checksums, and describe it in the routers file.
