# How it works

The router answers two questions for a swap on Solana: what it pays,
and the transaction that makes it. It answers both from its own memory
of the chain, which it keeps up to date from a provider's feed. It
never holds a key and never sends anything: the person who trades signs
and sends.

## The pieces

```text
            provider                          router                          you
  ┌──────────────────────────┐   ┌─────────────────────────────────────┐
  │ feed (Yellowstone gRPC)  │──▶│ writer ─▶ store ─▶ index (markets)  │
  │ reader (JSON-RPC)        │◀─▶│ repairs, cold pools, blockhash      │
  └──────────────────────────┘   │            search ─▶ assembler      │◀──▶ HTTP
                                 └─────────────────────────────────────┘
```

- **The feed and the reader** (`dad-source`, `dad-source-yellowstone`,
  `dad-source-jsonrpc`). One subscription, worked out from what the
  modules declare, streams the venues' accounts and transactions at
  `processed`; the reader answers what the feed did not bring. The
  router asks a provider what it can do and takes the safe baseline for
  anything it does not say ([what a provider says](providers.md)).
- **The writer and the store** (`dad-ingest`, `dad-store`). One thread
  puts every write into the store in the chain's order, each account with
  the slot it was written at, and notes every hole the feed left; a
  repair reads what a hole may have changed from the node. Nothing a read
  returns replaces a newer write. Until the repair is done a request reads
  itself the pools it meets that the hole may have changed. One that finds
  no route also reads those the hole may have made at an address its coins
  derive, and is refused `stale`, not `no_route`, where it cannot. One that
  has a route is answered on it, whatever a pool not known yet would pay.
- **The index** (`dad-index`). Each pool the router follows is
  republished, between two transactions, as one state of one moment that
  readers load without a lock, and the pools are joined into a graph of
  mints. A balance a transaction names and did not move republishes
  nothing. While the feed gives more than the writer takes, a pool is
  republished once for several transactions of a slot. A pool the router
  does not hold is noted in the directory of pools (`dad-cold`), on disk
  under `state.dir`, and read when a request needs it.
- **The search** (`dad-search`). Routes of up to four steps, exact in and
  exact out, splits and cycles, every pool priced by its own module on
  the state held. A route is held to limits before it is served: what
  its venues keep in fees, what it pays against the pair's price outside
  it, and, by default, a route whose impact nothing measures is
  declined; each decline says why ([the settings](settings.md),
  `guard.*`).
- **The assembler** (`dad-assembler`). A served route as the instructions
  of one unsigned transaction: the token accounts it needs, the wrap and
  unwrap of SOL, the `swap` program's instruction, the compute and
  loaded-bytes budgets, the rent. It reads no chain and signs nothing.
- **The service** (`dad-service`, `dad-api`). The HTTP interface on
  `127.0.0.1:4700` and the metrics on `127.0.0.1:9104`
  ([the HTTP reference](reference/http.md), [the metrics](metrics.md)),
  readiness with a code for every reason it does not answer
  ([readiness](readiness.md)), and one file of settings
  ([the settings](settings.md)).
- **Memory** (`dad-budget`). One ledger of every byte the router holds,
  under the limit its operator sets: the least fresh pool goes first,
  and a new one is never refused for want of room.
- **Its own checks.** The self-check (`dad-selfcheck`) compares what the
  router would have quoted with the trades the chain makes, venue by
  venue, and holds out of routes a venue whose quotes stop matching. The
  verifier (`dad-verify`) reads the build every venue's program runs, and
  stops routing through a program that upgraded to a build its module was
  not proved on ([when a program upgrades](upgrade.md)).

The same router runs two ways: the full profile follows every pool of
every venue, the light one a few coins by address
([the profiles](profiles.md)). A build of your own adds modules and
extras with no patch to the public crates
([a build of your own](private-build.md)).

## The modules

One protocol is one module: a folder under `venues/` and the only place
the protocol is named. A module opens a pool from its accounts, says what
a swap pays to the atom, Token-2022 fees included, and builds the venue's
own swap instruction; where it has one, its decoder reads the venue's
trades out of a transaction. It is pure: no
network, no files, no clock, no panic on any input, and an account it
does not hold is answered with its address, never with a default
([the module contract](module-contract.md), [the trade
decoder](decode.md)).

