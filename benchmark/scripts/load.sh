#!/usr/bin/env bash
# One live localhost router at a time; replicate with reversed router order.
set -euo pipefail
[[ $# == 6 ]] || { echo 'usage: load.sh BENCH DATASET RESULTS ROUTER common|unrestricted REPLICA   (ROUTER: a local router from the routers file)'; exit 2; }
bench=$(realpath "$1"); dataset=$(realpath "$2"); out=$3; router=$4; scenario=$5; replica=$6
here=$(cd "$(dirname "$0")" && pwd)
base=$(cd "$here" && python3 -c 'import sys; from routerconf import router, local; u = router(sys.argv[1])["url"].rstrip("/"); sys.exit(f"{sys.argv[1]} is hosted: no load ramps against it") if not local(u) else print(u)' "$router")
case "$scenario" in common) filters=(--common);; unrestricted) filters=();; *) exit 2;; esac
mkdir -p "$out/raw" "$out/configs" "$out/samples"
run_bench() {
  local name=$1 seconds=$2 conf=$3 code=0 sampler=""
  if [[ -n ${BENCH_ROUTER_PID:-} ]]; then
    "$here/sample.py" "$BENCH_ROUTER_PID" "$out/samples/$name.proc.jsonl" &
    sampler=$!
  fi
  timeout -k 5 "$seconds" "$bench" "$conf" "$dataset" "$out/raw/$name.jsonl" || code=$?
  if [[ -n $sampler ]]; then kill "$sampler" 2>/dev/null || true; wait "$sampler" || true; fi
  return "$code"
}
for rate in 1 10 50 100 250 500 1000 2000; do
  curl -fsS --max-time 2 "$base/ready" >/dev/null
  name="$scenario-$router-open-$rate-r$replica"
  conf="$out/configs/$name.json"
  duration=${LOAD_STEP_SECONDS:-20}
  "$here/plan.py" "$conf" "$name" open "$router" "$((rate*duration))" --rps "$rate" --concurrency 128 "${filters[@]}"
  run_bench "$name" "$((duration+30))" "$conf"
  if ! python3 - "$out/raw/$name.jsonl" <<'PY'
import json, sys
with open(sys.argv[1]) as f:
    rows = [r for l in f for r in json.loads(l)["rows"]]
bad = sum(r["result"] not in ("ok", "no_route", "declined") for r in rows)
queued = sum(r["queue_us"] > 5000 for r in rows)
print(f"n={len(rows)} technical errors={bad}, dispatch lag >5ms={queued}")
sys.exit((100 * bad >= len(rows)) or (20 * queued >= len(rows)))
PY
  then
    echo "stop open-loop ramp after $rate RPS; technical errors or client scheduler lag exceeded limit"
    break
  fi
done
for concurrency in 1 4 16 32; do
  name="$scenario-$router-closed-$concurrency-r$replica"
  conf="$out/configs/$name.json"
  "$here/plan.py" "$conf" "$name" closed "$router" 2000 --concurrency "$concurrency" "${filters[@]}"
  # Slow configurations should not keep the box waiting for the entire backlog.
  run_bench "$name" 90 "$conf" || break
done
