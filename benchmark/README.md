# Router benchmark

This standalone workspace tests public Daddy's Router against other routers you run on the same host and against hosted quote APIs, any that speak the same quote API. It does **not** sign or broadcast. Build or run on a dedicated Linux x86-64 host; use the development machine only for a smoke test. Do not copy existing wallets or consumer credentials to the host.

## Build and prepare

```sh
cd benchmark
cargo test --locked
cargo build --release --locked
scripts/discover.sh > environment.txt
scripts/setup.sh /path/to/bench-artifacts  # or ship the already built and hashed artifacts
```

Pinned Daddy source: `96aad60c5ec182f0bd30e380d4837c9ec2d2c992`. Fetch every other router's release yourself, check it against its publisher's checksums, record those hashes with the results, and keep any companion file the release ships (a signature, a licence file) next to its executable: `scripts/router.py` mounts the executable's whole directory read-only. No router's integrity controls are changed.

## Describe the routers

Copy `configs/routers.example.json` to `configs/routers.json` (or point `BENCH_ROUTERS` at your copy) and give each router you compare a name. Nothing in the code names a router other than `dad`: every script takes these names.

- `url`: the base URL. Quotes are `GET <url>/quote?inputMint&outputMint&amount&slippageBps`, unsigned builds `POST <url>/swap` with `quoteResponse` and `userPublicKey`. A `127.0.0.1` or `localhost` URL is local; anything else is hosted, never load-tested.
- `version`: what the run measured (a commit, a release, `hosted`).
- `key_env`, `key_header`: the environment variable holding the router's API key and the header it goes in (default `x-api-key`). The key stays in the environment and is redacted from every output.
- `interval_ms`, `keyless_interval_ms`: the least time between paired rounds the API allows, with its key and without it. A paired run waits the largest of its targets'; a hosted target that sets none gets 1.1 s.
- `common_filters`: the query parameters that restrict it to the common pool, one direct hop (`{common_pools}` is `configs/common-pools.txt`). `ready_filters` and `ready_log`: the readiness probe's query, and a line its log prints once its index is complete.
- `swap`: extra fields for its build request (`{"serialize": true}` for Daddy).
- `launch` (local routers other than Daddy): the `env`, `args`, `common_args` and `budget_args` `scripts/router.py` starts it with; `{rpc_url}`, `{feed_url}`, `{feed_token}`, `{rps}`, `{workers}`, `{budget_mib}` and `{common_pools}`/`{common_mints}` are filled in.

Answers are read whichever names the API uses for the same fields: `inAmount`/`outAmount`/`otherAmountThreshold` or `amountIn`/`amountOut`/`minAmountOut`, and a route step's pool as `swapInfo.ammKey` or `pool`. A router whose answer has neither set is recorded as `invalid_quote`, not silently compared.

`datasets/mainnet.json` freezes the study universe and price snapshot. To refresh prices, run `scripts/dataset.py NEW_DATASET.json`; retain the old and new input files as distinct experiments. Mint decimals, program owners, Token-2022 extensions and the common pool's owner come from one confirmed `getMultipleAccounts` response; USD conversion is integer/rational. DexScreener market prices (including recent pool selection) are **sizing inputs**, not benchmark truth. The `negative_control` is a candidate with no price of its own; its side of the swap is one whole token, not $1. `multihop_candidate` and `negative_control` are labels for hypotheses; use observed routes/refusals to adjudicate them.

## Boot the host and run the paired quality phase first

Use Debian 13 or another Linux with compatible glibc, unprivileged user namespaces/bubblewrap, Python 3, CA roots, and cgroup v2 with a user systemd instance. Prefer at least 8 dedicated vCPU, 32 GiB RAM, 80 GiB free SSD/NVMe and a 1 Gb/s link. Only SSH inbound; routers and metrics must remain on `127.0.0.1` (Daddy on 4700 and 9104, the others on the ports in their `url`). Allow outbound DNS and HTTPS (gRPC requires HTTP/2) to the selected provider, whatever index or data service a local router fetches at startup, and the hosted APIs. A 32 GB VM cannot give **each** router 32 GiB alongside the OS and sampler.

Make a mode-0600 `provider.env` outside the repo based on `.env.example`. Use a test key that expires or that you revoke afterwards, with RPC send disabled and bounded RPC/gRPC entitlements. `RPC_TOKEN` is path auth; configure `RPC_URL` alone for providers with a different supported URL auth mechanism. A hosted API's own key goes in the variable its `key_env` names; set its `interval_ms` and `keyless_interval_ms` from the limits it publishes. Point `url` at the exact quote endpoint you mean to measure; if it stops serving, do not silently substitute another of the provider's endpoints.