Every module is proved on the venue's own program: its executable,
recorded from mainnet, runs in an SVM in the process the swaps the
module quoted and built, with no slippage allowed, and the module is
held to the atom ([the proofs](../conformance/README.md)). The public
modules are Byreal, FluxBeam, Heaven, JupLend, Meteora DAMM V1, Meteora DAMM V2, Meteora
DBC, Meteora DLMM, Meteora DLMM Pro, Moonit, Orca Whirlpool, PancakeSwap,
Pump.fun, PumpSwap, Raydium CLMM, Raydium CPMM, Raydium LaunchLab and Raydium
AMM V4. Adding one is
[a folder and a proof](add-a-protocol.md). A module merged starts
experimental: off unless the operator names it in `profile.experimental`
([the settings](settings.md)), until its quotes have been checked
against the program's swaps on mainnet and it is made stable, on by
default ([from merged to live](add-a-protocol.md#9-from-merged-to-live)).

## The `swap` program

Every route of two steps or more, and a single step whose venue has a
row in the deploy's config, is one instruction of the `swap` program,
built from [`program/`](../program/README.md). It knows no venue: it
calls a venue's program only through the row the deploy's config has for
it ([the specification](../program/SPEC.md)).

What it guarantees to the person who signs:

- **The amounts signed are the amounts.** The instruction carries the
  most the wallet gives and the least it receives. The program measures
  the wallet's accounts before and after, and fails the whole transaction
  where a balance ends outside what was signed. Each step also has a
  rate it must meet, with one shared allowance of slack for the route.
- **The wallet's accounts stay the wallet's.** Every writable account the
  payer controls is classified and checked at the end: the same program,
  mint, owner, authorities and state, its lamports as well as its tokens.
  Nothing the instruction did not claim may change.
- **No custody.** The program holds nothing between two calls; the tokens
  move from the wallet's accounts, through the venues, to the wallet's
  accounts, in one transaction.
- **No fee of its own.** There is no automatic fee. A fee is taken only
  where the instruction asks for one, an integrator's, at most the
  ceiling the deploy's config sets.
- **Nothing after it.** The instruction guard, on unless the deploy's
  config turns it off, refuses the transaction where a later instruction
  writes an account the swap protected.
- **The mints it trades are checked.** The Token-2022 extensions the
  deploy refuses are refused before any venue is called.

What it does not guard: a token account of another wallet that names the
payer its delegate or close authority is not the payer's, and is not
checked ([§6](../program/SPEC.md#6-account-classification)).

Who holds what: each deploy has an upgrade authority, which can change
the executable, and a config admin, which can change the rows and the
ceilings. They are separate roles, each a single key, held outside the
repository. Anyone who prefers not to rely on them deploys the same
executable at an address of their own, with their own keys and config,
and points their routers at it (`swap.program`). A router routes only
through a deploy that runs a build it accepts, by the executable's hash,
and by default turns red otherwise ([the deploy](deploy.md)).

## What the router never does

- **Sign.** No setting, file or request takes a private key. A build
  answers instructions, or the bytes of an unsigned transaction.
- **Send.** It sends no transaction, bundle or tip. A client sends what it
  signed through a provider of its choosing.
- **Report.** It talks to the feeds and the reader its settings name and
  to nobody else. Nothing is reported to anyone: no telemetry, no usage,
  no crash report. Its logs name no host, and print a token as `***`.
- **Guess.** An account it does not hold is read, or the answer says what
  is missing; a price is what the venue's program pays on the state held,
  or there is no price.

## Numbers

What a call costs and what is exact are read with the repository's own
commands, on your machine:

| What | Command |
|---|---|
| Every module's swaps against its program, to the atom | `cargo test --manifest-path conformance/Cargo.toml` (after the [fetch](quick-start.md#1-prove-the-modules)) |
| What one call costs: a pool opened, a quote, a route searched, shaped and built | `cargo run --release --manifest-path perf/Cargo.toml --bin micro` |
| What readers take while the writer publishes at ten times the feed's rate | `cargo test --release --manifest-path perf/Cargo.toml --test router_burst -- --ignored --nocapture` |
| What a request spends on a market of real size, in pool quotes | `cargo test --release --manifest-path perf/Cargo.toml --test router_market` |
| What the search serves against every route a market holds, on made-up markets | `cargo run --release --manifest-path replay/Cargo.toml --bin dad-router-oracle -- sample` |
| A save and a load of the snapshot | `cargo test --release -p dad-store snapshot::tests::measure -- --ignored --nocapture` |

Times depend on the machine: read them on a quiet one.
