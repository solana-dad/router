# Adding a protocol

A protocol is one module: one crate in one folder of `venues/`, and the
only place the protocol is named. This page is the way from an empty
folder to a module merged: what to write, what to record, what to run,
and what the review reads. What a module is and what it promises is
[the module contract](module-contract.md); this page does not repeat it,
and where the two differ, the contract is right.

The test of this page: someone given only the repository and this page
adds a protocol from the template and passes the first review. If a step
here was not enough, say which in the pull request. [FluxBeam](../venues/fluxbeam)
is a worked example: a module derived from the template with
[recorded cases and conformance proofs](../conformance/README.md#fluxbeam).

## Before you start

- **The program is public and on mainnet.** The module is proved against
  the venue's real executable, read from the chain. A program that is
  not deployed, or whose build cannot be read, cannot be proved.
- **A program built from another's source** is a module over the
  module of that program, not a copy of it: its folder holds its own
  `Info`, its address and what its build reads differently, and its
  crate depends on the other's, which says what may differ (a fork of
  the concentrated pools is a `Concentrated` of
  [`venues/raydium-clmm`](../venues/raydium-clmm), as
  [`venues/byreal`](../venues/byreal) is). The dependency is a line of
  its own in `checks/arrows.txt`.
- **Open an issue first** ("A new protocol" in the issue templates): the
  program's address, what kind of pool it is, and whether someone is
  already on it. One protocol is one pull request.
- **The toolchain** is the one `rust-toolchain.toml` pins; `rustup`
  installs it at the first `cargo` command. The conformance bench reads
  the chain through `curl` and needs the URL of a mainnet node to record
  cases and fetch programs (any public RPC serves; nothing is sent).