As the benchmark user, with artifacts and outputs outside the repo:

```sh
root=$PWD                        # absolute workspace path
art=/path/to/bench-artifacts
out=/path/to/results
bench=$root/target/release/dad-router-benchmark
mkdir -p "$out"/{raw,configs,charts}
# `provider.env` is an EnvironmentFile, not a command-line argument containing a key.
systemd-run --user --unit router-bench-dad -p MemoryMax=10G -p MemorySwapMax=0 \
  -p EnvironmentFile=/path/to/provider.env -p StandardOutput="append:$out/dad.log" \
  -p StandardError=inherit "$root/scripts/router.py" dad "$art/router/target/release/dad-router" "$out/dad-state" unrestricted --budget-gib 8
systemd-run --user --unit router-bench-local-b -p MemoryMax=17G -p MemorySwapMax=0 \
  -p EnvironmentFile=/path/to/provider.env -p StandardOutput="append:$out/local-b.log" \
  -p StandardError=inherit "$root/scripts/router.py" local-b "$art/local-b/its-binary" "$out/local-b-state" unrestricted --workers 6
scripts/ready.py dad "$out/dad.log" "$out/raw/dad-readiness.jsonl" &
a=$!
scripts/ready.py local-b "$out/local-b.log" "$out/raw/local-b-readiness.jsonl" &
b=$!
wait "$a" && wait "$b"
scripts/plan.py "$out/configs/best-price.json" best-price paired dad,local-b,hosted-a 1092
"$bench" "$out/configs/best-price.json" datasets/mainnet.json "$out/raw/best-price.jsonl"
```

`local-b` and `hosted-a` are the names in your routers file. Inject a hosted API's key into the benchmark client only when available; the binary launchers do not inherit it. `1092 = 6 × 182` balances all case IDs over the deterministic shuffled schedule. Readiness alone is insufficient: require indexed sync and advancing quote slots. Rotate or start fresh logs and state dirs at configuration changes. Do not resume a paired capture across settings/dataset changes; resumptions across process restarts must retain their timestamp discontinuities. Begin copying allowlisted evidence (`raw/`, sanitized startup logs, `configs/`, datasets, environment and checksums) off the host when the first samples are flushed; do not copy credentials or router state. An interrupted final JSONL line is incomplete; the runner truncates only that final line on a matching manifest. Keep each throughput run in a separate file.

## Then isolate local performance and memory

