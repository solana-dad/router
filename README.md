# Daddy's router

A Solana swap router built from protocol modules. Each protocol is one
folder with its accounts, quote math, swap instruction, trade decoder, and
a proof that they match the on-chain program.

Start with [the quick start](docs/quick-start.md), [how it
works](docs/how-it-works.md) and [what it does on solana.dad and
elsewhere](docs/solana-dad.md). The interface is in [the HTTP
reference](docs/reference/http.md) and [the settings](docs/settings.md).
[The dashboard](dashboard/README.md) is an optional program beside the
router that keeps what it did and shows it in the browser.

## The protocol modules

| Folder | Venue |
|---|---|
| `venues/add-decimals` | Saber (Decimals): wrappers that mint a token of more decimals against the one they hold, and give it back, at a fixed rate |
| `venues/aldrin` | Aldrin: the constant-product pools of its first AMM program |
| `venues/archer` | Archer: a batch-auction order book of maker books, quoted from the resting levels |
| `venues/bankineco` | Perena Star: vaults whose shares are savings dollars, minted and burnt for the vault's base asset at the vault's own price of a share, less its fee each way |
| `venues/bonkswap` | Bonkswap: constant-product pools on reserves the pool's own account keeps |
| `venues/boop-fun` | Boop.fun: one launch curve per coin, paid in native SOL, until it graduates |
| `venues/byreal` | Byreal: concentrated liquidity, a fixed fee taken from the input |
| `venues/crema` | Crema: concentrated liquidity, a fixed fee taken from the input |
| `venues/deriverse` | Deriverse: a hybrid order book and pool, filled from both |
| `venues/dexlab` | DexLab: constant-product pools on its deploy of the program FluxBeam runs, Token-2022 mints included |
| `venues/dlmm-pro` | Meteora DLMM Pro: concentrated liquidity and limit orders on ticks, with a fee that grows with volatility |
| `venues/fluxbeam` | FluxBeam: constant-product pools on its token-swap deploy, with an owner fee and Token-2022 transfer fees |
| `venues/gavel` | Gavel: the constant-product pools of Ellipsis Labs' Plasma, with the virtual limit order at each leader window's snapshot, either side pinned either way |
| `venues/guacswap` | Guacswap: constant-product pools on a deploy of Bonkswap's source |
| `venues/heaven` | Heaven: launchpad pools that trade from their first slot, with fees set by market cap |
| `venues/helium` | Helium's treasuries: MOBILE and IOT redeemed for the HNT held for them, one way |
| `venues/huma` | Huma: USDC deposited for PST, or for the mode that earns none, and withdrawn at once |
| `venues/hylo-exchange` | Hylo Exchange: hyUSD and a leveraged token against each token that backs them, at Pyth's price less a fee, and hyUSD against USDC |
| `venues/jup-earn` | Jupiter Lend Earn: a token lent for its interest-bearing token and back, at the rate of the lending market JupLend's pools share |
| `venues/juplend` | JupLend: pools whose reserves are positions in a lending market, inside a range around a center price |
| `venues/m-swap` | M Swap: the dollars backed by M0's M, swapped one for another at what each is worth |
| `venues/manifest` | Manifest: an order book, quoted by walking the resting orders |
| `venues/memefun` | MemeFun: one launch curve per coin that never graduates, paid in wrapped SOL |
| `venues/metadao` | MetaDAO: the pool each futarchy DAO trades its token in, a proposal's arbitrage included |
| `venues/meteora-damm-v1` | Meteora DAMM v1: pools of shares of Meteora vaults, constant product or stable curve |
| `venues/meteora-damm-v2` | Meteora DAMM v2: pools priced on their own tracked reserves, with scheduled or dynamic fees |
| `venues/meteora-dbc` | Meteora DBC: launch curves of up to twenty segments that migrate into a pool when complete |
| `venues/meteora-dlmm` | Meteora DLMM: liquidity in single-price bins, with a fee that grows with the bins crossed |
| `venues/moonit` | Moonit: one launch curve per coin, paid in native SOL |
| `venues/omnipair` | Omnipair: constant-product pairs that lend their reserves, priced with the interest owed at the clock's slot |
| `venues/openbook-v2` | OpenBook V2: an order book, quoted by walking the resting orders and taken in whole lots |
| `venues/orca-v1` | Orca V1: legacy constant-product pools on the original SPL Token Swap deploy |
| `venues/orca-v2` | Orca V2: constant-product pools on Orca's second SPL Token Swap deploy |
| `venues/orca-whirlpool` | Orca Whirlpool: concentrated liquidity under a fixed or adaptive fee |
| `venues/pancakeswap` | PancakeSwap: concentrated liquidity, a fixed fee taken from the input |
| `venues/penguin` | Penguin: constant-product pools on a deploy of SPL Token Swap |
| `venues/perena` | Perena: Numeraire's pools of two stablecoins or three, each coin on a curve of its own against the pool's unit of account, the input or the output pinned |
| `venues/pumpfun` | Pump.fun: the bonding curve |
| `venues/pumpswap` | PumpSwap: the constant-product pools Pump.fun curves migrate into |
| `venues/raydium-clmm` | Raydium CLMM: concentrated liquidity, with Token-2022 transfer fees |
| `venues/raydium-cpmm` | Raydium CPMM: constant-product pools, with a creator fee and Token-2022 transfer fees |
| `venues/raydium-launchlab` | Raydium LaunchLab: launch curves that migrate into a CPMM pool |
| `venues/raydium-v4` | Raydium AMM v4: constant-product pools priced on their vaults |
| `venues/rise` | Rise: one floor-price market per coin, minted and burnt on its curve against a collateral |
| `venues/saber` | Saber: stable-swap pools of two vaults, the amplification's ramp, the trade fee on the output and the admin's share of it |
| `venues/sanctum-infinity` | Sanctum Infinity: INF and each stake pool's token of its one pool, against wrapped SOL, at what each is worth |
| `venues/sanctum-multi` | Sanctum Multi: the same program on Sanctum's deploy for stake pools of several validators |
| `venues/sanctum-single` | Sanctum Single: the same program on Sanctum's deploy for stake pools of one validator |
| `venues/sanctum-sols` | Sanctum SOLS: pools that mint their token for SOL and give the SOL back for it, one for one, out of the lamports the pool holds |
| `venues/saros` | Saros: constant-product pools on a deploy of SPL Token Swap, most charging only the owner's fee |
| `venues/saros-dlmm` | Saros DLMM: liquidity in single-price bins, a volatile fee, and an optional rewarder hook |
| `venues/scale-amm` | Scale's AMM: constant-product pools over a fixed shift, on reserves the pool's own account keeps |
| `venues/sendfun-amm` | send.fun AMM: constant-product pools of a send.fun coin against wrapped SOL |
| `venues/sendfun-launchpad` | send.fun Launchpad: one launch curve per coin, paid in wrapped SOL until it moves to send.fun AMM |
| `venues/solayer` | Solayer: vaults that mint a token of their own for the token they hold and give it back for it, one for one |
| `venues/stabble-clmm` | Stabble CLMM: concentrated liquidity on a build of Raydium's program, a fixed fee taken from the input |
| `venues/stabble-stable` | Stabble Stable Swap: stable-swap pools of two to five tokens whose balances the pool keeps, the amplification's ramp, the swap fee on the output, in a vault the pools share |
| `venues/stabble-weighted` | Stabble Weighted Swap: weighted pools of two to four tokens whose balances the pool keeps, the power of their weights in the program's fixed point, the swap fee on the output, in a vault the pools share |
| `venues/stableswap` | Stableswap: pairs of stablecoins that trade one for one, less a fee that is the pair's each way, out of vaults the pairs share |
| `venues/stake-pool` | SPL Stake Pool: SOL for a stake pool's token and back out of the pool's reserve, at what the pool counts its stake to be worth, less its fee each way |
| `venues/stepn` | StepN: constant-product pools on a deploy of SPL Token Swap |
| `venues/token-swap` | Token Swap: SPL Token Swap's own deploy, and the base of the deploys built from its source |
| `venues/trends` | Trends: one launch curve per coin, paid in wrapped SOL until it moves to Raydium CPMM |
| `venues/vault-liquid` | Vault's liquid unstaker: stake pools' tokens for SOL out of one pool at what their stake is worth, and the ones it holds back for SOL |
| `venues/virtuals` | Virtuals: one launch curve per coin, paid in VIRTUAL until it moves to Meteora DAMM v1 |
| `venues/voltr` | Voltr: an asset deposited for shares of a vault and withdrawn at once |
| `venues/xorca` | xORCA: ORCA staked for xORCA at the rate of the vault that backs it, one way: the way back is paid days later |

