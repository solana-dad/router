#!/usr/bin/env bash
# The dashboard's own check. The router's (checks/gate.sh) does not run it.
set -euo pipefail
cd "$(dirname "$0")"
cargo fmt --all --check
cargo run --locked --release -p dash-site
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo clippy --locked --target wasm32-unknown-unknown \
    -p router-dashboard-web -p dash-seam-web -- -D warnings
cargo test --locked --workspace
