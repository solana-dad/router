# The `dad` tool: the DAD methods on your own machine

solana.dad answers `getQuote` and `buildSwap` from its
origins. `dad` works the same answers out on your machine, from the public
modules of this repository and nothing but an RPC endpoint: a quote on one
pool, the unsigned transaction of that quote, a transaction's trades, a
module's row in a deploy's config. It also records the cases the modules
are proved on, runs a module through them, and puts a hosted answer beside
the one it works out.

It is a binary of the proof's workspace, `conformance/`, because it uses
the same modules, cases and bench:

```
cd conformance
cargo build --release --bin dad
alias dad=$PWD/target/release/dad
dad help
```

Accounts are read from `DAD_RPC`. Where it is not set, that is
`https://solana.dad`, solana.dad's keyless endpoint, which answers one
request a second per address; the tool waits 1.1 s between two requests
and asks again, later, where a node says it is asked too often. Any other
endpoint works the same. Accounts are read at `processed`, the newest
state; a case is recorded at `finalized`.

A wallet is a public key, in base58. The tool reads no key file, signs
nothing and sends nothing. Amounts are in atoms of the mint.

Exit status: 0 done (for `compare`, `row` and `prove`: and the same, or
held); 1 a difference, or a trade the program did not run as quoted; 2 a
request that does not read, or an endpoint that does not answer.

## quote

```
dad quote <pool> <input mint> <amount> [--exact-out] [--module <name>]
```

What a swap of `amount` of the input pays on one pool (`ExactIn`), or, with
`--exact-out`, what it takes to receive `amount` of the other mint. The
module is the one whose program owns the pool's account. A pool a module
finds from a mint (a launch curve, which does not name its coin) is asked
by that mint with `--module`: the module's folder name under `venues/`, its
name or its label, in any spelling (`dad row` lists them).

```
$ dad quote Czfq3xZZDmsdGdUyrNLtRhGc47cXcZtLG4crryfu44zE So11111111111111111111111111111111111111112 100000000
orca-whirlpool pool Czfq3xZZDmsdGdUyrNLtRhGc47cXcZtLG4crryfu44zE at slot 476935931
in   100000000 of So11111111111111111111111111111111111111112
out  6541519 of EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v
fee  40000 of So11111111111111111111111111111111111111112
```

The accounts are read again, all in one request so all at one slot, until
the module has every account it reads: a pool that walks ticks or bins
takes a request or two more. The fee is what the venue keeps, in atoms of
the mint it says.

## build

```
dad build <pool> <input mint> <amount> <wallet> [--exact-out] [--module <name>]
          [--slippage <bps>] [--deploy <swap program>] [--v1]
```

The unsigned transaction of that quote for `wallet`, which trades, pays
and signs, as [`dad-assembler`](build.md) writes it: the token accounts the
wallet lacks created, SOL wrapped and unwrapped, the compute budget, the
venue's instruction. Slippage is 50 bps unless said. Without `--deploy` the
swap is the venue's own instruction (`Direct`); with the address of a
`swap` program deploy, a step whose venue has a live row in that deploy's
config goes through the program (`Route`). The message is of version 0,
or of version 1 with `--v1`. It prints the instructions, then the
transaction's bytes in base64, with the newest blockhash, for a wallet to
sign.

## decode

```
dad decode <signature | getTransaction answer (.json) | transaction file (.dadtx)>
```

A transaction's swaps and trades, as [the trade decoder](decode.md) reads
them with every module's decoder: each swap (module, pool, trader, what
went in and out), each wallet's trade (bought or sold, base and quote, on
which pool), launches, liquidity and agents, and every call a decoder did
not read. By signature the transaction is asked of the endpoint
(`getTransaction`, version 0 and 1): an endpoint that keeps history is
needed, which the keyless one does not sell. A `getTransaction` answer
saved as JSON, or a transaction in the decoder's own file, is read with no
endpoint.

```
$ dad decode conformance/tests/data/getTransaction/2R3ugRtaHxpZw31htDVDmGx5dKSXrYDn9rarBzZA7SV7fgnJ3Gp4prk3iFSnN2GGoZeqRKzKpTppNac3AKUG4GHA.json
slot 451392014 ok fee 15000
swap   pumpfun pool CVx7HygKEGsUMhghLEXh4zGgjYQv9MAfiKCcM1DvT4BJ by CCTocAhb3UihpHULeWjKSVMYotC6ebh5hBTJun2VBEE: 83000 of So11111111111111111111111111111111111111112 for 2152628930 of CPPUjf3rkYesTTjELvWveEmtFC8yn4xgPQUUj8xEpump
trade  CCTocAhb3UihpHULeWjKSVMYotC6ebh5hBTJun2VBEE Buy 2152628930 of CPPUjf3rkYesTTjELvWveEmtFC8yn4xgPQUUj8xEpump for 83000 of So11111111111111111111111111111111111111112 on pumpfun pool CVx7HygKEGsUMhghLEXh4zGgjYQv9MAfiKCcM1DvT4BJ
launch Trade(CurveTrade { ... })
```