`venues/_template` is the starting point for a new module; see [adding a
protocol](docs/add-a-protocol.md).

## The crates

Each crate's documentation (`cargo doc --open`) says what it is for, what
it guarantees and its limits.

| Path | What it is |
|---|---|
| `bin/router` | `dad-router`, the router binary: the service with the public modules |
| `crates/api` | `dad-api`: the HTTP interface as data and pure functions; its OpenAPI file generates [the HTTP reference](docs/reference/http.md) |
| `crates/assembler` | `dad-assembler`: a priced route as one unsigned transaction ([building a route](docs/build.md)) |
| `crates/budget` | `dad-budget`: one ledger of the bytes the router holds, under `DAD_ROUTER_MEMORY_MAX_GB` |
| `crates/cells` | `dad-cells`: lock-free reads of state that one writer replaces |
| `crates/cold` | `dad-cold`: pools not held in memory, remembered by address, in memory or on disk |
| `crates/decode` | `dad-decode`: a transaction read into exact trade records ([the trade decoder](docs/decode.md)) |
| `crates/frame` | `dad-frame`: a pool's state as a feed publishes it |
| `crates/index` | `dad-index`: the pools the router follows, as consistent snapshots, and the mint graph |
| `crates/ingest` | `dad-ingest`: the writer's loop, with hole detection and repair |
| `crates/metrics` | `dad-metrics`: counters, gauges, histograms and the Prometheus text |
| `crates/modules` | `dad-modules`: the list of public modules a build starts with |
| `crates/num` | `dad-num`: 256-bit arithmetic rounded the way each program rounds |
| `crates/router` | `dad-router`: the router as a library, with no socket |
| `crates/search` | `dad-search`: route search, splits and the trade guard |
| `crates/selfcheck` | `dad-selfcheck`: what the chain trades against what the router can route and quote |
| `crates/service` | `dad-service`: the router as an HTTP service |
| `crates/source` | `dad-source`: the traits a data provider implements |
| `crates/source-jsonrpc` | `dad-source-jsonrpc`: any JSON-RPC endpoint as a reader |
| `crates/source-replay` | `dad-source-replay`: a provider played back from a recording |
| `crates/source-yellowstone` | `dad-source-yellowstone`: any Yellowstone gRPC endpoint as a feed |
| `crates/store` | `dad-store`: the accounts the router holds, with their slots, under a memory bound |
| `crates/testkit` | `dad-testkit`: made-up venues, pools and feeds for tests |
| `crates/token` | `dad-token`: token-program rules every module shares |
| `crates/tx` | `dad-tx`: the parts of a swap transaction that are the same for every venue |
| `crates/venue` | `dad-venue`: the contract a protocol module implements ([the module contract](docs/module-contract.md)) |
| `crates/verify` | `dad-verify`: whether a program still runs a build its module was proved on |
| `crates/wire` | `dad-wire`: the `swap` program's wire, shared by the program and the router |
| `program/` | The `swap` program, which runs a route's steps on chain ([build and config](program/README.md)) |
| `conformance/` | Each module proved on its venue's real program, in an SVM, on accounts recorded from mainnet ([what is proved](conformance/README.md)); also the `dad` tool ([its page](docs/tools.md)) |
| `perf/` | What one call costs: exact allocation, read and derivation counts, and timings |
| `benchmark/` | The router against other routers and hosted quote APIs, measured from outside: price, coverage, latency, memory ([how to run it](benchmark/README.md)) |
| `replay/` | Recording a live provider and serving it back; the search oracle and a feed census |
| `seam/` | A made-up private build that extends the router without changing it ([a build of your own](docs/private-build.md)) |
| `checks/` | The gate and its lists; `checks/program-watch` reports venue program upgrades |

