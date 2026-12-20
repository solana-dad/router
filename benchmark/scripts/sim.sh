#!/usr/bin/env bash
# Funded-address simulation pass: quote, unsigned build, simulateTransaction with
# sigVerify off as a public holder of the input token. Nothing is signed or sent.
# usage: [JIT_ROUTERS='a b'] sim.sh DATASET OUT.jsonl ROUTER...   (names from the routers file;
# RPC_URL/RPC_TOKEN from the provider env)
set -uo pipefail
here=$(cd "$(dirname "$0")" && pwd)
dataset=$1 out=$2; shift 2
usdc=CBEADkb8TZAXHjVE3zwad4L995GZE7rJcacJ7asebkVG   # USDC in its ATA, SOL
jup=9WzDXwBbmkg8ZTbNMqUxvQRAyrZzDsGYdLVL9zYtAWWM    # JUP in its ATA, SOL
cases=("SOL/USDC/100 $usdc" "USDC/SOL/100 $usdc" "SOL/USDC/10000 $usdc" "USDC/SOL/10000 $usdc" "JUP/SOL/100 $jup" "SOL/JUP/1000 $jup")
for rep in 1 2; do
  for c in "${cases[@]}"; do
    set -- $c "$@"; id=$1 taker=$2; shift 2
    for router in "$@"; do
      timeout -k 2 40 "$here/unsigned.py" "$router" "$dataset" "$id" "$out" --taker "$taker" || echo "sim $router $id failed $?"
    done
  done
done
# JIT_ROUTERS: the routers that take jitRouting, each also built with it false, auto and true.
for router in ${JIT_ROUTERS:-}; do
  for jit in false auto true; do
    for id in SOL/USDC/100 USDC/SOL/10000; do
      timeout -k 2 40 "$here/unsigned.py" "$router" "$dataset" "$id" "$out" --taker "$usdc" --jit "$jit" || echo "sim $router $id jit=$jit failed $?"
    done
  done
done