- Every commit carries a sign-off (`git commit -s`): see
  [CONTRIBUTING](../CONTRIBUTING.md#sign-off).

## 1. Copy the template

```
cp -r venues/_template venues/<protocol>
```

`<protocol>` is the folder's name: lower case, words joined by `-`
(`venues/meteora-dlmm`). It is also the prefix of the module's cases and
proofs, and the first word of its rows in the perf counts.

The template is a made-up venue: a constant-product pool of two vaults
that takes an exact input only. It builds with the workspace and passes
the contract's checks, so what it shows is what the contract asks today.
Every place to rewrite says `Template:`. In the copy:

- `Cargo.toml`: the package is `dad-venue-<protocol>`, and its
  description says what the venue is;
- `src/lib.rs`: the crate's page, the `Info`, the `Venue`. Rename the
  types (`Template`, `TemplatePool`) after the venue;
- add the folder to `members` in the top `Cargo.toml`, and the crate to
  the table at the top of `checks/gate.sh` (`"dad-venue-<protocol>|-"`).

Three workspaces build the module, each with its own lock file: the top
one, `conformance/` and `perf/`. The checks build with `--locked`, so each
lock file takes the new crate in your change: run
`cargo metadata --format-version 1 > /dev/null` in each folder once its
`Cargo.toml` names the crate (step 1 here, steps 5 and 6 for the other
two), and commit the three `Cargo.lock`.

`cargo test -p dad-venue-<protocol>` runs the template's tests on the
copy: they stay green until you change the layout, and then tell you
what to change in them.

## 2. Write the module

One file a concern, as in the template and in every module:

| File | What it holds | Read it against |
|---|---|---|
| `src/program.rs` | The program's address, the seeds of its addresses, the discriminators of its swaps; a test for each saying where it comes from | the venue's IDL or source |
| `src/accounts.rs` | The pool account and every other account a quote reads, decoded with `get` at constant offsets: no panic on any bytes, a length or a discriminator that is not the venue's refused | the program's state structs |
| `src/price.rs` | What a swap pays, on numbers: integer arithmetic rounded where and as the program rounds, exact-in, and exact-out where the program pins an output; the spot rate | the program's swap handler |
| `src/trade.rs` | The instruction: its accounts in the program's order with the flags the program checks, its data, where the amount and the minimum sit | the program's instruction |
| `src/pool.rs` | The `Pool`: open, quote, spot answer, reads, work out, reopen, leg | the contract |
| `src/lib.rs` | The page, `Info`, the `Venue`: names, trading, scan or derive, open, the row | the contract |
| `src/decode.rs` | Optional: the trade decoder, what the self-check reads the venue's fills with | [the trade decoder](decode.md) |

The rules of the contract a review reads first:

- **Pure.** No network, file, clock, thread, async or global state. The
  chain comes in through `Accounts`, the time through `Clock`.
- **Never a guess.** An account not held is `Refusal::NotHeld` with its
  address; a number is what the program pays on the state held, or there
  is none.
- **No panic, no `unsafe`.** Checked arithmetic; `#![forbid(unsafe_code)]`
  at the crate's root, as the template has it.
- **Check the owner.** A pool opens only from an account its program owns
  (`Accounts::owned`); a vault is the venue's token account of the right
  mint and authority.
- **What the program cannot do is said in the descriptor**
  (`pins_output`, `signer_bound_output`, `inverse`) and answered from it
  before anything is read.
- **Derive once.** Every address a pool needs beyond the wallet's token
  accounts is derived when it is opened and kept across `reopen`.
- **No new dependency.** A module uses `dad-venue`, `dad-token` and
  `dad-num` (and `dad-frame`, `dad-decode` where it has a frame or a
  decoder). A dependency of crates.io is a maintainer's decision: the
  gate fails on one that `checks/dependencies.txt` does not list.

`Info::id` is the venue's number, for ever: the next free one from 128
up. Add the line `<protocol> <number>` to
`crates/modules/tests/venue-ids.txt`; a number on the base branch is
never changed or reused, and the checks refuse a pull request that does.

`Info::proved` lists the builds of the program the module was proved on
(the SHA-256 of the executable and its deploy slot). The cases of step 4
record them; a build that is not listed makes the module unverified. The
slot counts as much as the hash: a program whose header says it was
deployed there is taken for that build, its code not read.

The module's own tests (`tests/module.rs`) keep the template's four
checks (`check::descriptor`, `check::bytes`, `check::spot`,
`check::worked_out`) on recorded pools in place of the made-up one. If
one of the mints charges a transfer fee, use `check::spot_net` with what
each mint leaves of a transfer at the recorded epoch: the spot rate is
linear between the amounts the pool moves, not the trader's. Hold every
quote to what the program paid on the same accounts in the bench
(`tests/data/swaps.in`). Accounts recorded from mainnet go in
`tests/data/`, each listed in its `README.md` with its address, slot and
the shape it brings: copy them from the cases of step 4
(`conformance/cases/<case>/accounts/`), the bytes as they are. No tool
writes `swaps.in`: its rows are what the proof of step 5 ran, which the
proof prints (`venues/raydium-v4/tests/data/swaps.in` is the shape), so
this file is the last one written.

## 3. Register it

The module is in the build once it is in the one list of public modules,
and in each list that holds every module:

| File | The line |
|---|---|
| `crates/modules/Cargo.toml` | the dependency |
| `crates/modules/src/lib.rs` | `Module::new(&dad_venue_<protocol>::MODULE).experimental()` in `public()`, in the order of the folders, with its decoder and its `SwapCalls` where it has them ([from merged to live](#9-from-merged-to-live)) |
| `crates/modules/tests/labels.rs` | its folder, identifier and label in `MODULES`, and its label with every spelling it answers to in `SPELLINGS` |
| `crates/modules/tests/venue-ids.txt` | its number |
| `crates/modules/tests/venues.rs` | its row of `/venues` in `ROWS`, as clients will read it, and its label at the end of `BEFORE_READY` (the rows are in the order of the numbers) |
| `README.md` | its row in the table of modules |

`cargo test -p dad-modules` fails, saying where, if a registry or label
entry is missing. The separate `seam/` workspace depends on `dad-modules`, so refresh
and commit its lock file as well:

```
cargo metadata --manifest-path seam/Cargo.toml --format-version 1 > /dev/null
cargo test --locked --manifest-path seam/Cargo.toml --test with_public
```

## 4. Record the cases

A case is the chain at one slot, as far as one pool's swaps read it: the
accounts, the clock, the rent and the builds of the programs. The bench
records it with the module itself:

```
cd conformance
DAD_CONFORMANCE_RPC=<a mainnet node> cargo run --bin record -- <protocol> <pool, or the mint of a curve> <protocol>-<shape>
```

`<protocol>` is any spelling the module answers to (its folder's name
does). First add the module to `conformance/Cargo.toml`, its line to
`checks/conformance-dependencies.txt` and it to the registry of
`src/record.rs`: the tool is built with them. A pool the module opens
and does not price is recorded too,
with no leg: the accounts its legs would name are not in it. Record the
shapes that tell a right module from a wrong one, and say in the case's
row of `conformance/README.md` what each is:

- a deep pool and a thin one; both directions are quoted and built on
  every case;
- each fee schedule and each kind of pool the program has;
- the edges: a pool that does not trade (paused, not open yet, complete),
  a pool of one atom a side or nearly empty, a curve about to complete,
  a vault frozen;
- a mint under Token-2022 where the venue trades them, a pool priced in
  another token than SOL, a one-sided pool.

Executables are not in the repository: `cargo run --bin fetch` reads
them from the chain into `conformance/programs/`, and the cases name
them by their hash. `record` writes the builds your cases ran there; the
tests that read every module's cases (step 5) need the others' too, so
see [setting up the conformance executables](../conformance/README.md#setting-up-the-executables)
for the fetch and the build of the `swap` executable.
`DAD_CONFORMANCE_PROGRAMS` names another folder of the same executables,
where you keep them.

## 5. Prove it

The proof runs the venue's real program on the cases in LiteSVM, with no
slippage allowed, and holds the module to the seven points of
[what a module is proved on](module-contract.md#what-a-module-is-proved-on):
what the quote said is what the recipient gets, to the atom; the signers,
the accounts and the lamports that move; a refusal the program refuses
too; another wallet paid where the module says it can be; exact-out legs
exactly where `pins_output` says; the builds in `proved`; the spot
answer.

Start from the proof of the module nearest yours (a pool of two vaults
is `conformance/tests/raydium_v4.rs`, a launch curve
`conformance/tests/moonit.rs`, a pool that walks ticks
`conformance/tests/orca_whirlpool.rs`): `conformance/tests/<protocol>.rs`.
Then add the module where the bench lists every module:

| File | The line |
|---|---|
| `conformance/Cargo.toml` | the dependency; `checks/conformance-dependencies.txt` its line |
| `conformance/src/prove.rs` | `modules()` |
| `conformance/src/record.rs` | the registry of `record` |
| `conformance/src/route.rs` | `public()`, the rows a bench config is written with |
| `conformance/tests/bytes.rs` | a test of what each case's pool account says before it is opened |
| `conformance/tests/compute.rs` | the module in `modules()`; then the counts the test prints for it, pasted into each table it holds them to (the cases, the ways with no swap, the least a leg declared, what ran) |
| `conformance/tests/spot.rs` | a `mod` of its own (the ladder of every pool, and a small swap on the program held to the rate), and the module in `guard::modules()` |
| `conformance/tests/upgrade.rs` | the module in `modules()`, for the proof of a new build |
| `conformance/README.md` | its section: the cases, the builds, what is proved and what is not |

`cargo test --manifest-path conformance/Cargo.toml` fails, naming the
module, until each is there (`every_module_of_the_repository_is_held`).
Tests that count every case of every module, and the sentences of
`conformance/README.md` that state those counts, move with your cases:
`tests/upgrade.rs` (the cases that run the token programs, and the pools
each holds out), `tests/bytes.rs`, and the counts across modules or mints
in `tests/spot.rs`, `tests/compute.rs` and `tests/token.rs`. Each prints what it found next to
what it holds; the new numbers are part of your change.

## 6. Measure it

What a quote, a spot answer and a leg cost is counted, not timed: the
allocations, the accounts read and the addresses derived. Add the module
to `modules()` in `perf/src/ops.rs` (its folder, its `MODULE`, one of its
cases), to the dependencies of `perf/Cargo.toml`, and its line to
`checks/perf-dependencies.txt`. A module whose pool declares a
small-trade bound (`Pool::small_trade_bound`) is also named in
`DECLARES_A_BOUND` there, and is measured on it. `cargo test --manifest-path
perf/Cargo.toml` then prints the rows `HELD` lacks in
`perf/tests/counts.rs`, to paste. A quote allocates nothing and derives
nothing; [the contract](module-contract.md#what-a-module-is-held-to-in-cost)
says the rest.

## 7. Run the checks

```
checks/gate.sh
```

runs every lane and names each that failed: formatting, lints with
warnings denied, the tests of every crate, the conformance proofs, the
counts, the dependency lists, `unsafe`, the names of each module kept in
its folder. It is what the pull request's checks run. It is long; while
you work, the lanes of your module are enough:

```
cargo test -p dad-venue-<protocol>
cargo clippy -p dad-venue-<protocol> --all-targets -- -D warnings
cargo test -p dad-modules
cargo test --manifest-path conformance/Cargo.toml --test <protocol>
cargo test --manifest-path perf/Cargo.toml --test counts
```

## 8. What the review reads

The pull request template carries this list; the review starts from it.

- [ ] Conformance green on every case, the module's own proof file
      holding all seven points; nothing in it skipped.
- [ ] The cases cover both directions and the edge shapes of step 4, and
      `conformance/README.md` says what each is.
- [ ] The account bounds of the contract: a pool opened from its
      program's account alone, every account a quote reads listed by
      `reads`, nothing guessed.
- [ ] No new dependency, no `unsafe`, no panic on any bytes.
- [ ] The registry number is new, and no other line of
      `venue-ids.txt` changed.
- [ ] The descriptor is measured, not assumed: `pins_output` and
      `signer_bound_output` are what the program did in the bench.
- [ ] The crate's page says what the module refuses where the program
      would trade, and every exception with its bound.
- [ ] Every commit signed off.

## 9. From merged to live

Merging a pull request does not put a protocol in front of users by
itself:

1. **Experimental**: merged, off by default. Its line in
   `dad_modules::public()` says `.experimental()`, and a router runs it
   only where its operator names it in `profile.experimental`
   ([the settings](settings.md)).
2. **Stable**: on by default, once the maintainers' own shadow check has
   compared its quotes with the program's swaps on mainnet and found
   them within the accuracy bar: they take `.experimental()` off its
   line, in a change of its own.
3. **Its row on chain**: until a deploy of the `swap` program has the
   venue's row ([`Venue::row`](module-contract.md#the-row)), the venue is
   served on direct single-pool swaps only, never as a step of a route.
   The maintainers write it ([deploying the program](deploy.md)).

After that the venue's program is watched: when it upgrades, the router
stops building through it until the new build is proved
([when a program upgrades](upgrade.md)), and an issue is opened here.
