#!/usr/bin/env bash
# Stop only the benchmark's own scopes (router-bench-*) on the dedicated box. Preserve all artifacts.
set -euo pipefail
systemctl --user list-units 'router-bench-*' --all --plain --no-legend 2>/dev/null | awk '{print $1}' |
  while read -r unit; do
    systemctl --user stop "$unit" 2>/dev/null || true
  done
