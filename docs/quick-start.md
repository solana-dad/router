# Quick start

Four ways in, from the one that needs least to the one that needs most:

| | What it needs |
|---|---|
| [Ask the DAD methods on your machine](tools.md) (`dad quote`, `dad build`, `dad decode`) | Rust, and nothing but solana.dad's free keyless RPC |
| [Prove the modules on your machine](#1-prove-the-modules) | Rust, `curl`, and once a JSON-RPC endpoint to read the venues' programs from: solana.dad's public one answers with no key |
| [Run the router for a few coins](#2-run-the-router-for-a-few-coins) (the light profile) | a Yellowstone gRPC endpoint and its token, and any JSON-RPC endpoint (the public one will do); 1 GiB of memory |
| [Run the router for every pool](#3-run-the-router-for-every-pool) (the full profile) | a Yellowstone gRPC endpoint that streams transactions, the memory you give it, a few GiB of disk |

The service is built and tested on Linux x86-64. The libraries and the
protocol modules also build on macOS and Windows.

## Before anything

Install Rust with [rustup](https://rustup.rs). The toolchain the
repository builds with is pinned in `rust-toolchain.toml`, and cargo
installs it on first use. Then:

```sh
git clone https://github.com/solana-dad/router
cd router
```

Nothing in the repository reads a private key, and no command on this
page signs or sends a transaction.

## 1. Prove the modules

Every module is held to the venue's own program: the program's
executable, the build mainnet runs, is loaded into an SVM in the
process with a pool's accounts recorded from the chain at one slot, and
the swaps the module quotes and builds are run through it with no
slippage allowed ([what is proved](../conformance/README.md)).

```sh
cd conformance
DAD_CONFORMANCE_RPC=https://solana.dad cargo run --bin fetch
cargo test
```

The first command reads, once, the executables the recorded cases name
into `conformance/programs/`, each checked against the hash its cases
recorded. The public endpoint answers one call a second with no key, and
the tool waits when it is asked to; any other mainnet node works the
same. The second command reads no network. It leaves out nine proofs of
the `swap` program and says so (`ignored`): they call a test-only venue
that is not on chain, which `program/build.sh` builds with Solana's
toolchain ([how](../program/README.md#offline-proofs)). One proof,
`hostile_bytes`, hands every module its accounts broken in many ways and
takes far longer than the others: eleven minutes on GitHub's runner.

The rest of the repository's tests read no network either:
`cargo test -p <crate>` for one crate, and `checks/gate.sh` for
everything a change must pass ([contributing](../CONTRIBUTING.md)).

## 2. Run the router for a few coins

The light profile follows 1 to 64 coins, by address, and nothing else:
their pools, the accounts those pools read, and the routes they make
with each other and with the hubs `route.hubs` names (SOL first). It is for a small machine
and a small subscription ([the profiles](profiles.md)).

**What it needs.**

- **A feed**: a [Yellowstone gRPC](https://github.com/rpcpool/yellowstone-grpc)
  endpoint, and the token its provider gives. The light profile asks it
  for accounts by address alone, a few hundred for a few coins. This is
  the one part with no keyless option: the router has no WebSocket feed
  ([why](profiles.md#no-websocket-feed)).
- **A reader**: any JSON-RPC endpoint, for what the feed did not bring,
  the blockhash and the pools of a coin. `https://solana.dad` answers one
  call a second with no key, which is the default.
- **Memory**: the process holds what it is told; 1 GiB is the least
  `memory.max_gb` takes.

Build it:

```sh
cargo build --release --locked -p dad-router-bin
```

Write its settings to a file, `light.conf`:

```text
[feed]
url = https://grpc.solana.dad

[rpc]
url = https://solana.dad
calls_per_second = 1
# solana.dad answers getMarket, the pools of a coin, with no key:
market_lookup = true

[profile]
kind = light
mints = <a coin's mint>

[memory]
max_gb = 1
```

Any other provider is two lines: `feed.url` and `rpc.url`, with
`rpc.token` and a higher `rpc.calls_per_second` where its plan allows
([the settings](settings.md)). Start it, with the feed's token in the
environment rather than in the file:

```sh
DAD_ROUTER_SETTINGS=light.conf DAD_ROUTER_FEED_TOKEN=<your token> \
    target/release/dad-router
```

It prints every setting it runs with (a token as `***`), finds the
coins' pools, and answers on `127.0.0.1:4700`. Stop it with Ctrl-C or
`SIGTERM`.

The first minute is its reader's: before it answers it checks the venues'
programs and reads the coins' pools, and until then `/ready` and `/quote`
say `503` with the reasons. At one call a second with no key, for one coin,
that took from 53 to 70 seconds over eleven starts on 16 December 2026;
with a key, at five calls a second, seven.

Ask it:

```sh
# Ready? 200, or 503 with every reason it is not
curl -s 127.0.0.1:4700/ready
# The venues it runs, and what it knows of each (an experimental one
# only where profile.experimental names it)
curl -s 127.0.0.1:4700/venues
# 0.1 SOL into the coin: amounts are atoms
curl -s '127.0.0.1:4700/quote?inputMint=So11111111111111111111111111111111111111112&outputMint=<the coin>&amount=100000000&slippageBps=50'
```

To trade, ask the same quote with the wallet that will sign,
`&userPublicKey=<your wallet>`: the answer carries the build of the
quote in `build`, the instructions of one unsigned transaction. Or send
the quote back to `POST /swap-instructions`, with `"serialize": true`
for the transaction's bytes. Sign it with your own wallet and send it
through any provider ([the HTTP reference](reference/http.md)).

**What readiness may warn of here**, none of which stops an answer:
`memory_unlimited` without `memory.max_gb`; `directory_in_memory`
without `state.dir`, where nothing is kept across a restart;
`feed_without_transactions` where the feed did not say it streams
transactions. solana.dad's feed says so in its version answer. Where a
feed streams them and does not say so, state it with
`feed.transactions = on`: the light profile then reads the vaults'
balances from the coins' transactions and checks its own quotes against
the trades ([readiness](readiness.md)).

## 3. Run the router for every pool

The full profile, the default, follows every pool of every venue of the
build: what a service that answers for any coin runs.

**What it needs.**

- **A feed that streams transactions.** Vaults are token accounts, which
  no venue owns, and their balances reach the router through the venues'
  transactions alone. On a feed that did not say it streams them the
  router refuses to start, and names `profile.kind`; state it with
  `feed.transactions = on` where the endpoint does stream them
  ([what a provider says](providers.md)). The feed carries every write
  of every venue's accounts: size the link for it.
- **Memory**: `memory.max_gb`, the most the process holds. Under it the
  router forgets the least fresh pools to admit new ones, and never
  refuses a new one for want of room; readiness turns red,
  `memory_cap_too_small`, only where the limit cannot hold what the
  chain wrote in the last 150 slots. Set no cgroup soft limit
  (`MemoryHigh`) on its service ([the settings](settings.md#memory)).
- **Disk**: `state.dir`, a folder of its own, for the snapshot of the
  store (`snapshot.max_gb` bounds it), written every 300 s and at a stop
  and read at the start ([the snapshot](snapshot.md)), and for the
  directory of pools the router does not hold, 2 GiB by default
  (`directory.max_gb`) beside its logs.
- **A reader** with a budget of calls to match: set
  `rpc.calls_per_second` to what the provider allows.

[`router.example.conf`](router.example.conf) is a file to start from:

```sh
cp docs/router.example.conf router.conf   # then fill in the feed and the reader
DAD_ROUTER_SETTINGS=router.conf DAD_ROUTER_FEED_TOKEN=<your token> \
    DAD_ROUTER_RPC_TOKEN=<your token> target/release/dad-router
```

Its metrics are on `127.0.0.1:9104/metrics` ([the metrics](metrics.md)),
and `/ready` says on both ports why it does not answer, a code beside
each reason ([readiness](readiness.md)).

## Next

- [How it works](how-it-works.md): the pieces, the modules, the `swap`
  program and what it guarantees to the person who signs.
- [Works everywhere, more on solana.dad](solana-dad.md).
- [The HTTP reference](reference/http.md) and [the settings](settings.md).