1. Take a synchronized **common** paired baseline, then benchmark each router individually. Restart Daddy with `common` (`--budget-gib 1` for the one-pool smoke), each other local router with `common` (its `common_args`) and separately pinned CPU affinity. Use `--common` in the quote plan. This is intentionally a narrow SOL/USDC Whirlpool test on one on-chain-owned pool, both directions, one hop; it does not establish parity across all DEXs. A router's startup allowlist can still load a large index. If a provider rejects a router's unrestricted subscription, record the rejection and label a lane restricted through its `args` as filtered; do not compare that lane as its full coverage. Never infer filtering from flags/index sizes: the runner rejects every served route outside the requested pool. JIT is off in these requests; no split is possible with a single eligible pool. Report the memory difference as process/index footprint, not footprint for identical resident pools.
2. Repeat isolated ramps in **unrestricted** runtime settings, no router's own low-memory mode; same dataset for all, record technical errors and no-route rates separately. There is no basis to treat a hosted API's p99 as engine time. Use fixed disjoint CPU sets for the router and client/sampling; alternate router order for three replicas, preserving the same core set and provider limits. Set `BENCH_ROUTER_PID` to the server PID (not `bwrap`) to sample each run. Use `scripts/load.sh "$bench" DATASET "$out" dad common 1` (and the same for each local router name) after stable readiness. The script warms the router separately in each invocation of the runner without counting warm-up samples, uses deterministic open-loop arrivals/explicit queue drops and closed-loop user counts, and stops a ramp when there is excessive error or client scheduling lag. Do not use any of these load levels against hosted endpoints. A timeout ends a closed-loop lane; keep its partial log, not a synthetic zero.
3. Run **memory-constrained** individually at 1, 2, 4, 8, 16 GiB when the provider and host permit. Compare reported process RSS, cgroup peak/events, indexed pools and quote coverage/price. Set the same cgroup hard limit per pair of trials with `MemorySwapMax=0` and no `MemoryHigh`. Record the separate measured application settings; Daddy's memory ledger is not RSS, and a router's own memory setting (its `budget_args`, given `{budget_mib}`) is a threshold, not a kernel cap. Leave space for the OS. `light` is a separate Daddy fallback when the feed does not carry transactions, not equivalent to another router's low-memory mode or Daddy full. On each phase capture `/ready`, Daddy `/venues` and `:9104/metrics`, each other router's RPC/index log and `scripts/sample.py <actual-server-pid> <outfile>`; compute CPU-tick deltas with `getconf CLK_TCK`. Identify namespace-wide NIC counters as such, not per-router gRPC. Do not include startup and warm-up samples in steady-state CPU per quote. If RPC counters continuously hit the provider cap, or a router's feed reports dropped updates/reconnects, preserve those data and report impaired freshness independently.
4. Exercise **unsigned builds** using `scripts/unsigned.py local-b datasets/mainnet.json SOL/USDC/100 "$out/unsigned.jsonl"` and representative size, liquidity and token buckets for each router (`scripts/sim.sh` for the funded-address pass). For a router that takes `jitRouting`, test `--jit false`, `auto`, `true` as separate quote+build runs (`JIT_ROUTERS` in `sim.sh`). The script uses a deterministic public address with no known private key and no funded account. `InvalidAccountForFee` and similar failures cannot establish swap executability or CU. Compare byte/account/ALT counts, fee requests, and only report execution CUs and output when a coherent local simulation with test state provides them. Dad's new V1 build format and documented JIT kernel folding are not automatically equivalent to another router's JIT routing (different execution models and deployed kernel prerequisites). Record what the live service accepted. No claim about real landing follows from this benchmark.
5. For **freshness/resilience**, use quote context and per-step slots as separate observations, sample chain tip on the same provider, preserve any feed gap logs, compare cold vs persistent restarts with separate state dirs, and only inject disconnects at a local network boundary. A context slot labels the response, not necessarily every pool's state. `scripts/tip.py` records a read-only processed tip; the analyzer pairs a quote with the last sample no more than 15 s earlier. Negative gaps are possible and the result is not the true contemporaneous chain lag. Never stress a public RPC/stream to force disconnects. Stop only the benchmark's `router-bench-*` services with `scripts/cleanup.sh`, and turn the box off once the retained sample files are copied off it.

## Analysis

```sh
scripts/analyze.py "$out/raw/best-price.jsonl" "$out/raw/common-paired.jsonl" \
  --summary "$out/summary.csv" --charts "$out/charts" --samples "$out/samples" --tip "$out/host/tip.jsonl"
```

`scripts/final.py "$out/raw/best-price.jsonl" "$out/charts"` draws the main view: mean regret against the best quote of each group (on the groups where every router answered, bootstrap over groups) against client p50 latency, beside each router's coverage; plus the per-group difference against Daddy and coverage by token category.

Use a separate Python environment with `matplotlib` for charts. Inputs to the analyzer are quote group JSONL files with matching manifests (not readiness or process sample logs). The dataset and exact filter configuration are copied into each manifest. Raw rows preserve group/request identity, exact atom strings, route and native fee/impact fields, HTTP status, server timing text and e2e clock measurements. Quoted output is **what the provider said**, not a simulated fill. Never multiply `timeTaken` into client latency. `Server-Timing` durations are protocol milliseconds; provider `timeTaken` values are preserved as supplied. Queue delay and scheduled-to-completion include open-loop misses (label the latter separately from successful HTTP response time). P99 requires 1,000 successful samples per row, P99.9 at least 10,000; retain max and the number of observations. Mark the sustainable operating point only if all three replicas are below 1% technical error and the offered load was actually dispatched; include coverage and p99 separately.

Deltas and win/loss/tie compare exact input and output mints and **equal full input**; partial / different input is not a losing price. Baseline-only, candidate-only and neither-valid counts stay visible. Regret is relative to each group's best valid output. Matched groups are the bootstrap unit; comparisons over a short live market window are not independent across consecutive slots, so intervals are descriptive. Inspect quote slot gaps, dispatch gaps, the per-case distributions and stale routes before claiming any price edge. Published comparison charts must distinguish smoke, common and unrestricted conditions, as well as local and hosted endpoints. No service is deployed by this workspace.