## record

```
dad record <module> <pool or mint> <case name> [<address>...]
```

Records a case for a module's proof into `conformance/cases/<case name>`
(`DAD_CONFORMANCE_CASES`): every account the module reads or names for the
pool's swaps, both ways over a ladder of amounts and for each of the
bench's wallets, read again until one request, one slot, answers for all;
what the chain does not have at that slot written down as absent; each
program by the hash of its executable, kept in `conformance/programs/`
(`DAD_CONFORMANCE_PROGRAMS`). The addresses after the case's name are read
at the same slot and kept with it. The module is named by its folder in
`venues/`, its venue's name or its label, as in `prove`. It is what
`cargo run --bin record` does, and [the proof's page](../conformance/README.md)
says what a case holds.

## prove

```
dad prove <module> [<case>...]
```

Runs a module through its recorded cases (every case whose name starts
with the module's folder name, or the cases named): on every pool of each
case, each way and in each mode the module quotes, over a ladder of
amounts, the quote is built, run by the venue's own executable in the SVM
of the bench, and held to the quote to the atom and to what every swap is
held to (the trader's accounts, the lamports, the compute declared). It
prints the counts, and the first trades not held. The executables must
have been fetched (`cargo run --bin fetch`). The full proofs of a module,
its refusals and limits among them, are its file under
`conformance/tests/`; the proof of a new build of a venue's program is
`cargo run --bin prove` ([when a venue upgrades](upgrade.md)).

## row

```
dad row [<module>...] [--deploy <swap program>]
```

The 96-byte row each module (every module, where none is named) declares
for the `swap` program's config, in hex: what a deploy's admin writes with
`SET_VENUE` ([`dad-swap-admin`](../program/README.md)). With `--deploy`,
the deploy's config is read from the endpoint and each module's row is
compared with the live row of its program there: `the same`, every byte
that differs with the field it is in, or no live row. Status 1 where any
differs or is missing.

## compare

```
dad compare <input mint> <output mint> <amount> [--exact-out] [--slippage <bps>]
            [--direct] [--wallet <wallet>] [--record <folder>]
```

Asks `getQuote` of the hosted endpoint, `DAD_HOSTED` (`https://solana.dad`
where it is not set), and prices each step of the route it answers again
here, on the same pool and the same amount, side by side: the hosted
step's amounts and the slot of the state it was priced on, and the local
amounts and the slot read. `--direct` asks for one step.

```
$ dad compare So11111111111111111111111111111111111111112 JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN 100000000 --direct
getQuote, hosted at slot 476936584
step RaydiumV4 pool EYErUp5muPYEEkeaUCY22JibeZX7E9UuMcJFZkmNAN7c (ExactIn) So111... -> JUPyi...
  hosted in 100000000 out 30281025 (state at slot 476934251)
  local  in 100000000 out 30281025 (read at slot 476936592): the same
```

The two are read at two moments: a pool written between them (a busy
pair) differs by that write, and the slots say so. Ask again, or a quieter
pair.

With `--wallet`, a route of one step is also built by `buildSwap` there
and by the same build here, through the hosted deploy of the `swap`
program, and the two are put line by line: the form, the amounts, the
threshold, and every instruction but the compute budget's (program,
accounts with the message's flags, data).

With `--record <folder>`, the hosted answer is kept as
`<folder>/getQuote.json` and what each step was priced on here as the case
`<folder>/step-<n>`: the tool's tests price the cases kept in
`conformance/tests/data/compare` again with no endpoint, and each step is
the hosted one to the atom.

## Its tests

`conformance/tests/dad_tool.rs`, on recorded cases and with no endpoint:
a quote is the number the module prices on the bench; a build, run by the
venue's own program, pays its quote; a node's `getTransaction` answer
reads as the transaction the decoder's file holds, and its swap is read;
a case recorded from a case is that case, and every module is recorded
by its folder's name; a module is held on its case; a
row is found in a config and a byte written otherwise is named; the hosted
quotes kept are worked out again to the atom.
