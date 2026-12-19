#!/usr/bin/env bash
# Fetch the public release inputs. Never source a provider credential here.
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
mkdir -p "$out/raptor"
cd "$out/raptor"
zip=raptor-1.0.2-x86_64-unknown-linux-gnu.zip
url=https://github.com/solanatracker/raptor-binary/releases/download/1.0.2
curl -fsSLo checksums.txt "$url/checksums.txt"
curl -fsSLo "$zip" "$url/$zip"
sha256sum --check --ignore-missing checksums.txt
printf '%s  %s\n' e941b04fd35cff392f257e61135a278313913a829dab9d81391dd00b0ce58ddd "$zip" | sha256sum --check
unzip -o "$zip"
sha256sum --check binary-sha256.txt
printf '%s  %s\n' 55105e3235497f458ee56aa08895f74e814d7e8f13cb2c42d9d6f34f77609ceb raptor.sig | sha256sum --check
