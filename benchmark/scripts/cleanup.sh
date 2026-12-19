#!/usr/bin/env bash
# Stop only the named benchmark scopes on the dedicated box. Preserve all artifacts.
set -euo pipefail
for unit in router-bench-dad router-bench-raptor; do
  systemctl --user stop "$unit.service" 2>/dev/null || true
done