## Checks

```sh
checks/gate.sh
```

runs everything a change must pass: formatting, lints, every crate's tests
under each of its feature sets, the dependency rules, the module proofs,
and the exact per-call costs. It is long: while you work, run
`cargo test -p <crate>` and `cargo clippy -p <crate>` for the crates you
touch, and the whole gate once on the change as it will be merged.

- Rust is pinned by `rust-toolchain.toml`; the tree has no other toolchain
  file and no cargo config.
- No crate is a procedural macro or has a build script, and every
  dependency is a workspace member or comes from crates.io.
- Every crate of the router, bench and perf workspaces forbids `unsafe`
  code, doctests included, except the counting allocator in `perf/count`.
  The on-chain `swap` program is a workspace of its own, with its own
  lints.
- The `swap` lane needs the platform tools listed in
  [its build instructions](program/README.md#build) and compares the ELF to
  the hash in `program/build.txt`.
- The module proofs need the venues' executables, which are not in the
  repository: `DAD_CONFORMANCE_RPC=<a mainnet node URL> cargo run
  --manifest-path conformance/Cargo.toml --bin fetch` downloads them (see
  [setting up the executables](conformance/README.md#setting-up-the-executables)).

On pull requests, [the Checks workflow](.github/workflows/checks.yml) runs
the same gate on Linux, each of its parts on a machine of its own
(`GATE_PART=<part> checks/gate.sh` runs one alone). It also checks every
workspace against [the licence policy](checks/deny.toml), checks Markdown
links and anchors, fuzzes the wire decoders, and builds the libraries and
modules on macOS and Windows. A fork's pull request runs with no secrets.

Timings are not in the gate, because they depend on the machine. On a quiet
Linux host:

```sh
cargo run --locked --release -j 2 --manifest-path perf/Cargo.toml --bin micro -- --rounds 7 --targets
```

[The targets](perf/budgets.txt) cover quotes on followed pools, route search
on resident pools and unsigned builds for known wallets; request timings
include parsing and serialization but not socket I/O. See
[`perf`](perf/src/lib.rs) for the other measurements.

When a venue upgrades its program, `checks/program-watch` reports the new
build and `conformance`'s `prove` tool checks it against the proved one
(see [when a venue upgrades its program](docs/upgrade.md)).

## Contributing

[CONTRIBUTING](CONTRIBUTING.md) explains how a change is made and reviewed
(a sign-off on each commit, no agreement to sign). [Adding a
protocol](docs/add-a-protocol.md) is the guide for a new module, and
[SECURITY](SECURITY.md) is how to report a vulnerability privately.
Changes between releases are in the [changelog](CHANGELOG.md).

## Licence

Apache-2.0, see [LICENSE](LICENSE).
