# Conformance: proving the protocol modules

A module says what a swap pays and builds the instruction that makes it.
This workspace checks that claim against the venue's real program: it loads
the executable mainnet runs into an in-process SVM (LiteSVM), together with
a pool's accounts recorded from the chain at one slot. The module opens the
pool, quotes and builds; the program runs what was built with no slippage
allowed; and the module is held to what the program did.

It is a separate workspace because it links a validator runtime, which
nothing that ships should.

## Setting up the executables

Program executables are not in the repository. From the repository root,
fetch the builds the cases name from mainnet:

```sh
DAD_CONFORMANCE_RPC=<the URL of a mainnet node> cargo run --locked \
    --manifest-path conformance/Cargo.toml --bin fetch
```

This puts them in `conformance/programs/` and fails if a deploy no longer
matches its case. Then install the [pinned SBF tools](../program/README.md#build)
and run `checks/gate.sh` with `DAD_CONFORMANCE_RPC` unset: the gate builds
the current `swap` executable and the test-only venue, then runs the proofs
offline. To run only the route proofs, see
[the swap program's offline proofs](../program/README.md#offline-proofs).

The tools (`fetch`, `record`, `prove`, `simulate`, and `dad`, described in
[the tool's page](../docs/tools.md)) talk to the node through `curl`.

## What every swap is held to

Every swap a proof runs is checked on five points (`proof::holds`, in
`src/proof.rs` and `src/bench.rs`):

1. **Nothing else moved.** Only the payer and the trader signed and both
   are still plain wallets. Of the trader's token accounts, only the leg's
   source lost tokens (no more than the swap takes) and only its
   destination gained any; none changed owner, was closed, or got a new
   delegate or close authority. A payer who is not the trader is untouched
   except for the fee and what the leg declares.
2. **The leg tells the truth** about where the swap takes from and pays
   into, and under which token programs.
3. **No hidden lamports.** The payer lost only the fee, the swap's amounts,
   the rent of accounts the transaction created, and the rent the leg
   declares. A trader who is not the payer gave and received the swap's
   amounts and nothing else.
4. **Compute is declared.** The transaction burnt no more than `dad-tx`
   declares from the leg's number and each token-account creation; each
   creation burnt what is declared for it; and a leg declares no more than
   three times what it burnt.
5. **Every program is known.** Each program the transaction names has an
   image declared by its module or by `dad-tx`.

`tests/bench.rs` makes each clause fail on purpose, so the check is shown to
catch what it claims. A few swaps are held to all points but the fourth,
on purpose (walks longer than `dad-tx` allows, trades sent without a token
account their leg names, and one instruction family written into a leg of
the other); a swap the proof expects the program to
refuse is held to none.

## What every module is proved on

Each module has a test file under `tests/`, run on each of its recorded
cases:

- **Quotes are paid to the atom**, each way the venue trades, over a ladder
  of sizes; where the program can pin the output, a pinned swap takes what
  the module quoted.
- **The leg's limit is the request's.** The same swap asked one atom more
  than it pays (or, pinned, allowed one atom less than it takes) is refused
  by the venue's program with its own limit error. A minimum of zero is the
  request's where the program accepts it; otherwise the venue's section says
  what the leg writes.
- **The input is where the leg says**: another amount written at
  `amount_in_at` is the amount traded, and its quote is paid.
- **What the module refuses, the program refuses**, with the program's own
  error (or the token program's, for a frozen vault, a paused mint or a
  balance overflow).
- **Another wallet** receives the output where the module builds such a
  leg; **another payer** pays the fee and token accounts while the trader
  moves only the swap's amounts.
- **The quote's fee** matches what the program charged, as far as the venue
  shows it.
- **The compute limit** holds for every module at once (`tests/compute.rs`).
- **The builds** in the cases are the ones the module's `proved` list
  names, deployed no later than the cases' slots, and their images are as
  long on chain as declared.
- **The case is complete**: every account a swap reads or names was
  recorded, or recorded as absent.

Each proof counts what it ran and the counts are pinned, so a re-recorded
case or a changed ladder is noticed. Proofs walk cases one at a time
(`proof::each_recorded`), so memory stays at one bench per test thread.
What each call costs is measured on the same cases in `perf/`.

## The compute rule

`dad-tx` declares a transaction's compute from its legs' numbers plus a
fifth, and refuses a transaction that would exceed the per-transaction
maximum. A leg's number is its module's model, not a ceiling; the proofs
count the legs that burnt more than they declared and find none. The fifth
pays for what no number declares: compute-budget instructions, a Token-2022
mint heavier than any recorded one, and a copy of the chain that is behind.
Token-account creations are not in the fifth: `dad-tx` counts each one,
from what is at the account's address (present, absent, or holding
lamports only), at the highest cost measured for that case.

Not proved: mints with extensions other than those written in the tests,
and the same numbers on other builds of the token programs or the
associated token program.

## The modules

Each section names the module's test file and cases, what it proves beyond
the list above, what it does not prove, the recorded cases and the program
builds proved. The module's own documentation (`venues/<name>/src/lib.rs`)
explains the pricing.

### Pump.fun

`tests/pumpfun.rs`, on twelve curves, two of them written (the table below).

Also proved: the creation-slot tax, and the 175 units every trade burns while its rate is above zero, at any slot, declared by every leg; the account lengths a curve has had (up to today's 206 bytes); the rent the program charges the trader or another payer; the buyback wallet the program picks; trades read back by the decoder; the buy that empties a curve and continues on the migrated pool; the token accounts the second instruction family creates by itself.

Not proved: curves with no creator, or paying cashback on a mayhem or token-quoted curve (none of 973 recent mainnet curves did; these are written states); older account lengths other than those listed in the test; a trade in a coin's creation slot on chain (the chain's tax has been 100 basis points since 04-12 and every case is recorded with it; the case of a trade in the creation slot is written, at 250).

| Case | Recorded at slot | What it is for |
|---|---|---|
| `pumpfun-sol` | 477,781,575 | a curve quoted in SOL, of 166 bytes: its next trade grows it to 206 |
| `pumpfun-sol-206` | 477,782,193 | a curve quoted in SOL created since the creation-slot tax, of 206 bytes |
| `pumpfun-creation-slot` | 477,782,193 | written: `pumpfun-sol-206` with the tax of the program's `Global` written to 250 basis points and the curve's slot of creation to the case's, a trade in the coin's creation slot that pays the tax (`case.txt` says which bytes) |
| `pumpfun-sol-late` | 477,782,626 | a curve quoted in SOL, a quarter of its tokens left, holding fees for sweeping |
| `pumpfun-cashback` | 477,773,734 | written: a coin that pays cashback, the second family of instructions: a curve quoted in SOL with its flag written, no such curve trading at the slot (`case.txt`) |
| `pumpfun-mayhem` | 477,774,368 | a mayhem coin |
| `pumpfun-mayhem-empty` | 477,774,689 | a mayhem coin on a curve that holds one lamport of its quote |
| `pumpfun-usdc-mayhem` | 477,776,863 | a mayhem coin quoted in USDC, on a curve that holds two atoms of it |
| `pumpfun-token-quote` | 477,775,938 | a curve quoted in a token, with a creator rate of its own |
| `pumpfun-token-quote-own-rate` | 477,783,068 | another, of a coin that pays its holders, quoted under Token-2022 as the next |
| `pumpfun-token-quote-empty` | 477,776,229 | another, that holds nine atoms of its quote |
| `pumpfun-complete` | 477,774,054 | a curve that sold its last token |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---|---|
| Pump.fun | 477,469,970 | `9278b7bc2876e3507b0e9b6aa5cde07063a2fa05da68f6de29a6eba61d684447` |
| Pump.fun's fee program | 471,854,409 | `a2f8ffec6c018fd5d006041753c59fc47c29dfd572759264045b6fa03b8a2957` |

### PumpSwap

`tests/pumpswap.rs`, on fourteen pools.

Also proved: both instruction families; the fee tiers of the fee program at their thresholds; Token-2022 transfer fees at the edges of an epoch; the volume account and pool rent another payer sends; the buyback wallet the program picks; a vault at the maximum balance.

Not proved: a migrated pool quoted in Token-2022 wrapped SOL (not priced); a migrated coin under the token program; a cashback coin quoted in a Token-2022 mint; a mint with a transfer hook or that does not transfer (refused in the module's own tests); a cashback pool with no coin creator (not opened).

| Case | Recorded at slot | What it is for |
|---|---|---|
| `pumpswap-sol` | 477,779,958 | a pool a curve's migration made, quoted in SOL: priced on its vault and a virtual reserve, the vault holding fees not swept yet |
| `pumpswap-sol-thin-vault` | 477,780,589 | another, whose vault holds less than half its virtual reserve |
| `pumpswap-usdc` | 477,781,229 | a migrated pool quoted in USDC |
| `pumpswap-token-quote` | 477,780,917 | a migrated pool quoted in a token, both mints under Token-2022, with a creator rate of its own |
| `pumpswap-mayhem` | 477,779,051 | a mayhem coin |
| `pumpswap-cashback` | 477,777,189 | a coin that pays cashback: the first family of instructions |
| `pumpswap-cashback-token-quote` | 477,778,100 | another, quoted in a token |
| `pumpswap-cashback-short` | 477,777,785 | another, in an earlier layout of 261 bytes |
| `pumpswap-cashback-mayhem-short` | 477,777,490 | a mayhem coin that pays cashback, in a layout of 245 bytes |
| `pumpswap-flat` | 477,778,429 | a pool no migration made, USDC against wrapped SOL, with no coin creator and a virtual reserve below zero |
| `pumpswap-sol-base` | 477,780,272 | a pool with wrapped SOL as its base, holding three lamports of it |
| `pumpswap-short` | 477,779,660 | a pool in the first layout, 211 bytes, and not its creator's first |
| `pumpswap-one-atom` | 477,779,343 | a pool in the first layout that holds one atom of its base |
| `pumpswap-huge-quote` | 477,778,730 | a pool whose quote vault, under Token-2022, is near the most a balance can be |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---|---|
| PumpSwap | 477,469,907 | `74db8c466746205890d3b5a2d46ef39139b1b1dcce92162d311d04fce295c2d7` |

Its swaps call Pump.fun's fee program too, the build above.

### Raydium CLMM

`tests/raydium_clmm.rs`, on five pools.

Also proved: the bitmap extension (present, absent, foreign, wrong length) and walks into it; the dynamic fee, at its maximum and with the output pinned; limit orders; Token-2022 transfer fees; a leg longer than one packet.

Not proved: on a dynamic-fee pool: negative ticks, an empty range between two positions, limit orders of 2^62 atoms or more, a clock behind the pool's last fee update, and an accumulator past 32 bits. The module's own tests cover each without the program.

| Case | Recorded at slot | What it is for |
|---|---|---|
| `raydium-clmm-sol-usdc` | 469,096,861 | a dense pool: a tick spacing of 1, thirty-nine tick arrays |
| `raydium-clmm-dynamic-fee` | 469,095,972 | a dynamic fee, the fee taken from token 1 |
| `raydium-clmm-fee-on-token-0` | 469,096,839 | the fee taken from token 0 |
| `raydium-clmm-token-2022` | 469,096,976 | a mint under Token-2022 against one under the token program |
| `raydium-clmm-transfer-fee` | 477,276,175 | a mint under Token-2022 that withholds 3% of every transfer, against USDC |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---|---|
| Raydium CLMM | 459,932,378 | `5409ba8fb81f957149f1a3d203140ce65d62acf45695ffe0ac9bfaf7f6d95cc2` |

### Raydium CPMM

`tests/raydium_cpmm.rs`, on twenty-six pools.

Also proved: what the program reports of a swap, against the quote; the config's rates and the creator fee side; pool status and opening time; frozen vaults; Token-2022 mints that withhold or stop transfers; a pool followed swap by swap; the spot answer.

Not proved: ten of the program's twenty-five configs have no recorded pool (their rates are among the written ones); disabled or not-yet-open pools and paused or hooked mints are written states only; a pool at a creator-signed address; fee counts past an amount and reserves near the maximum on both sides (module tests only); compute of mints with extensions beyond the fifteen written.

| Case | Recorded at slot | What it is for |
|---|---|---|
| `raydium-cpmm-sol-usdc` | 470,551,796 | wrapped SOL against USDC, a trade fee of 3,000 per million, no creator's fee |
| `raydium-cpmm-trade-50` | 470,554,616 | a trade fee of 50 per million |
| `raydium-cpmm-trade-300` | 470,554,964 | of 300 |
| `raydium-cpmm-trade-2500` | 470,555,215 | of 2,500 |
| `raydium-cpmm-trade-5000` | 470,555,714 | of 5,000 |
| `raydium-cpmm-trade-7000` | 470,556,069 | of 7,000 |
| `raydium-cpmm-trade-10000` | 470,556,291 | of 10,000, wrapped SOL against a plain coin |
| `raydium-cpmm-trade-15000` | 470,556,498 | of 15,000 |
| `raydium-cpmm-trade-20000-creator` | 470,556,705 | of 20,000, with a creator's fee of 500 taken in token 0 |
| `raydium-cpmm-trade-25000-thin` | 470,556,953 | of 25,000, on a pool that prices on 1,342 and 105 atoms |
| `raydium-cpmm-trade-40000` | 470,557,170 | of 40,000 |
| `raydium-cpmm-creator-off` | 470,557,402 | a config with a creator's rate, on a pool that takes none |
| `raydium-cpmm-creator-token-0` | 470,557,626 | a creator's fee taken in token 0, wrapped SOL, with fees owed |
| `raydium-cpmm-creator-token-1` | 470,557,836 | a creator's fee taken in token 1, wrapped SOL |
| `raydium-cpmm-creator-both` | 470,558,041 | a creator's fee taken in whichever token goes in; the pool owes all three fees in both tokens |
| `raydium-cpmm-creator-21053` | 470,558,270 | the highest creator's rate of the configs, 21,053 per million |
| `raydium-cpmm-creator-new` | 470,558,489 | a pool opened minutes before its slot |
| `raydium-cpmm-token-2022` | 470,558,741 | a mint under Token-2022 that withholds nothing, against one under the token program |
| `raydium-cpmm-transfer-fee` | 470,558,954 | a mint that withholds 3% of every transfer, against one under the token program |
| `raydium-cpmm-transfer-fee-both` | 470,559,089 | two mints that withhold 3% each |
| `raydium-cpmm-guarded-mint` | 470,559,229 | a mint of ten extensions, a transfer fee that changed at an earlier epoch and a pause switch and a hook that are off among them, against one that withholds 1% |
| `raydium-cpmm-guarded-thin` | 470,559,366 | a mint of eight extensions and no transfer fee, of which the pool holds five million atoms, against one that withholds 3% |
| `raydium-cpmm-token-2022-both` | 470,559,505 | two mints under Token-2022 that withhold nothing, one of eight extensions |
| `raydium-cpmm-fees-owed` | 470,559,635 | a pool that owes all but 2,881 and 4 atoms of what its vaults hold |
| `raydium-cpmm-one-atom` | 470,559,764 | a pool that prices on 13,610 atoms and one |
| `raydium-cpmm-hundred-atoms` | 470,559,892 | a pool of 105 atoms a side that owes nothing |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---|---|
| Raydium CPMM | 463,522,946 | `2d9e1c76fd3f760542b19067f3eafaef5febb66bcbfe86bb09f5c7c7b16591de` |

### MetaDAO

`tests/metadao.rs`, on five DAOs' pools (a deep one, one whose vaults the program searches longest for, one deciding a proposal, a thin one and an empty one): each way over a ladder of amounts from an atom to more than a pool can count, 60 swaps paid the quote to the atom, an atom more refused by the program for its minimum, and 12 refused by both where the module has no number.

Also proved: what a proposal's markets add to a swap, with their reserves written over and under the spot market's price, together and apart, so that the program tries from once to a hundred times: 110 swaps, 72 of them with a gain, the module's the program's to the atom; another wallet paying for the trader, beside the creation of the token accounts and alone; another input written where the leg says; the units each leg declares, its tries counted, for every wallet; an empty pool that swaps nothing; trades read back by the decoder (`tests/decode_metadao.rs`).

Not proved: a swap on a proposal's own markets, which trade that proposal's tokens and which the module does not route.

| Case | Recorded at slot | What it is for |
|---|---:|---|
| `metadao-deep` | 484,284,967 | the pool that holds the most |
| `metadao-searched` | 484,285,508 | the pool whose vaults the program searches longest for |
| `metadao-proposal` | 484,286,159 | a DAO deciding a proposal: its markets trade beside the swap |
| `metadao-thin` | 484,297,350 | a thin pool |
| `metadao-empty` | 484,297,439 | a pool that holds nothing |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| MetaDAO | 459,399,315 | `3784a4566a3b53f37cef18857d98820ee373c0f237b8888c1caf27cd25d06a1d` |

### Meteora DAMM v2

`tests/meteora_damm_v2.rs`, on sixteen pools.

Also proved: time-, slot- and price-scheduled fees and the dynamic fee; constant-product pools at the edge of tracking nothing; every point where the program's arithmetic stops a swap; the rate limiter's window, each way, also through the `swap` program; Token-2022 transfer fees; a pool from before the tracked amounts, refused by the module and by the program.

Not proved: a frozen vault (the quote reads no vault and keeps its number; the program refuses with `AccountFrozen`); the program's partial-fill swap (never built); the state a swap leaves; disabled, not-yet-open and first-layout pools are written states; mints with a transfer hook; unknown pool kinds (not opened).

| Case | Recorded at slot | What it is for |
|---|---|---|
| `meteora-damm-v2-both-token` | 484,867,859 | the fee taken from the output of a swap, a flat 0.12% |
| `meteora-damm-v2-only-b` | 484,868,758 | the fee taken in token b, a flat 1.01% |
| `meteora-damm-v2-compounding` | 484,867,987 | a pool priced on a constant product that puts a share of its fee back into what it tracks, opened by slot |
| `meteora-damm-v2-compounding-dynamic` | 484,868,122 | another, with a dynamic fee |
| `meteora-damm-v2-compounding-price-schedule` | 484,868,248 | another, with an exponential schedule in price |
| `meteora-damm-v2-high-fee` | 484,868,630 | a flat 50%, and a vault of token b that holds more than three times what the pool tracks |
| `meteora-damm-v2-dynamic-fee` | 484,868,373 | a flat 50% and a dynamic fee, its accumulator above zero |
| `meteora-damm-v2-fee-99` | 484,868,500 | a flat 99%, token a under Token-2022 |
| `meteora-damm-v2-transfer-fee` | 484,869,810 | token a is a mint that withholds a transfer fee |
| `meteora-damm-v2-schedule-exponential-slot` | 484,869,294 | an exponential schedule counted in slots, on a pool whose fee stops at 50% |
| `meteora-damm-v2-schedule-exponential-time` | 484,869,427 | an exponential schedule counted in seconds |
| `meteora-damm-v2-schedule-linear-slot` | 484,869,555 | a linear schedule counted in slots |
| `meteora-damm-v2-schedule-linear-time` | 484,869,683 | a linear schedule counted in seconds, no dynamic fee |
| `meteora-damm-v2-price-schedule` | 484,868,885 | a linear schedule in price, the fee in token b |
| `meteora-damm-v2-price-schedule-both-token` | 484,869,031 | a linear schedule in price, the fee from the output, token a under Token-2022 |
| `meteora-damm-v2-rate-limiter` | 484,869,164 | the rate limiter, a dynamic fee, and a mint that withholds a transfer fee |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---|---|
| Meteora DAMM v2 | 484,841,442 | `d4fc8fcaab6d71d1515be7350324d5b767ccc3a68d16fd272809503b79e3c72f` |

### Meteora DBC

`tests/meteora_dbc.rs`, on eighteen curves: fourteen that trade and four that migrated.

Also proved: partial fills and the buy that completes a curve; referrals; scheduled and dynamic fees; the rate limiter; withholding coins; the pool a complete curve migrates into; the spot answer.

Not proved: curves quoted in a Token-2022 mint (none found); rate-limiter and withholding coins on chain-made curves (written states); a curve complete but not yet migrated (completed on the bench); legs in the rate-limiter window behind another program; migration under fee options no recorded curve used; the first swap at the lowest fee in the creating transaction; mints with more than nine extensions.

| Case | Recorded at slot | What it is for |
|---|---|---|
| `meteora-dbc-sol` | 470,551,491 | quoted in wrapped SOL, a flat 2%, the fee in the quote, one segment, counted in slots |
| `meteora-dbc-usdc` | 470,553,663 | quoted in USDC, a flat 0.5%, all of the trading fee the creator's, two segments |
| `meteora-dbc-output-token` | 470,553,020 | a coin under Token-2022, the fee taken from what a swap pays out, 77% of the way to its migration |
| `meteora-dbc-near-threshold` | 470,553,985 | the same kind, 1% short of its migration |
| `meteora-dbc-sixteen-segments` | 470,554,018 | sixteen segments, the most the program writes; the creator's share 47% |
| `meteora-dbc-four-segments` | 470,556,964 | quoted in a token of eight decimals, four segments, a linear schedule that has run out, the creator's share 75% |
| `meteora-dbc-token-2022` | 470,554,579 | a coin under Token-2022 with 2.9 kB of metadata, the fee in the quote |
| `meteora-dbc-vesting` | 470,554,915 | a config that locks coins for the creator after the migration, counted in seconds |
| `meteora-dbc-schedule-linear-slot` | 470,555,435 | quoted in USDC, a linear schedule counted in slots, from 90%; the curve tracks one atom of the quote |
| `meteora-dbc-schedule-linear-time` | 470,555,742 | a linear schedule counted in seconds, from 99% |
| `meteora-dbc-schedule-exponential-slot` | 470,556,064 | an exponential schedule counted in slots, from 5% |
| `meteora-dbc-schedule-exponential-time` | 470,556,387 | an exponential schedule counted in seconds, from 97% |
| `meteora-dbc-dynamic-fee` | 470,556,710 | a dynamic fee over an exponential schedule, three segments, its accumulator above zero |
| `meteora-dbc-dynamic-fee-token-quote` | 470,557,295 | a dynamic fee over a flat 1%, quoted in a token, its last swap 56 seconds before |
| `meteora-dbc-migrated` | 470,563,083 | migrated to DAMM v2 under the config whose fees the curve's config writes, a coin under Token-2022; with the pool it migrated into, the seven DAMM v2 configs, and a curve whose coin calls a program on transfer with its config |
| `meteora-dbc-migrated-fixed-fee` | 470,563,289 | migrated to DAMM v2 under a config of a fixed fee (option 4), with the pool it migrated into |
| `meteora-dbc-migrated-token-quote` | 470,563,479 | migrated to DAMM v2 under a config of a fixed fee (option 1), quoted in a token, with the pool it migrated into |
| `meteora-dbc-migrated-damm-v1` | 470,563,683 | migrated to Meteora's first constant-product program, with the pool it migrated into and that program's six configs |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---|---|
| Meteora DBC | 457,502,600 | `c9f45da65b0c87ca76c1ed5ad0d1ef2ead7c3392e8e41f194d50296820a22bb9` |

### Moonit

`tests/moonit.rs`, on nine curves: four constant products (from one that has sold nothing to one a few SOL from its threshold), one past its threshold, two lines (one of an account of 337 bytes), a flat curve and an anti-snipe one.

Also proved: the thresholds where curves complete, found on the program by halving; what the module does not price on a line; a migrated curve; the program's slippage widening; a missing or pre-funded token account; curves of other decimals or supply (not opened).

Not proved: a line's buys and its sales with SOL pinned (not priced); what the two bytes the program reads at offset 82 are for.

### Raydium V4

`tests/raydium_v4.rs`, on nine pools.

Also proved: what a swap writes to the pool account; the fees owed out of the vaults; pool status, frozen vaults, other nonces and mints; a pool followed swap by swap; the largest input a vault can take.

Not proved: the first swap form, which names the order book (not built); a pool with its order book open (none on chain; written, the second form trades it on its vaults); the state a swap leaves; refusals on states no chain reaches (a clock before 1970, a nonce past one byte, an input past a vault's maximum).

| Case | Recorded at slot | What it is for |
|---|---|---|
| `raydium-v4-sol-usdc` | 469,289,436 | a deep pool, SOL its coin and USDC its pc |
| `raydium-v4-ray-sol` | 469,290,700 | SOL its pc, made beside a market of the first order-book program |
| `raydium-v4-coin-sol` | 469,290,765 | a coin of six decimals against SOL |
| `raydium-v4-fees-owed` | 469,290,624 | a pool that owes fees out of both its vaults |
| `raydium-v4-waiting` | 469,291,831 | a pool that opened and still waits for its first trade |
| `raydium-v4-huge-coin` | 469,290,997 | another, whose coin vault holds nine hundred quadrillion atoms |
| `raydium-v4-not-open` | 469,290,878 | a pool that opens a year after its slot |
| `raydium-v4-frozen-vault` | 469,290,823 | a pool whose coin vault its coin's issuer froze |
| `raydium-v4-one-atom` | 469,290,940 | a pool of one atom a side |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---|---|
| Raydium AMM v4 | 445,763,204 | `3849aece6fee86df0090d2824396f29220b5948da34d2ab5c7167655684a6467` |

### Orca Whirlpool

`tests/orca_whirlpool.rs`, on ten pools.

Also proved: the end of the price scale; the arrays a leg names; the oracle and the adaptive fee over a sequence of swaps; Token-2022 transfer fees; the spot price.

Not proved: a pool whose two mints both withhold; compute parts outside the measured grid (seventeen ticks from −443,000 to 443,000, liquidity 10⁴ to 10³², rewards on a grid of operands); a destination requiring a memo; an oracle with a low bump.

| Case | Recorded at slot | What it is for |
|---|---|---|
| `orca-whirlpool-sol-usdc` | 470,553,726 | a deep pool, a tick spacing of 4 |
| `orca-whirlpool-stable` | 470,554,215 | USDC against USDT, a tick spacing of 1 |
| `orca-whirlpool-splash` | 470,554,380 | a tick spacing of 32,896: two arrays span the whole scale |
| `orca-whirlpool-adaptive` | 470,554,530 | an adaptive fee under zero on the tick scale |
| `orca-whirlpool-token-2022` | 470,554,744 | a mint under Token-2022 with extensions it does not use, an adaptive fee |
| `orca-whirlpool-transfer-fee` | 470,555,076 | a mint that withholds on a transfer, an adaptive fee over zero |
| `orca-whirlpool-transfer-fee-epoch` | 470,555,273 | another mint that withholds, under a newer schedule than its first |
| `orca-whirlpool-absent-arrays` | 470,555,455 | a price in an array the chain does not have |
| `orca-whirlpool-dynamic-arrays` | 470,555,685 | tick arrays of the dynamic layout |
| `orca-whirlpool-thin` | 470,555,918 | little liquidity, a wide spacing, an adaptive fee over zero |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---|---|
| Orca Whirlpool | 457,152,296 | `94da79f11a6c57646c7483cbee37dbb135d91dbe4c2a6200e3ef24f4ca776273` |

### Raydium LaunchLab

`tests/raydium_launchlab.rs`, on eleven curves: nine that trade and two that migrated. Every proof that trades runs on each of the nine as recorded and after a pinned buy of a third of what it has left, eighteen states, so that every curve has coins to buy back.

Also proved: the largest swap each way and the partial fill past it; the curve a swap leaves; curves of other kinds; the pool a migration creates; deriving a coin's curve in wrapped SOL; fee vaults created by a swap. The fee vaults are at the prefixed addresses the program takes since 2026-12-07 (and alone from 2026-12-21 13:00 UTC); on most curves recorded one of the two is not on chain yet, and the swap creates it.

Not proved: a curve migrating into AMM v4 (none found); a curve complete but not yet migrated (completed on the bench); fixed-price and linear curves (no config on chain); a swap naming a sharer (never built); a quote mint with a transfer hook; mints with more than ten extensions; a leg one call deeper inside a route.

| Case | Recorded at slot | What it is for |
|---|---|---|
| `raydium-launchlab-sol` | 484,285,484 | quoted in wrapped SOL, the platform's fee 0.75% and the creator's 0.05%, the fee vaults at addresses of a low bump at their bare seeds, the creator's not on chain yet |
| `raydium-launchlab-sol-token-2022` | 484,285,541 | a coin under Token-2022, the platform's fee 5% and no creator's |
| `raydium-launchlab-transfer-fee` | 484,285,658 | a coin that withholds on every transfer, no fee of the platform's or the creator's |
| `raydium-launchlab-transfer-fee-creator` | 484,285,717 | the same kind of coin, the platform's fee 3% and the creator's 0.5% |
| `raydium-launchlab-creator-fee` | 484,285,330 | quoted in wrapped SOL, the platform's fee 1% and the creator's 0.5% |
| `raydium-launchlab-usd1` | 484,285,774 | quoted in USD1, partway to its target |
| `raydium-launchlab-bonk` | 484,285,269 | quoted in a coin of the token program of five decimals |
| `raydium-launchlab-xstock` | 484,285,828 | quoted in a stock token of Token-2022 that can be paused, a coin under Token-2022 |
| `raydium-launchlab-taxed-quote` | 484,285,599 | quoted in a stock token of Token-2022 that withholds on every transfer, a coin that withholds too |
| `raydium-launchlab-migrated` | 484,285,385 | migrated into CPMM, quoted in wrapped SOL; with its vaults, the pool it migrated into and that pool's config |
| `raydium-launchlab-migrated-xstock` | 484,285,430 | migrated into CPMM, quoted in a stock token of Token-2022; with the same |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---|---|
| Raydium LaunchLab | 484,231,613 | `2411580d371c1e4945d030907dc78ac512682d855be99456267767b2b4ca40d4` |

### Meteora DLMM

`tests/meteora_dlmm.rs`, on fifteen pairs.

Also proved: the arrays a leg names and the extra array before the active one; pairs that do not trade; the variable fee over a sequence of swaps; limit orders; Token-2022 transfer fees; the spot price.

Not proved: a launch pair; a pair whose two mints both withhold; bin order layers at extreme amounts beyond those written. Compute rests on parts measured on the states above.

| Case | Recorded at slot | What it is for |
|---|---|---|
| `meteora-dlmm-sol-usdc` | 484,879,214 | the deepest SOL/USDC pair, a step of 4 |
| `meteora-dlmm-stable` | 484,879,377 | USDC against USDT, a step of 1 |
| `meteora-dlmm-wide` | 484,880,336 | a step of 400 |
| `meteora-dlmm-holes` | 484,878,748 | empty arrays between the liquidity over the price, a pair that fills orders, the fee in Y |
| `meteora-dlmm-far` | 484,878,426 | the next liquidity 53 arrays up and 29 down |
| `meteora-dlmm-extension` | 484,878,111 | priced past the pair's bitmap, a mint under Token-2022 |
| `meteora-dlmm-extension-over` | 484,878,271 | arrays past the bitmap over it |
| `meteora-dlmm-token-2022` | 484,879,685 | a mint under Token-2022 with extensions it does not use |
| `meteora-dlmm-transfer-fee` | 484,879,850 | a mint that withholds 3 % |
| `meteora-dlmm-transfer-fee-orders` | 484,880,008 | a mint that withholds 1 %, open orders both sides of the price |
| `meteora-dlmm-volatile` | 484,880,170 | a step of 100 and a variable fee, for the sequence of swaps |
| `meteora-dlmm-thin` | 484,888,539 | a thin pair: a few SOL empty it |
| `meteora-dlmm-fee-in-y` | 484,878,588 | the fee taken in token Y |
| `meteora-dlmm-limit-orders` | 484,878,903 | open orders in bins over the price |
| `meteora-dlmm-not-open` | 484,893,997 | a pair made with its creator's key, not open |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---|---|
| Meteora DLMM | 484,841,302 | `54a3415532ebe838778ff29383f6ea3f2e063cb250d39ed1981e8858210e567a` |

The build before it (slot 423,977,638, `7a03a1465ca5f2ed1331188adb8feb024d6663b78f00f1f3f5346909946083b5`) passes the same proofs on the same cases, run with `DAD_CONFORMANCE_UPGRADE`: it pays the same to the atom.

### Meteora DAMM v1

`tests/meteora_damm_v1.rs`, on seven pools, against the pools' program and the vault program a swap calls. A depeg pool's cached price had expired at the slot of both recorded ones: their proofs set the clock a hundred seconds after the cache, and its expiry is held apart.

Also proved: the minimum written one atom higher; a leg inside a route; vault locked profit; a depeg pool's cached price; compute on unbalanced stable pools and on fuller vaults; the pool a migration creates.

Not proved: a depeg pool's refresh from its stake pool (not priced); a pool of Lido's stake pool; vault strategies holding more than its token account; a partner's or host's share of the protocol fee; a stable loop settling between 22 and 256 turns (no state found).

| Case | Recorded at slot | What it is for |
|---|---|---|
| `meteora-damm-v1-sol-usdc` | 485,093,046 | a constant product of USDC and SOL, a fee of 0.25% a fifth of it the protocol's, an account of 1,387 bytes |
| `meteora-damm-v1-stable` | 485,093,387 | a stable pool of USDT and USDC at an amplification of 100 |
| `meteora-damm-v1-stable-high-amp` | 485,093,692 | a stable pool of USDC and USDT at an amplification of 8,000 |
| `meteora-damm-v1-depeg-spl-stake` | 485,092,402 | a stable pool of SOL and a share of an SPL stake pool at the price it caches |
| `meteora-damm-v1-depeg-marinade` | 485,092,098 | a stable pool of SOL and Marinade's share at the price it caches |
| `meteora-damm-v1-migrated` | 485,092,753 | the pool a launch curve migrated into, recorded from its coin |
| `meteora-damm-v1-thin` | 485,093,944 | a thin pool: a hundredth of a SOL |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---|---|
| Meteora DAMM v1 | 485,053,726 | `14f791cb90dfe1d1328fe645a8f0c2edd38abb70d2570635eadf1f0d0fc80ac0` |
| Meteora's vault program | 457,247,303 | `a3c23d248fa6c4b26a84e2194e53d3a5d6a74d10c878eba10a23589c7b18fdcb` |

The build before it (slot 468,782,174, `ea4e658199aba1f7d02d9db0e8ade226f99e618f96ffd66f4b7901dbafb97f58`) pays the same to the atom on the same cases, and burns more: the numbers a leg declares are over what it burns.

### Heaven

`tests/heaven.rs`, 26 proofs on five pools. The program asks the feed program, a program of its own in each case, for SOL's price on every swap.

Also proved: the swap program's row rules; standard and Pro pools; configs that cap holdings; the SOL a sale may take; the market cap and fee groups; withholding coins.

Not proved: a Pro pool's sale inside a route (it keeps its own minimum); how a capped config limits a buy (not quoted); a coin with a transfer hook or paused (none exists).

| Case | Recorded at slot | What it is for |
|---|---|---|
| `heaven-deep` | 470,658,573 | the second config, 1,165 SOL, past the first tier, a coin with a transfer fee |
| `heaven-thin` | 470,658,772 | the first config, nothing but its virtual SOL and a lamport |
| `heaven-sol` | 470,658,978 | the first config, some three thousand dollars of market cap |
| `heaven-second-config` | 470,659,177 | the second config, its first tier |
| `heaven-pro` | 470,659,381 | a Pro pool, its fees its own |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---|---|
| Heaven | 410,580,266 | `0e18c5af66c10c7f8ccadfa915203303895c0fd977f11f8e57b44331cb0720f1` |
| The feed program | 158,871,428 | `0134979e75058f0bad2bf43bac60d3e3cd287af020d0a6c975f6a69dc26288e3` |

### Manifest

`tests/manifest.rs`, on the SOL/USDC market. A sell of 1 SOL, a sell of 3 SOL
that takes two orders, and a buy of 10 USDC pay the quote to the atom, and
one atom more is refused (custom error 8). On a market of a Token-2022 coin,
each way pays its quote; the swap names the coin's mint, and the same swap
without it is refused (`IncorrectAccount`, custom error 17). An amount past
what a book holds is not quoted: the program would take only what it
matched, and the `swap` program holds a leg to spend its input to the atom
(`ClaimAboveCap` otherwise). Through the `swap` program: the SOL/USDC
market in `route_legs.rs`, the Token-2022 market's two ways alone in its
own test there (it grows the market by a block at the trader's rent, which
the leg declares), and a split over the two SOL/USDC markets both ways in
`route_split.rs`.

Not proved: exact output (the program has the shape; the module does not
quote it); a fill that reaches a global order (the walk stops there, as the
swap does when the global accounts are absent); a mint with a transfer fee
(not quoted).

| Case | Slot | What it holds |
|---|---:|---|
| `manifest-sol-usdc` | 478,808,628 | the live SOL/USDC book |
| `manifest-sol-usdc-2` | 479,448,704 | a second SOL/USDC book, for the split |
| `manifest-t22-sol` | 479,453,406 | a Token-2022 coin against SOL, one free block |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Manifest | 468,598,282 | `138cbf98383b7070afb2841b2e29cd86867cbbd99a5f899674c6a5385d0d36c8` |
| Manifest | 479,472,220 | `0c4fa80e3c9b4a30a24681647ad63f8ae7b491e7531f0bec9ee175678b227168` |

The cases run on the build of 479,472,220, on the states recorded under the
one before: `prove` found the two builds trade alike on every case, proof
and route leg, and on the cases recorded again on the new build, their
compute apart (at most 473 units a swap), which `compute.rs` pins.


### FluxBeam

`tests/fluxbeam.rs`, on eleven pools: two deep ones, SOL against a coin of Token-2022 whose transfer fee was 2% and is now nothing, and against one that withholds 8%; one that withholds 3.5% up to a cap; SOL against a coin of the token program, and against one of Token-2022 with no extension that taxes; a pool whose owner takes 99% of every swap; a thin one; two coins and no SOL, one withholding 1%; a pool all of the token program, its pool mint too, whose fee account is closed; an atom of SOL against nothing, its fee account closed too; and a pool of a constant price.

Also proved: a closed fee account (the program skips the owner's fee); Token-2022 transfer fees; a frozen vault; constant-price pools (opened, never priced). The program takes back the least input that keeps its product, and the pool says where that may leave atoms with the trader: `route_legs.rs` lands SOL to the coin, a coin bought after another leg, the coin to SOL and the coin to SOL to another through the `swap` program; `route_remainder.rs` lands the same of Aldrin and the token-swap deploys, with the atoms left in the middle of a route.

Not proved: curves other than constant product (not priced); exact output (no instruction); a host account taking part of the owner's fee (never named). No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `fluxbeam-deep` | 476,521,658 | deep SOL pair, with a transfer fee that falls from 2% to zero |
| `fluxbeam-transfer-fee` | 476,521,733 | deep SOL pair, 8% transfer fee on the coin |
| `fluxbeam-transfer-fee-low-cap` | 476,521,804 | 3.5% transfer fee that reaches its cap on larger swaps |
| `fluxbeam-spl-token` | 476,521,876 | SOL against an SPL Token coin |
| `fluxbeam-token-2022` | 476,521,955 | SOL against a Token-2022 coin with no transfer fee |
| `fluxbeam-owner-fee` | 476,522,040 | 99% owner fee |
| `fluxbeam-thin` | 476,522,109 | thin SOL pair |
| `fluxbeam-nearly-empty` | 476,522,182 | one atom of SOL, empty other vault, closed fee account |
| `fluxbeam-no-sol` | 476,522,248 | two coins other than SOL, one with a 1% transfer fee |
| `fluxbeam-constant-price` | 476,522,315 | constant-price curve opened for discovery but not priced |
| `fluxbeam-spl-pool-mint` | 476,522,510 | SPL Token on both sides and on the pool mint, closed fee account |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| FluxBeam | 207,458,738 | `8065afdd131ae8a09e2493c6a03fcd1c5ae7a6fb799dc48bd3ab19de05bf134f` |

### Gavel

`tests/gavel.rs`, on six pools of Ellipsis Labs' Plasma program: the deepest, SOL against a coin at 30 basis points all of them the protocol's; a thin one at the same fee; one of no fee; one at 25 basis points whose LPs keep nine tenths of it; one quoted in another token than SOL; and one with no LP shares, its vaults closed. Every swap pays the module's quote to the atom, each way, from an atom up and with the output pinned either way; one atom short, the program refuses it for its limit (its builtin `InvalidArgument`); where the module has no number for the depth, the program refuses the swap too.

Also proved: the virtual order of a window. A swap of a hundredth of a reserve moves each pool; in the same window, 71 swaps the other way, at four sizes and pinned either way, are paid what the module quotes on the pool as the first swap left it, which fills the order at the snapshot's price before the curve; a few seconds on, in the next window, 35 more find no order and are paid the curve, as quoted. The program pays only the token accounts of the wallet that signs: a leg for another wallet is declined, and a swap written to pay another's account is refused (`IllegalOwner`). A pool whose fee recipients hold no share, written so, is refused by both; written back, it trades. The spot answer and the small-trade bound hold on every pool and on every pool with its order.

Not proved: a vault frozen by its mint's issuer (a quote reads no vault; the program would refuse the swap); the LP reward factor past 2⁷⁹ (not checked). No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `gavel-deep` | 483,932,572 | the deepest pool, SOL against a coin, 30 basis points all of them the protocol's |
| `gavel-thin` | 483,932,630 | a thin SOL pair at the same fee |
| `gavel-no-fee` | 483,932,689 | a pool of no fee, its snapshot of a past window apart from its reserves |
| `gavel-lp-share` | 483,932,748 | 25 basis points, the protocol's part 10%: the LPs' fees and reward factor move |
| `gavel-other-quote` | 483,932,807 | a pool quoted in another token than SOL |
| `gavel-empty` | 483,932,872 | no LP shares and closed vaults: opened, stopped by its bytes, not priced |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Plasma | 363,331,997 | `aaed24eabdb2292129a86bcbc77fe31c1474bcb887260a535d1aeb844fd019fa` |

### OpenBook V2

`tests/openbook_v2.rs`, on five markets: a deep book, one with a taker fee, one of a tight spread, one that pays its makers a rebate, and one with orders on one side alone. 52 takes, 25 of them of several orders, pay the module's quote to the atom, each way, and take from the trader the lots filled and no more; the events each adds to the heap are the ones counted. Where the module has no number for the depth, a sale of more lots than the bids hold, written by hand, sells a part and succeeds: the program holds no minimum.

Also proved: orders that expired on the best of a side are passed as the program passes them, the first five leaving an event each; a heap with no room for the take's events is refused by both; a market past its last second or whose admin signs is refused by both.

Through the deployed `swap` program: WIF sold on the book and its USDC into SOL on a CPMM pool, and SOL to USDC to WIF, pay the quote of the last hop to the atom, and what is under a lot stays with the trader. A sale built on one book and landed after another took its best bids is refused (`LegRate`), where the leg alone would have been paid what was left, down to a thousandth of the quote. With no row for the venue nothing is built.

Not proved: a market with an oracle or an admin (not priced); a vault frozen by its mint's issuer (a quote reads no vault; the program would refuse the take). No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `openbook-v2-deep` | 484,128,915 | WIF against USDC, a deep book on both sides |
| `openbook-v2-tight` | 484,129,041 | a tight spread, many orders at close prices |
| `openbook-v2-fee` | 484,128,970 | a market with a taker fee: it is kept out of a buy's budget and never charged |
| `openbook-v2-rebate` | 484,129,100 | a market whose makers are paid a rebate by the taker |
| `openbook-v2-one-sided` | 484,129,214 | orders on one side alone |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| OpenBook V2 | 250,859,864 | `a3eb0fad20778b31a20c6b98e4e61b8e9425ccbfb27a96f8165f70c0381bafa8` |

### Archer

`tests/archer.rs`, on the SOL/USDC market. A sell of 1 SOL and a buy of
10 USDC pay the quote to the atom, and one atom more is refused
(`SlippageToleranceExceeded`).

Not proved: exact output (no instruction); a taker fee other than zero on
this market (the formula is held in the crate, and the recorded market
charges none). The leg names no place for its input: a route of the
`swap` program writes atoms where the program reads lots (custom 1 on the
input, 703 on the floor), and a swap leaves atoms below a lot with the
trader. A single step goes alone, with its lots, row or not
(`route_legs.rs`: both ways land with a row; a route of two steps through
it is declined).

| Case | Slot | What it holds |
|---|---:|---|
| `archer-sol-usdc` | 478,786,216 | the live SOL/USDC book, one maker, no taker fee |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Archer | 473,788,104 | `3cfd1894c28e0124cd5045f4c85f909d0ff065e7b598eac40f12c60e8712353a` |

### Byreal

`tests/byreal.rs`, on two pools. Both hold dynamic tick arrays, which the module reads as the ticks they hold.

Also proved: a pool's own fee when its account sets one and the config's fee when it does not; the fee taken from the input on both sides; exact output both ways; another wallet named to pay; a pool whose swaps are off, refused by the module and by the program; a pool whose dynamic fee is on (bit 4 of byte 1,096), refused by the module and by `swap_v2` (`SwapDynamicFeeEnabled`, custom error 6048).

Not proved: a pool on the decay fee (bit 0 of byte 1,096), which the module does not quote while the program still trades it; `swap_v3_dyn`, the swap that adds the Pyth fee; a pool whose tick arrays are the fixed layout (none of the recorded pools has one; the unit tests walk that layout).

| Case | Recorded at slot | What it is for |
|---|---:|---|
| `byreal-sol-usd1` | 478,701,272 | SOL against USD1, deep, the pool's own fee, token 1 named as the quote |
| `byreal-thin` | 478,701,358 | a thin pool of a coin against USDC, the config's fee |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Byreal | 473,252,785 | `22f2309b6211d98d982d76cae4b0295d6afe119523de58f4d86a3a35854aa135` |

### Deriverse

`tests/deriverse.rs`, on the SOL/USDC instrument. A sell of 1 SOL and a buy of 10 USDC pay the module's quote to the atom, and the program refuses the same swap asked for one atom more (custom error 320).

Not proved: an exact-out leg, which the module does not quote; the spot page, because a small trade fills on the pool inside the spread at a better price than the book a large trade walks.

| Case | Recorded at slot | What it is for |
|---|---:|---|
| `deriverse-sol-usdc` | 484,311,960 | SOL against USDC, the pool and the resting book |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Deriverse | 484,280,923 | `75379eb0373f9653f39888b4c0411db22b03e0ff8256586fa366d4837d86991f` |

### JupLend

`tests/juplend.rs`, on four pools. A swap pays the module's quote to the atom each way, exact input and exact output, and the program refuses the same swap asked for one atom more.

Also proved, on the recorded pools from the recorded second to a month later, as interest runs and the market's limits open: 1,512 swaps of amounts from one too small to one past what trades, and 600 refused by both, none by the module alone; a pool's own limit at the market, supplied or owed, found to the atom by both (eight ways); another wallet named to pay the fee; a pool whose swaps are off, refused by both.

Not proved: a leg inside a route, as no pool the module prices trades SOL; a pool whose center price an oracle answers, or whose range moves, which the module does not price; the market's most use of a token, which no recorded pool comes near.

| Case | Recorded at slot | What it is for |
|---|---:|---|
| `juplend-asym` | 482,223,011 | what it supplied alone, a range wider under its center price than over it |
| `juplend-debt` | 482,222,899 | what it owes alone, USDC against USDT |
| `juplend-jupusd` | 482,222,780 | both products, a swap split between them |
| `juplend-usdg` | 482,222,558 | what it supplied alone, a mint under Token-2022 |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| JupLend, the pools | 473,720,900 | `69d328bc3a73321f13cb9eabdb400f128fb972fb8357dcdaa923e0465751cb84` |
| JupLend, the market | 453,953,579 | `afc2ffb48042500766b47dada39603d2aeb36caab3751ad37b4ffafcd437883b` |
| JupLend, the oracle | 466,022,647 | `d6d7592619a15e7a6c7e39185eb27b99fa3c79dfbbfd1b15fc6204c969aa8cac` |

### Meteora DLMM Pro

`tests/dlmm_pro.rs`, on nine pools. A swap pays the module's quote to the atom each way, and the program refuses the same swap asked for one atom more.

Also proved, on states written over the recorded ones: every kind of base fee (one that stands, one that falls with time, one that falls with the price; linear and compound) before the pool's point, along its schedule and past it, with the part that grows with volatility inside its filter, its decay and past both, and the fee taken from the output or always in token Y (1,060 swaps, and 540 refused by both); limit orders among liquidity on the same ticks, begun and not, on either side (548 swaps, and 124 refused by both); another wallet named to pay; a pool whose swaps are off, one that is not open yet and one that opens by a rule the program does not know, refused by both. The program's circuit breaker at the pool authority: swaps off, alone or with every action, refused by both, the swap that fills in part too (`ActionDisabled`); every other action off, none, or lamports there and no breaker, both swap to the atom (48 swaps, 32 refused by both). The swap that fills in part (`swap_partial_fill`, never built, read as the venue's trade): it pays what the module quotes for the input it took, to the atom where it stops at the end of its input or of the arrays its leg names (101 fills, 45 of them cut short); where it stops at a tick it names, to the atom on 333 fills and at most 3 parts in a million less on 53, the program stopping at that tick's price.

Not proved: a breaker the program owns that is not one (no build writes it). The cases were recorded again on the build below, deployed at slot 482,848,103; the build they were first recorded on, of 480,098,866, is no longer the chain's.

| Case | Recorded at slot | What it is for |
|---|---:|---|
| `dlmm-pro-curve` | 482,870,539 | a launch pool whose fee falls as the price rises |
| `dlmm-pro-extension` | 482,870,616 | limit orders in arrays the bitmap extension holds |
| `dlmm-pro-falling-fee` | 482,870,689 | a fee that falls with time and compounds, counted in slots, a mint under Token-2022 |
| `dlmm-pro-frontier` | 482,870,766 | liquidity under a dynamic fee, few ticks far apart |
| `dlmm-pro-orders` | 482,870,840 | SOL against USDC on limit orders alone, opened at a point |
| `dlmm-pro-rewards` | 482,870,912 | a pool that pays rewards, whose ticks are longer |
| `dlmm-pro-sol-usdc` | 482,870,993 | SOL against USDC, dense, the fee always in USDC |
| `dlmm-pro-timed` | 482,871,066 | liquidity and limit orders, a fee that fell with time |
| `dlmm-pro-token-2022` | 482,871,139 | limit orders against a mint under Token-2022 |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Meteora DLMM Pro | 482,848,103 | `f5772ba1320cb9aa633c2f73081d7650656443d1f3773b5ac0e7125e97153a95` |

### PancakeSwap

`tests/pancakeswap.rs`, on three pools. A swap pays the module's quote to the atom each way, exact input and exact output, and the program refuses the same swap asked for one atom more.

Also proved: the bytes other builds of the program read as a fee of the pool's own are padding to this one; an exact output whose mint withholds a transfer fee, refused by the module and by the program; another wallet named to pay; a pool whose swaps are off, refused by both.

| Case | Recorded at slot | What it is for |
|---|---:|---|
| `pancakeswap-fee-on-token-1` | 482,175,187 | a coin whose mint withholds a transfer fee |
| `pancakeswap-sol-pump` | 482,175,694 | SOL against a Token-2022 mint, ticks close together |
| `pancakeswap-sol-usdc` | 482,174,793 | SOL against USDC, deep |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| PancakeSwap | 432,564,695 | `9ce4a4342cc1bf1dbc7f94da433811593ebd8bcb3ae47487c74421726c0d1978` |

### Boop.fun

`tests/boop_fun.rs`, on five curves, both of the program's formulas among them.

Also proved: a buy past the lamports left to the target takes only what fills the curve and pays what `BoopPool::traded` says, under a minimum the leg scales; the rent of the fee vault a coin's first buy makes, charged to the buyer or paid ahead by another payer; the units each leg declares, for every wallet, from the tries of the addresses the program derives; a graduated curve and a paused config, refused by both; trades read back by the decoder (`tests/decode_boop_fun.rs`), with their log lines and without.

Not proved: a formula the program has not written yet (a curve of another `damping_term` is not opened).

| Case | Recorded at slot | What it is for |
|---|---:|---|
| `boop-fun-deep` | 483,932,059 | a curve of the second formula, deep |
| `boop-fun-first-formula` | 483,932,136 | a curve of the first formula |
| `boop-fun-fee-200` | 483,932,213 | a fee of 200 basis points |
| `boop-fun-fresh` | 483,932,290 | a curve that holds no lamports |
| `boop-fun-graduated` | 483,932,361 | a curve that no longer trades |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Boop.fun | 362,618,777 | `3eb1d8e8470d1411c531a2c1d257db8a0cab34d9b97632fad5666ca6f19ce403` |

### MemeFun

`tests/memefun.rs`, on four curves, of the two shapes the program has opened curves with.

Also proved: the units each leg declares, for every wallet; trades read back by the decoder (`tests/decode_memefun.rs`), with their log lines and without.

Not proved: a curve past the lamports where its drain stops or its second fees start, which no recorded curve has reached (module tests only); a shape or a drain no mainnet curve has, which is not opened.

| Case | Recorded at slot | What it is for |
|---|---:|---|
| `memefun-tapered` | 484,141,496 | the deepest curve, of the tapered shape |
| `memefun-linear` | 484,141,652 | a curve of the linear shape |
| `memefun-early` | 484,141,883 | a curve of the tapered shape that has raised little |
| `memefun-fresh` | 484,142,059 | a curve that has sold nothing |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| MemeFun | 453,295,836 | `ea09ced8c82b30646ad6205d50341b8276d334b4e9403d9ec26021b27d0c2bd6` |

### Rise

`tests/rise.rs`, on seven markets, six against wrapped SOL and one against USDC: each way over a ladder of amounts from an atom to more than a market can count, 69 swaps paid the quote to the atom, an atom more refused by the program for its minimum, and 57 refused by both where the module has no number, trades under the market's least among them.

Also proved: amounts drawn at random on every market, 704 swaps paid and 136 refused by both; 448 paid and 116 refused on states written over the recorded ones (a line, reserves that cannot pay a sale whole, other fees and shares, other taxes); another wallet paying for the trader, beside the creation of the token accounts and alone; another input written where the leg says; the units each leg declares, for every wallet, from the times the program halves a buy and from where a sale leaves the market; a market closed one way, refused that way by both; trades read back by the decoder (`tests/decode_rise.rs`).

Not proved: a launch, which the program trades by other instructions until it graduates; a market whose floor does not follow its trades, of which mainnet has none; and a collateral whose transfers can be stopped or taxed. The module opens none of them.

The program was upgraded at slot 487,404,258. The proof of that build (`docs/upgrade.md`) found every piece alike: 119 trades on the seven markets as recorded and 119 on them recorded again, the module's own proofs, its decoder's, the routes' and the compute's, with no account, event or unit of compute moved. `tests/rise.rs` keeps the ladder on it: 69 swaps paid to the atom and 57 refused, on the states below and on those of `live-cases/`, recorded while it ran. Its account is 1,405,517 bytes, 2,856 more than the one before: the module declares the longer.

| Case | Recorded at slot | What it is for |
|---|---:|---|
| `rise-deep` | 484,419,663 | the largest market, past its hinge |
| `rise-floor` | 484,419,839 | a market at its floor price |
| `rise-ramp` | 484,419,926 | a market at the end of its ramp |
| `rise-reserve` | 484,420,012 | a market whose curve reserve holds collateral, past its ramp |
| `rise-second` | 484,419,752 | the second largest, past its hinge, of a coin taxed 100 basis points |
| `rise-taxed` | 484,420,106 | a coin taxed 300 basis points |
| `rise-usdc` | 484,428,824 | a market of USDC |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Rise | 481,811,416 | `5996ae8e2cb10cfea4fcdc95da67b467eb938434d6e1ace1528b1a3af3bf3b58` |
| Rise | 487,404,258 | `8b8cec146f2042979d11e76734f5ac6c038fc8c784f89dde09e3293dc809f72e` |

### send.fun AMM

### Stabble CLMM

`tests/stabble_clmm.rs`, on five pools, the few of the program's that hold liquidity. A swap pays the module's quote to the atom each way, exact input and exact output, and the program refuses the same swap asked for one atom more: 32 exact inputs and 7 exact outputs to the atom, and 88 amounts past a pool's depth refused by both.

Also proved: the bytes other builds of the program read as a fee of the pool's own are padding to this one; another wallet named to pay and to be paid; a pool whose swaps are off, refused by both. Each recorded swap crosses no tick: the units a leg declares a turn and an array are those of PancakeSwap's build of the same older source, and the swap's own (83,157 to 94,351 burnt) are measured here.

| Case | Recorded at slot | What it is for |
|---|---:|---|
| `stabble-clmm-sol-usdc` | 484,283,183 | SOL against USDC, thin |
| `stabble-clmm-sol-usdt` | 484,283,339 | SOL against USDT, thin |
| `stabble-clmm-stb-usdc` | 484,283,030 | the venue's deepest pool, liquidity on one side |
| `stabble-clmm-stb-usdc-wide` | 484,283,659 | the same pair under another fee config |
| `stabble-clmm-usdc-usdt` | 484,283,497 | two stablecoins |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Stabble CLMM | 377,879,224 | `263abe7bbb595b779e7be3be7a230758f7469740dfab31ddd985d49dccf41e82` |

### Saros DLMM

`tests/saros_dlmm.rs`, on seven pairs. A swap pays the module's quote to the atom each way, exact input and exact output, and the program refuses the same swap asked for one atom more (its errors 6004 and 6005): 77 exact inputs and 95 exact outputs run, and 164 amounts past a pair's depth or its bins refused by both.

Also proved: the volatile fee carried from swap to swap, the clock moved between them, 57 in sequence each to the atom; another wallet named to pay and to be paid; a leg run with another input. The program sets no limit on the bins a swap crosses, but it logs each bin with an event of its own and its heap runs out between 29 and 36 bins (29 at the fewest, on a hook pair walking up): with every bin filled, 14 swaps of more bins than the module allows each run the program out of heap, and the module stops at 24.

| Case | Recorded at slot | What it is for |
|---|---:|---|
| `saros-dlmm-debut-saros` | 484,317,894 | a young pair against SAROS |
| `saros-dlmm-fee-usdc` | 484,314,153 | a coin whose Token-2022 mint withholds a transfer fee |
| `saros-dlmm-saros-usdc` | 484,313,810 | liquidity far from the active bin: refusals only |
| `saros-dlmm-sol-usdc` | 484,313,264 | SOL against USDC |
| `saros-dlmm-t22-saros` | 484,318,063 | a Token-2022 mint on a pair with the rewarder hook |
| `saros-dlmm-usdc-usdt` | 484,313,446 | two stablecoins, the rewarder hook |
| `saros-dlmm-usds-usdc` | 484,313,618 | two stablecoins |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Saros DLMM | 376,317,878 | `2af807547c9a91c75a926ad13e6d03541cf3a0155a3a710f0ca799fd629e6aa1` |
| Saros rewarder hook | 376,317,984 | `06b0f1ec586ac1641af77565ae71d698d4bae9a595f72be992d74563c694f794` |

### Saber

`tests/saber.rs`, on seven pools: USDC against USDT, its amplification ramped down and the ramp over; one all on one side, 992 million of a coin against 0.67 USDC; one of a coin against less than a thousandth of a SOL; a paused one; two coins of nine decimals; an amplification of one with a fee of 6%, half of it the admin's; and two coins of eight decimals.

Also proved: a frozen vault, either one; an admin-fee account closed, which stops the swaps that pay out of its side though the admin's share is nothing; another wallet paid, another payer; the invariant and the new reserve turn for turn as the program's Newton's method settles them, which the compute declared counts.

Not proved: a swap on the clock while an amplification ramps (no pool ramped when the cases were recorded; the crate's tests hold the formula); a swap whose invariant takes so many turns that no transaction holds what the leg would declare: the module refuses it (`unsupported`) where the program alone would run it, thirteen sizes of the ladder on the pool all on one side. No exact output (no instruction). No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `saber-usdc-usdt` | 483,925,711 | USDC against USDT, 198,013 and 828,488, the ramp from 8,000 to 5,000 over |
| `saber-imbalanced` | 483,925,830 | 992,300,016 of a coin against 0.67 USDC, all 256 turns for the invariant from the coin's side |
| `saber-sol` | 483,925,887 | 946,440,980 of a coin against 0.000338 wrapped SOL |
| `saber-paused` | 483,925,940 | a paused pool of a coin against USDC |
| `saber-nine-decimals` | 483,925,995 | 151,352 against 132,127, nine decimals each, an amplification of 1,000 |
| `saber-amp-one-high-fee` | 483,926,049 | a billion a side, an amplification of one, a fee of 6% and half of it the admin's |
| `saber-eight-decimals` | 483,926,110 | 100,531 against 72,770, eight decimals each, an amplification of 750 |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Saber | 119,721,738 | `eeacf0770556dabc19c0c5e11e3f3d743367e200781bdc3d9d1c5b49c2ca6992` |

### Saber (Decimals)

`tests/add_decimals.rs`, on four wrappers, one of each multiplier the program's wrappers have on chain: ten, a hundred, a thousand and a million. The instruction carries no minimum, so what reaches the trader is compared with the quote at every size.

Also proved: a request above the rate, declined before it is sent; the atoms an unwrap leaves with the trader, which are why the leg names no input to rewrite; a frozen vault, refused by both; a deposit past what the wrapped token's supply can count, stopped at the same atom by both; another wallet named to receive, refused by both, the program paying the one that signs; another payer.

`tests/route.rs` writes both Saber rows on the bench, then runs USDT → USDC → wrapped USDC through the `swap` program. The wrapper receives the first leg’s USDC credit, leaves no middle balance, and pays the quoted wrapped amount. An unwrap that leaves dust goes alone. No exact output (no instruction). No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `add-decimals-usdc` | 484,147,061 | USDC given nine decimals, 67,222 of it held |
| `add-decimals-usdt` | 484,147,112 | USDT given eight, 561 held |
| `add-decimals-times-ten` | 484,147,162 | a coin of eight decimals given nine, 7,609 held |
| `add-decimals-times-a-million` | 484,147,212 | a coin of nine given fifteen, 0.08 held |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Saber (Decimals) | 114,149,094 | `2d0f6e341290fba2df6f2225183e7826bd9a386c80344d0f756b24e48e7cce30` |

`tests/sendfun_amm.rs`, on the two pools that hold wrapped SOL on mainnet, both of a creator's fee of ten basis points: each way over a ladder of amounts from an atom to more than a pool holds, 30 trades paid the quote to the atom, an atom more refused by the program for its minimum, and 6 refused by both where the module has no number.

Also proved: the rates of a trade that names no partner, read from its platform's partner config: at six pairs of the program's rate and the LPs' written there, 72 trades paid the quote to the atom, and a config that leaves nothing of a trade, that is not one, or that is absent refused by both; another wallet paying for the trader, beside the creation of the token accounts and alone; another input written where the leg says; the units each leg declares, for every wallet; a paused pool refused by both; trades read back by the decoder (`tests/decode_sendfun_amm.rs`).

Not proved: a trade under another partner's config, which a leg never names; pools quoted in another token, whose transfers call a program (the module does not price them); a creator's fee in another mode (none on mainnet).

| Case | Recorded at slot | What it is for |
|---|---:|---|
| `sendfun-amm-deep` | 484,294,161 | the pool that holds the most SOL |
| `sendfun-amm-second` | 484,294,322 | the other pool of SOL |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| send.fun AMM | 477,172,806 | `103d3f405c19e5f4150af8ebcc9621a77a3e44b37fafc2266ea7655e29be48e3` |

### send.fun Launchpad

`tests/sendfun_launchpad.rs`, on the two curves that raised the most wrapped SOL on mainnet and one that raised nothing yet: each way over a ladder of amounts from an atom to more than a curve holds, 23 trades paid the quote to the atom, an atom more refused by the program for its minimum, and 20 refused by both where the module has no number (a sale on a curve that raised nothing, a sale paid nothing).

Also proved: the program's rate, read from its platform's partner config: at five rates written there, 75 trades paid and took what the module says to the atom, and a config that leaves nothing of a trade, that is not one, or that is absent refused by both; a buy past the coins left, which the program takes in part (what the last coins cost) and which completes the curve, after which both refuse every trade; another wallet paying for the trader, beside the creation of the token accounts and alone; another input written where the leg says; the units each leg declares, for every wallet; a curve marked closed refused by both; trades read back by the decoder (`tests/decode_sendfun_launchpad.rs`).

Not proved: a trade under another partner's config, which a leg never names; curves quoted in another token (the module does not price them); a creator's fee in another mode or rate (none on mainnet).

| Case | Recorded at slot | What it is for |
|---|---:|---|
| `sendfun-launchpad-deep` | 484,321,909 | the curve that raised the most SOL |
| `sendfun-launchpad-fresh` | 484,322,082 | a curve that raised nothing yet |
| `sendfun-launchpad-second` | 484,323,579 | the curve that raised the second most |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| send.fun Launchpad | 477,172,806 | `beb2931ab1636b5c37b165b7efa49c8e729d80338c45fd93e4be2a16571be134` |

### Trends

`tests/trends.rs`, on four curves, of the two openings the program has had.

Also proved: the units each leg declares, for every wallet; a buy past the lamports that fill a curve, taken in part, and the curve it leaves inactive; trades read back by the decoder (`tests/decode_trends.rs`).

Not proved: a curve whose market value has passed the first step of the fees, which no recorded curve has (module tests only).

| Case | Recorded at slot | What it is for |
|---|---:|---|
| `trends-deep` | 484,148,790 | the curve that holds the most SOL |
| `trends-older` | 484,151,039 | a curve of the older opening |
| `trends-fresh` | 484,151,173 | a curve that has sold nothing |
| `trends-migrated` | 484,153,382 | a curve that moved to its pool |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Trends | 416,564,720 | `467ab615d0d4a10a030a874dedb4e0c194cddc1cf9a0fec77280a06181236cba` |

### Virtuals

`tests/virtuals.rs`, on five curves. A buy is held by what it receives and by what it is given to spend, a sale by what it gives.

The program has no buy of a given input: the module quotes the most coins the amount pays for and sends them with the amount as the most they may cost. Thirty such buys receive the quote to the atom and spend what the module says; 24 spend the whole amount, three an atom less, and three, on a curve all but emptied, less by under what one more atom of the coin costs. One coin's atom more is refused.

Through the deployed `swap` program, and without a row for the venue on the curve alone: such a buy alone, first, last and in the middle of a route, 45 of them on the three curves that trade, pays the quote of the last step to the atom, and so does a sale on one curve that pays for a buy on another. What is left of the VIRTUAL stays in the trader's account, which the route leaves open. Fed less than its coins cost, or landed after another buy, the whole transaction is refused whatever the slippage; fed more, the difference stays with the trader. The pools of USDC against VIRTUAL and of the coin against SOL beside the curve are two recorded CPMM pools with one side written over: no recorded pool trades a coin that is still on its curve.

Also proved: the units each leg declares, for every wallet, the search for a curve's vaults counted; the buy that graduates a curve, which it leaves inactive; what the program cannot do, refused and declined; trades read back by the decoder (`tests/decode_virtuals.rs`), with their log lines and without.

Not proved: a curve that has graduated and not moved yet, which no recorded curve is (module tests, and the curve a graduating buy leaves on the bench).

| Case | Recorded at slot | What it is for |
|---|---:|---|
| `virtuals-deep` | 484,156,443 | the curve that holds the most VIRTUAL |
| `virtuals-searched` | 484,156,576 | a curve whose vaults the program searches nine bumps for |
| `virtuals-thin` | 484,156,705 | a curve that holds two VIRTUAL |
| `virtuals-unlaunched` | 484,156,830 | a curve that never opened |
| `virtuals-moved` | 484,156,955 | a curve that moved to its pool |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Virtuals | 319,985,732 | `4fb0c085f7a1afb74e2445c70c46c6744b51acc7879d0e86a61c9460342b3a25` |


### Stabble Stable Swap

`tests/stabble_stable.rs`, on six pools of two tokens and every pair of four pools of three to five: USDT against USDC, the amplification ramped from 4,000 to 5,500 and the ramp over; SOL against an LST, ramped down from 75 to 15; PYUSD of Token-2022 against USDC; a coin of six decimals against SOL scaled down by two, 0.22 SOL against 15.9 million of the coin and a fee of 0.35%; 0.80 USDC against 1.3 million of a coin of six decimals; two stocks of Token-2022, of eight and six decimals; USDC, USDT and a third dollar; two pools of four, dollars and LSTs against SOL; and five dollars, 13 to 53 of each.

Also proved: every account a swap reads and names; another wallet paid, another payer; the input written where the leg says; a paused pool and a paused mint, refused by both; the invariant and the new balance turn for turn as the program's Newton's method settles them, which the compute declared counts. The tokens sit in the vault program's shared accounts, and the swap's fee share leaves to the vault's beneficiary: both programs run.

Not proved: a swap on the clock while an amplification ramps (no recorded pool was ramping; the crate's tests hold the formula); a mint that withholds a transfer fee (`unsupported`, none recorded). No exact output (the program pins only the input). No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `stabble-stable-usdt-usdc` | 484,285,824 | 14,996 USDT against 2,935 USDC, the ramp from 4,000 to 5,500 over |
| `stabble-stable-sol-lst` | 484,287,936 | 24.43 SOL against 24.56 of an LST, the ramp from 75 to 15 over |
| `stabble-stable-token-2022` | 484,288,022 | 40.44 PYUSD of Token-2022 against 74.48 USDC |
| `stabble-stable-scaled-down` | 484,288,109 | 15,865,708 of a coin against 0.22 SOL, SOL's amounts scaled down by two, a fee of 0.35% |
| `stabble-stable-imbalanced` | 484,290,111 | 0.80 USDC against 1,335,187 of a coin of six decimals |
| `stabble-stable-xstocks` | 484,290,208 | two stocks of Token-2022, 0.89 and 8.38, of eight and six decimals |
| `stabble-stable-three-tokens` | 486,094,141 | three dollars: 418 of one of Token-2022, 423 USDC, 1,885 USDT, the ramp to 6,000 over |
| `stabble-stable-four-tokens` | 486,094,331 | four dollars, 19.54 to 70.46 of each, one of Token-2022, an amplification of 4,000 |
| `stabble-stable-four-lsts` | 486,094,516 | 1.71 jupSOL, 1.30 JitoSOL, 1.02 mSOL and 7.12 SOL, the ramp to 16 over |
| `stabble-stable-five-tokens` | 486,094,700 | five dollars, 12.93 to 52.57 of each, two of Token-2022, the ramp to 5,000 over |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Stabble Stable Swap | 471,391,543 | `44ef6ba373be0003cc1c1e3c4b93c077723647893b99f5de6eacd4c869c5eab1` |
| Stabble Vault | 346,353,426 | `3f4a951238225053fd9f7abc4f292b2da2e2ff9ae18df84864395615997aabbc` |

### Stabble Weighted Swap

`tests/stabble_weighted.rs`, on seven pools of two tokens and every pair of four pools of three and four: JUP against a coin of nine decimals at 80/20 and a fee of 2%; USDC against SOL at 80/20, 50/50 and 20/80, a fee of 1%; a coin of nine decimals against JUP at 50/50 and a fee of 0.01%; a stock of Token-2022 against USDC at 80/20; an empty pool of SOL against USDC at 25/75, run with balances the test writes; a wrapped bitcoin, SOL and USDC at 60/20/20; a dollar, ORCA, JUP and USDC at 40/25/15/20; three coins and SOL at a quarter each; and the same weights where one coin is scaled by half of what its decimals ask.

Also proved: every account a swap reads and names; another wallet paid, another payer; the input written where the leg says; more than 30% of a balance, a paused pool and a paused mint, refused by both. The power of the weights is the program's own 34.30 fixed point, its products truncated: a sale too small for it is worth nothing, and the module says so. The tokens sit in the vault program's shared accounts, and the swap's fee share leaves to the vault's beneficiary: both programs run.

Not proved: a mint that withholds a transfer fee (`unsupported`, none recorded). No exact output (the program pins only the input). No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `stabble-weighted-80-20` | 484,348,094 | 7,757.77 JUP at 80 against 6,370.57 of a coin at 20, a fee of 2% |
| `stabble-weighted-usdc-sol` | 484,348,178 | 5,987.90 USDC at 80 against 26.14 SOL at 20, a fee of 1% |
| `stabble-weighted-50-50` | 484,348,259 | 215.79 SOL against 12,351.48 USDC, a fee of 1% |
| `stabble-weighted-20-80` | 484,348,341 | 116.27 USDC at 20 against 8.11 SOL at 80, a fee of 1% |
| `stabble-weighted-low-fee` | 484,348,424 | 3,156.01 of a coin against 0.90 JUP, a fee of 0.01% |
| `stabble-weighted-xstock` | 484,348,508 | 0.01 of a stock of Token-2022 at 80 against 1.81 USDC at 20, a fee of 2% |
| `stabble-weighted-25-75` | 484,348,591 | an empty pool of SOL at 25 against USDC at 75, a fee of 0.2% |
| `stabble-weighted-three-tokens` | 486,157,009 | 0.0020 of a wrapped bitcoin at 60, 0.53 SOL at 20 and 32.09 USDC at 20, a fee of 1% |
| `stabble-weighted-four-tokens` | 486,157,200 | 240.72 of a dollar at 40, 461.85 ORCA at 25, 1,535.94 JUP at 15 and 401.48 USDC at 20, a fee of 2% |
| `stabble-weighted-four-coins` | 486,157,391 | 428, 1,047 and 140,525 of three coins of six decimals and 0.48 SOL, 25 each, a fee of 1% |
| `stabble-weighted-four-scales` | 486,157,580 | 65.66, 324.30 and 1,139.46 of three coins and 0.12 SOL, 25 each, the third scaled by 500 at six decimals, a fee of 1% |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Stabble Weighted Swap | 471,391,464 | `729ca2c3fbfe4c1f4e878533332cc25000b321dd7456499caa6ccb07bbf63315` |
| Stabble Vault | 346,353,426 | `3f4a951238225053fd9f7abc4f292b2da2e2ff9ae18df84864395615997aabbc` |

### Stableswap

`tests/stableswap.rs`, on the six pairs of its four coins: USDC, USDT, CASH and xoUSD, the last two of Token-2022.

Also proved: every account a swap reads and names; another wallet paid, another payer; the input written where the leg says; a frozen exchange and a fee past what the program takes, refused by both; the vault's last atom and every fee rounded as the program rounds it; a mint its issuer paused, refused by both.

Not proved: a swap with the proof the exchange's router signs, which the module does not build; a mint that withholds a transfer fee (`unsupported`, none recorded). No exact output (the program pins only the input). No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `stableswap-usdc-usdt` | 484,439,173 | 53,247.96 USDC against 33,965.12 USDT |
| `stableswap-xousd-usdt` | 484,439,248 | 417,384.68 xoUSD against 33,965.12 USDT |
| `stableswap-xousd-cash` | 484,439,342 | 418,180.68 xoUSD against 38,211.23 CASH, both of Token-2022 |
| `stableswap-cash-usdc` | 484,439,420 | 38,211.23 CASH against 53,167.96 USDC |
| `stableswap-cash-usdt` | 484,439,494 | 38,211.23 CASH against 33,965.27 USDT |
| `stableswap-xousd-usdc` | 484,439,573 | 417,464.68 xoUSD against 53,167.96 USDC |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Stableswap | 425,370,986 | `45d0063bc7a98d62989f182378937da3b9be60da4c2aafcefb3243c5cfebd7b6` |

### Perena

`tests/perena.rs`, on the six pools that trade: USDC against USDG, FDUSD, MOVEUSD, wM and AUSD, and the three pairs of its pool of USDC, USDT and PYUSD. The program solves its curve in floating point and holds the answer to it in integers; the module's answer is the integer one, and the program pays it at every size, input pinned and output pinned.

Also proved: every account a swap reads and names; another wallet paid, another payer; the input written where the leg says; the last atom of a reserve; a paused pool, refused by both.

Not proved: a coin whose rate is not one (`unsupported`; every pool of one is paused). No trade decoder.

The program was deployed again at slot 486,673,403, the same executable in a longer account, and the cases were recorded again. The chain had every pool but USDC/wM paused: their files keep it, and the proofs read that one byte as it was before (`read-as`).

It was upgraded at slot 487,033,613, to another executable in a shorter account. What holds the module to that build, beside the differential (`docs/upgrade.md`):

- **Its swaps, on pools that traded.** `trading-cases/` keeps the six cases as first recorded, before any pool was paused, sealed by `trading-evidence.txt`; no byte of them is written. Both executables pay the module's quotes to the atom there, input pinned (54) and output pinned (101), refuse what the module does not price with the same errors, as many times each (74 and 59), and leave every account alike over the 232 trades of the differential.
- **The chain that runs it** (`live-cases/`, as it was). Only USDC/wM traded: 2 swaps pay their quote and 14 are refused, 8 and 12 with the output pinned. The other seven pairs were paused: the module answers `inactive`, the program `FunctionPaused`, and no account moves. Those 28 are refusals, not swaps.
- **Its image, to the byte.** The account is 889,213 bytes, and the one before it 1,116,136: each is held exactly. The module declares the longer. The assembler counts the larger of what a module declares and the length it is told, so that number is exact on the older build and 226,923 bytes over on this one; an account one byte longer is counted whole.

| Case | Slot | What it holds |
|---|---:|---|
| `perena-usdc-usdg` | 486,675,874 | 3,990.59 USDC against 3,853.90 USDG of Token-2022 |
| `perena-usdc-fdusd` | 486,675,746 | 512.53 USDC against 1,170.24 FDUSD |
| `perena-usdc-moveusd` | 486,675,812 | 3.00 USDC against 194.47 MOVEUSD |
| `perena-usdc-wm` | 486,675,502 | 0.05 USDC against 0.05 wM of Token-2022 |
| `perena-usdc-ausd` | 486,675,679 | 11.83 USDC against 7,482.97 AUSD |
| `perena-usdc-usdt-pyusd` | 486,675,945 | 114,000 USDC, 107,000 USDT and 50,000 PYUSD of Token-2022 |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Perena Numeraire | 486,673,403 | `177325c4ccc46e85c4584a10d6c7a7d15fd83d9f5949bbe554e45570227e8775` |
| Perena Numeraire | 487,033,613 | `ccdc8e3a922f565330c5e5f3e2f5bd36646e41acc18dfae8dd5cc7c1f7584a07` |

### Perena Star V2

`tests/bankineco.rs`, on four of its vaults, each of which mints and burns its share for USDC. The instructions carry no minimum, so what reaches the trader is compared with the quote at every size; alone, a leg is built through the `swap` program.

Also proved: every account a swap reads and names; another wallet named to receive, refused by both; another payer; the input written where the leg says; a halted vault, a price too old, the window of withdrawals and the vault's most value, held to the atom.

Not proved: the shares of a tranche, which are other mints; what a vault has lent or invested (`no_depth` past what it holds). No exact output (no instruction). No trade decoder.

The cases were recorded again on the build below, deployed at slot 486,624,278, which pays the same to the atom as the one before it and burns up to 2,998 compute units less a swap. The chain had the first three vaults halted by their circuit breakers: their files keep it, and the proofs read that one byte off (`read-as`).

| Case | Slot | What it holds |
|---|---:|---|
| `bankineco-usd-star` | 486,646,065 | 7,046,847.45 shares of USD*, two tranches beside them, 324,481.45 USDC held |
| `bankineco-susd-fr` | 486,646,008 | 4,566,534.40 shares, 20,938.94 USDC held |
| `bankineco-perena-credit` | 486,645,946 | 5,306,450.98 shares, 179.03 USDC held |
| `bankineco-coalesce-credit` | 486,632,667 | 15 shares, 14.50 USDC held |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Perena Star V2 | 486,624,278 | `00cfea3f917055b0f8a08e63767b0fcd0d62591825b3ffb0872a8f3da7973db1` |

### Sanctum SOLS

`tests/sanctum_sols.rs`, on both pools there are, which mint their token for wrapped SOL one for one and give it back. Neither instruction carries a minimum and the rate never moves: a leg asked for an atom more is declined.

Also proved: every account a swap reads and names; another wallet paid, another payer; the input written where the leg says; a pool gives what it holds over its rent, and no more, by both.

Not proved: native SOL in or out, which other instructions of the program move. No exact output (no instruction). No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `sanctum-sols-swsol` | 484,440,334 | 2,040.29 of the token out |
| `sanctum-sols-small` | 484,440,398 | 20.06 out |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Sanctum SOLS | 451,354,174 | `84694df6a52f948f8d45acf79a989de2699bd056038d61056cbbfa746dac46da` |

### Sanctum Infinity

`tests/sanctum_infinity.rs`, on seven pairs of its one pool, each against wrapped SOL: INF, and six stake pools' tokens. Every token is held to the calculator the program calls for its worth, each at the build deployed: a case holds only its token's stake pool.

Also proved: every account a swap reads and names; a pinned output, to the atom, and refused for an atom less; another wallet paid; another payer; the input written where the leg says; INF at later slots, and with wrapped SOL sent to its reserve; a pool disabled or rebalancing, refused by both; a swap so small the pool would lose by it, refused by both.

Not proved: a token against another without wrapped SOL between, which is two pairs of one account and no route crosses it twice; mSOL and SOLS, whose worth has another calculator; the program's separate instructions that add and take liquidity. No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `sanctum-infinity-inf` | 484,526,317 | 1,195,929.35 INF out, 16,400.21 SOL held |
| `sanctum-infinity-sctm` | 484,526,475 | 1,477,655.62 sctmSOL held |
| `sanctum-infinity-hasol` | 484,526,638 | 20,799.84 haSOL held |
| `sanctum-infinity-jupsol` | 484,526,831 | 14,365.24 jupSOL held |
| `sanctum-infinity-rasol` | 484,527,003 | 0.32 raSOL held |
| `sanctum-infinity-closed` | 484,527,160 | three atoms held, not taken in any more |
| `sanctum-infinity-stale` | 484,527,318 | 747.83 fmSOL held, its stake pool not updated since epoch 1,112 |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Sanctum Infinity | 411,884,877 | `2fd31fca1b93a4911e4937a970aaa2ee06e09d66eff8376b0c551e3bed35f9f7` |
| Its fees | 376,937,485 | `b6e540c924cd2780a631f71b1622b52ad998e494ad21ef95ae5eb77deb69a1db` |
| Worth of wrapped SOL | 248,060,231 | `f3bf1f84c834736c71dc2157a4d1882197120432919915e922c10d033688c9ec` |
| Worth of an SPL Stake Pool token | 248,053,685 | `d2c640ad9c7330a457653df4a3566507b2858f15683f71c17733a1eb2ad71dee` |
| Worth of a Sanctum Single token | 248,057,484 | `6a1292d752277ee797feac9b6068d4d376a722fac830190baea3e240fc779d57` |
| Worth of a Sanctum Multi token | 258,005,833 | `68ddf28a2d09991eb3b39ead8072150fde90d74b8ff5359afd6bec4524a8c3ba` |

### SPL Stake Pool, Sanctum Single, Sanctum Multi

`tests/stake_pool.rs`, on eleven pools of the stake pool program's three deploys, SOL in for the pool's token and out of its reserve. All three run one executable, and one module's code. SOL is the trader's own lamports either way, held to the lamport.

Also proved: every account a swap reads and names; another wallet paid; another payer; the input written where the leg says; a pool of another epoch, refused by both; a way that wants a signature, `inactive`; the referral's share, a fee whose account is closed, and the reserve to its last lamport, as the program has them.

Not proved: a pool whose token withholds a transfer fee (`unsupported`); stake accounts in and out, which are no swap of two tokens; a deposit the pool's own authority signs. No exact output (no instruction). No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `stake-pool-free` | 484,441,950 | 144.70 of the token out, no fee either way |
| `stake-pool-fee-in` | 484,441,698 | 1,596.49 out, a fee on the way in |
| `stake-pool-fee-out` | 484,441,778 | 66,065.10 out, a fee on the way out |
| `stake-pool-21-validators` | 484,441,857 | 63.92 out, over 21 validators |
| `stake-pool-referral` | 484,442,027 | 3.70 out, a share of the fee to the referrer |
| `sanctum-single-bybit` | 484,442,108 | 797,746.78 out, on one validator |
| `sanctum-single-token-2022` | 484,442,187 | 0.10 out of a token of Token-2022 that withholds a fee of its transfers, which the module does not price |
| `sanctum-single-no-fee-account` | 484,442,268 | 251.09 out, the account of the fee closed |
| `sanctum-single-signed` | 484,442,342 | 1,477,661.94 out, its deposits signed |
| `sanctum-multi-39-validators` | 484,442,419 | 289,520.13 out, over 39 validators |
| `sanctum-multi-deposits-only` | 484,442,502 | 94,288.54 out, its withdrawals signed |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| SPL Stake Pool | 469,669,929 | `40ff077967f1616ea2e14088dbb13c918a93f185ea1a60f87b8025f198f844c7` |
| Sanctum Single | 469,964,062 | `40ff077967f1616ea2e14088dbb13c918a93f185ea1a60f87b8025f198f844c7` |
| Sanctum Multi | 469,964,029 | `40ff077967f1616ea2e14088dbb13c918a93f185ea1a60f87b8025f198f844c7` |

### Solayer

`tests/solayer.rs`, on five of its endogenous vaults, each of which gives a token for sSOL one for one and takes it back. Neither instruction carries a minimum and the rate never moves: a leg asked for an atom more is declined.

Also proved: every account a swap reads and names; another wallet named to receive, refused by both; another payer; the input written where the leg says; a vault gives what it holds, and no more, by both.

Not proved: SOL into sSOL itself, which is a stake pool's. No exact output (no instruction). No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `solayer-sonic` | 484,443,463 | 20,434.13 sSOL held |
| `solayer-hashkey` | 484,443,820 | 1,139.79 held |
| `solayer-bitget` | 484,444,102 | 1,100.18 held |
| `solayer-bybit` | 484,444,371 | 0.42 held |
| `solayer-okx` | 484,444,644 | a thousand atoms held |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Solayer Endogenous | 302,204,161 | `1ff1b7ffec13ef06b8d4d6858877b3bbb2333a4db5bf97f7cff22b6fc7f150b8` |

### xORCA

`tests/xorca.rs`, on the one staking vault. A stake carries no minimum, so what reaches the trader is compared with the quote at every size; alone, a leg is built through the `swap` program.

Also proved: every account a swap reads and names; another wallet named to receive, refused by both; another payer; the input written where the leg says; xORCA is not swapped back, since an unstake waits; what the vault owes to those who wait is not counted, by both.

Not proved: an unstake, which pays after a wait and is no swap. No exact output (no instruction). No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `xorca-vault` | 484,455,571 | 10,388,319.65 ORCA held, 5,894,988.10 xORCA out |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| xORCA | 370,039,372 | `44d5ac6e34b4584890c44d72ea3f9af5ab2f8fcf2874a5f3a78ab6bc264f786b` |

### VaultLiquid Unstake

`tests/vault_liquid.rs`, on five markets of its one pool of SOL. A sale of a stake pool's token pins what goes in, a purchase what comes out, both to the atom.

Also proved: every account a swap reads and names; another wallet paid; the input written where the leg says; a market that is off, a stake pool of another epoch and a pool short of SOL, refused by both; the markets of a token that does not trade, `inactive`.

Not proved: a purchase that pins its input and a sale that pins its output (no instruction). No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `vault-liquid-jupsol` | 484,455,999 | 113.27 JupSOL held |
| `vault-liquid-bybit` | 484,456,130 | 2,276.75 bbSOL held |
| `vault-liquid-bnsol` | 484,456,266 | 16.52 BNSOL held |
| `vault-liquid-disabled` | 484,456,402 | a market that does not trade |
| `vault-liquid-stale` | 484,456,541 | a token whose stake pool is an epoch behind |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| VaultLiquid Unstake | 419,656,198 | `d34380ae5125b096ebd6c518aa89f9614a486d5b8fb00d7d2e62b46250f42296` |

### Helium Network

`tests/helium.rs`, on both treasuries, MOBILE and IOT redeemed for HNT. The program ignores the least output it is given, so what reaches the trader is compared with the quote at every size; alone, a leg is built through the `swap` program.

Also proved: every account a swap reads and names; another wallet paid, another payer; the input written where the leg says; HNT is not swapped back; the circuit breaker lets out in its window what the module says, to the atom.

Not proved: a treasury of another curve than the two there are. No exact output (no instruction). No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `helium-mobile` | 484,455,671 | 5,274,239.06 HNT against 39,417,321,593.72 MOBILE |
| `helium-iot` | 484,455,833 | 2,223,118.66 HNT against 14,690,478,146.91 IOT |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Helium Treasury Management | 339,861,344 | `bbf6488f8e10e220c2b05704dbaa60ed1fc715ca2134c0f565d22b3455a86cbe` |
| Helium Circuit Breaker | 339,861,292 | `41ba5e90d421afaa295a7677f4702bfe2fbf6f6a47113bb526a0b2b7dfa798ec` |

### Jupiter Lend Earn

`tests/jup_earn.rs`, on seven of its markets. A deposit pins what goes in, a withdrawal what goes in or what comes out, all to the atom.

Also proved: every account a swap reads and names; another payer; another wallet named to receive, declined; the input written where the leg says; the rate a second, an hour, a month and a year later; the lending market's withdrawal limit, written a thousand tokens away, to the atom; a market the lending market paused, refused by both.

Not proved: a deposit that pins its output (the program can pay an atom less); what the lending market's vault holds past what is not lent, which the module leaves out (`no_depth`) and the program pays on six of the seven; a market of USDGO, whose token account costs more to create than the heaviest mint recorded here, which the margin pays. No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `jup-earn-usdc` | 484,472,259 | 351,293,316.74 jlUSDC, 50,907,422.23 USDC held by the lending market |
| `jup-earn-usdt` | 484,472,364 | 14,516,748.38 jlUSDT, 3,226,556.26 USDT held |
| `jup-earn-sol` | 484,472,467 | 312,571.77 jlWSOL, 521,048.37 SOL held |
| `jup-earn-jupusd` | 484,472,570 | 32,446,941.84 jlJupUSD, 4,479,977.88 JupUSD held |
| `jup-earn-usds` | 484,472,676 | 1,433,315.10 jlUSDS, 117,008.34 USDS of Token-2022 held |
| `jup-earn-eurc` | 484,472,778 | 2,714,857.52 jlEURC, 423,217.68 EURC held |
| `jup-earn-usdg` | 484,472,887 | 3,748,730.88 jlUSDG, 833,291.71 USDG of Token-2022 held |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Jupiter Lend Earn | 453,954,884 | `043ec5c874ddfbe0a9338620a788de96523c0c0b16df619710c53f66f0d4b473` |
| Jupiter Lend Earn, the rewards | 453,954,509 | `58a18fe98d5e59a57e3af8ee49a41369bd60d96c5ad6302243f9d40bf87cbde8` |
| JupLend, the market | 453,953,579 | `afc2ffb48042500766b47dada39603d2aeb36caab3751ad37b4ffafcd437883b` |

### Huma

`tests/huma.rs`, on both modes of its one open pool, USDC deposited for PST and for the mode that earns nothing, and withdrawn at once. The instructions carry no minimum, so what reaches the trader is compared with the quote at every size; alone, a leg is built through the `swap` program.

Also proved: every account a swap reads and names; another payer; another wallet named to receive, declined; the input written where the leg says; the largest withdrawal, to the atom, and those around what the pool's own account can pay, where the rest comes out of Jupiter Lend Earn; the rate of a later second; the five days after which a withdrawal waits for the other mode's count, to the second; the lender's account, opened by the first withdrawal alone.

Not proved: a withdrawal while the pool lends elsewhere (`unsupported`). No exact output (no instruction). No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `huma-pst` | 484,473,124 | 375,291,219.04 PST, 601,899.93 USDC at hand and 11,004,431.86 jlUSDC |
| `huma-maxi` | 484,473,261 | 380,520.24 tokens of the mode that earns nothing, the same USDC and jlUSDC |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Huma | 426,862,901 | `c74e82486deee0ae0a4dadc2df39c8e5c77b6e31b087664b2d9ac2d3594c7d8d` |
| Jupiter Lend Earn | 453,954,884 | `043ec5c874ddfbe0a9338620a788de96523c0c0b16df619710c53f66f0d4b473` |
| JupLend, the market | 453,953,579 | `afc2ffb48042500766b47dada39603d2aeb36caab3751ad37b4ffafcd437883b` |

### Hylo Exchange

`tests/hylo_exchange.rs`, on the eleven pairs of six accounts: cbBTC, ZEC, HYPE and ONyc each against hyUSD and against its leveraged token, jitoSOL against hyUSD and xSOL, and hyUSD against USDC. Only the input is pinned.

Also proved: every account a swap reads and names; another payer; the input written where the leg says; a leg for another wallet, refused by both; every quote at twelve prices from four tenths of the recorded one to a third over it, where the ratio of what backs hyUSD crosses every step of its fees, and USDC a hundredth either side of a dollar; a price of Pyth's as it gets old, in seconds and in slots; what an epoch mints and redeems, up to its last atom; the program and a pair paused, a yield not taken, hyUSD owed to its stakers.

Not proved: the swaps against USDC that rebalance a pair, which the module does not build. hyUSD for a leveraged token and back, and hyloSOL, on every way, are turned off in the program's build. USDC's vault holds an atom on chain: hyUSD is redeemed for USDC on the bench with a vault that was given some. No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `hylo-exchange-cbbtc` | 484,551,131 | cbBTC's two pairs |
| `hylo-exchange-zec` | 484,551,192 | ZEC's two |
| `hylo-exchange-hype` | 484,551,263 | HYPE's two |
| `hylo-exchange-onyc` | 484,551,332 | ONyc's two, with a few dollars in them |
| `hylo-exchange-sol` | 484,559,970 | jitoSOL's two |
| `hylo-exchange-usdc` | 484,551,398 | USDC's, one for one |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Hylo Exchange | 484,009,318 | `a201e7c87edcd8a8226e1d28096820165ba016f04f956642e67dce5a3a9c37eb` |

### M Swap

`tests/m_swap.rs`, on the ten pairs of the five dollars its one account trades. The instruction carries no minimum: what is burnt and what is minted are compared with the quote, and the least a request takes is the `swap` program's to hold. `tests/route_cases.rs` runs every pair through that program, both ways, and routes of two steps with an Orca Whirlpool pool of USDC and USD.infra, M Swap first and last (`routes/usdc-usd-infra-dollars`): each is paid its quote to the atom, and asked one atom more is refused.

Also proved: every account a swap reads and names; a pinned output; another wallet paid; another payer; the input written where the leg says, which on a sale of USDKY its program does not read; every quote with M worth from a millionth to a quarter more than recorded; the last atom of the M that backs a dollar; whatever stops a swap (a dollar off the list, or no longer letting the program in, a mint paused, an account frozen), refused by both; a fee kept by USDKY's issuer, `unsupported` once M has earned.

Not proved: xoUSD, which does not let the program in; M itself, which the program gives to a few wallets alone; a dollar into another through a third, which is two pairs of one account and no route crosses it twice; so also USDKY in the middle of a route: no pool that pays it out was found. No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `m-swap-dollars` | 484,744,152 | USDKY, Wrapped M, USDK, USDSF and USD.infra |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| M Swap | 401,360,913 | `1145aa6e8ca98ab8fdbd07c610b1bbf99763d28fb131c581cf4f1f8cb0c75471` |
| USDKY | 401,378,485 | `8682431bf7e0cd2d3fb96efbf78ff04cb7f029d987dc49eff2525bcd7c5fb00f` |
| Wrapped M | 401,380,624 | `cb205c82ca1434ce5ebfa877d2c2be5dbb3ad2e9da7aa1903804e3a71ecb203b` |
| USDK | 401,369,371 | `e379fd279f6f1f4fab8d7b97274eec4f024b9bd54b1dc2dea751d1e447f7631d` |
| USDSF | 401,367,257 | `b162c35782b784419eb9947682cb9f75f63d9bfc43eb8a171dba7c8326324e7a` |
| USD.infra | 479,079,193 | `717ada6af609299c535e3dc1a2c4e4b14057d55873efede3d07325219deba647` |

### Voltr

`tests/voltr.rs`, on seven vaults, each of which mints a share for its asset and burns it. The instructions carry no minimum, so what reaches the trader is compared with the quote at every size; alone, a leg is built through the `swap` program.

Also proved: every account a swap reads and names; another payer; another wallet named to receive, declined; the input written where the leg says; the largest withdrawal a vault pays, to the atom of what it holds idle; the rate of a later second, with a yearly fee and with a profit given out over time; each way stopped by the vault's admin and by the program's, refused by both.

Not proved: a withdrawal of a vault where it waits (`unsupported`); an asset that withholds a transfer fee (`unsupported`, none recorded). No exact output (no instruction). No trade decoder.

| Case | Slot | What it holds |
|---|---:|---|
| `voltr-usdc` | 484,473,379 | 24,572.18 shares, 0.57 USDC idle |
| `voltr-charges` | 484,473,450 | 0.08 shares, 1,390.38 USDC idle, a charge on what is deposited or withdrawn |
| `voltr-yearly-fee` | 484,473,525 | 0.04 shares, 0.05 SOL idle, a yearly fee |
| `voltr-profit-over-time` | 484,473,598 | 14,615.96 shares, 0.49 USDC idle, a profit given out over time |
| `voltr-sol-lst` | 484,473,677 | 435.19 shares, 8.01 of a stake pool's token idle |
| `voltr-token-2022` | 484,473,748 | 146.16 shares, 120.75 USDG of Token-2022 idle |
| `voltr-waits` | 484,473,823 | 1,318,745.71 shares, 1,559.41 USDC idle, withdrawals that wait |

| Program | Deployed at slot | SHA-256 of the executable |
|---|---:|---|
| Voltr Vault | 445,223,838 | `084add59613719efc87260ed24d83fa4f61638bcac242aa413d8d16e84cd4df9` |

## A route through the `swap` program

`tests/route.rs` runs what `dad-assembler` builds for a route, unchanged, on
recorded pools placed on one bench (SOL/USDC on a Meteora DLMM pool, a coin
against USDC on a PumpSwap pool, and for the split SOL/USDC on a Raydium
CPMM pool) with the `swap` program built from this repository's source:

| Program | Deployed at slot | SHA-256 of the executable |
|---|---|---|
| The `swap` program | 480,401,259 | `e88f9e2f1cd9eae695bf5afd0437107ff2cc9d0bdb10eb07f4288b76f2dbc81b` |

[Build the program from source](../program/README.md) to supply its ELF
locally; the build and the bench both check it against `build.txt`. The
config is written by the test, one row per venue from the module's own
`Venue::row`. The proofs cover:

- one and two steps, exact-in, paying the last step's quote to the atom;
  the same route asking one atom more is refused (`ClaimBelowFloor`);
- a two-step exact-out, the intermediate account created and closed, and
  the wrapped SOL closed; only the payer signs;
- the transaction under the compute it declares, and the `swap` instruction
  itself under `dad_assembler::envelope_units`;
- with no row for a venue in the config, a single step sent as the venue's
  own instruction, and a two-step route through it declined;
- a split (three fifths on DLMM, two fifths on CPMM) as one transaction of
  two `swap` instructions;
- the config instructions (`INIT_CONFIG`, `SET_VENUE`, `SET_PAUSE`,
  `SET_PARAMS`) on a second deploy of the same ELF.

**`JIT` groups** (`tests/route_jit.rs`, SPEC §4.6.1): the recorded SOL/USDC
pools of Orca Whirlpool, Raydium CPMM, Raydium AMM v4 and Raydium CLMM on
one bench (Orca's case first: its clock is the latest), a split built by
`dad-assembler` and folded into one group (`dad_assembler::jit::fold`), run
on the venues' own programs:

- groups of two and four, each way, at sizes from a ten-thousandth to a
  tenth of the shallower constant product, with one leg and with two: the
  program gives each candidate the share the kernels give it on the state
  it reads, each candidate's venue takes that share and pays its module's
  quote of it to the atom (the program's event), the kernel's quote of each
  share is the module's, an order is shared between two pools, and both
  concentrated pools are called;
- a pool moved between the quote and the landing: the best pool at the
  quote (a constant product by other wallets' swaps, a concentrated pool
  by the price those swaps would leave, written into its account) is
  refused by the fixed route's minimum, and the group lands on the next
  pool at its quote;
- compute: the program's own burn within `dad_assembler::envelope_units`,
  and over the fixed route's within `pred_jit` (kernel 1) and
  `pred_jit_cl` (kernel 3) a candidate;
- groups of one, each way, on PumpSwap, Pump.fun, LaunchLab and Meteora
  DAMM v2 (its fee on the output, in token b, a high fee): at amounts both
  the kernel and the module quote (a Pump.fun buy whose spend is taken
  whole, a curve's sale within what it sold), the venue takes and pays
  what the route does unfolded (a native-SOL leg moves the rent it
  declares) and, but for native SOL out, its module's quote. Every way of
  every case is proved; a LaunchLab curve that has sold nothing
  (`raydium-launchlab-sol`) buys only.

**A venue that counts in lots** (`tests/route_lots.rs`, SPEC §19 rule 7):
the recorded Archer SOL/USDC market beside Raydium CPMM's pool, whose
one-step route through the program is the template; its step is Archer's
own leg with its input and minimum patched with `DIV` at the market's lot
sizes. Each way the transaction lands on the real programs: Archer takes
whole lots (the source keeps under one input lot and the price of one
output lot, which the source claim allows) and pays its module's quote of
them to the atom, above the floor. The router still sends Archer alone;
a route through it is the router's to build.

**The frozen corpus** (`tests/swap_corpus.rs`): the 107 `SWAP` instructions
in `swap-corpus/`, byte for byte, each with what it must do (land with the
recorded balance changes, or be refused with its exact error), run against
this executable and the test-only venue in `program/stub-venue`. It is the
wire's compatibility contract.

## The whole transaction on a node

LiteSVM does not count loaded bytes the way a validator does, and does not
check signatures. `simulate` sends what the router builds to a node's
`simulateTransaction` (nothing is sent to the chain):

```
DAD_CONFORMANCE_RPC=<node URL> cargo run --bin simulate -- [--frames <file>] <wallet> <atoms>:<pool>[,<pool>...][|<pool>[,<pool>...]...][:<input mint>] ...
DAD_CONFORMANCE_RPC=- cargo run --bin simulate -- --pools <case>...
```

A route is its pools in order (a pool by its account, a curve by its coin's
mint), fed that many atoms of its input (native SOL unless a mint is
given). Routes apart by `|` are one split: the atoms divided evenly
among them, each route its own `swap` instruction. Each is simulated three times: as built (it lands under its
declared compute and loaded bytes), with the loaded-bytes limit set to what
the node counted (it lands), and one byte under that (refused with
`MaxLoadedAccountsDataSizeExceeded`). The tool exits non-zero if any of
these fails.

## A pool's account before it is opened

`tests/bytes.rs`, on all 175 pools of the eighteen modules: what a module
reads from a pool's account alone (its pair, `Venue::names`; whether it
trades, `Venue::trading`; and finding it from a mint, `Venue::scan`) agrees
with the pool as opened.

## The spot answer

`tests/spot.rs`, on every pool of every case, each way. A module's
`Pool::at_spot` (what an amount is worth before a swap moves the pool, the
reference for price impact) is held to four things:

1. **The contract** (`dad_venue::check::spot`) on a ladder of amounts up to
   the largest the pool fills: no quote pays more than the answer (beyond the
   pool's declared `small_trade_bound`), every answer is one rate rounded
   exactly, and either every amount has an answer or all share one refusal.
2. **A small swap on the program**: a millionth of the pool's input side is
   paid its quote, and asking one atom more than the answer is refused.
3. **The program's own numbers**: the answer is the rate the program logs or
   writes for that swap, multiplied out in 256 bits.
4. **Where a price can rise with size**, the swap paid more than the answer
   is run on the program, and the bound is held.

States the recorded cases lack are in `tests/spot_states.rs`.

The same tests check the search's guard (`dad_search::guard`) on every
quoted amount of every recorded pool: each trade's price impact is measured
against these answers, read backward where an answer overflows a `u64`.

## A case

A case is a folder under `cases/`: the chain at one slot, as far as one
pool's swaps read it.

```
slot     <slot>
clock    <slot> <epoch start> <epoch> <leader schedule epoch> <unix time>
rent     <lamports a byte>
account  <address> <owner> <lamports>
absent   <address>
program  <address> <loader> <deployed slot> <image bytes> <executable bytes> <sha256>
read-as  <address> <offset> <byte the chain had> <byte the proofs read>
```

`case.txt` names every account and program; `accounts/<address>.bin` holds
each account's data. `absent` is an address asked for at the slot and not
on chain. A program is named by the SHA-256 of its executable. `read-as`
is written by hand after a recording, where the chain had a switch of the
pool's off (a breaker) and the proofs need it on: the file keeps the
chain's byte, and the proofs read the other. Every case
also runs the token programs the chain had at its slot:

| Program | Deployed at slot | SHA-256 of the executable |
|---|---|---|
| The token program | 419,472,000 | `8190d3f7ceb6cb7a7a8d8924bff89f9f611e15ce1f806f2b6237f3311a98f697` |
| Token-2022 | 460,497,271 | `3dde54d202caa2d10514fd58a154df5f26f07643f9f5fd0402ff08084f0cb954` |
| The associated token program | | `6804554e69fd3a58caa191dc4a58f4c67223d30ca28ab8987f39fc18d2f7374d` |
| The memo program | | `f520eaf096361abbb9639ea4dc3e5388a87b9330e121f476607b87c46ef67954` |

### Recording one

```
DAD_CONFORMANCE_RPC=<node URL> cargo run --bin record -- <venue> <pool, or the mint of a curve> <case name> [<address>...]
```

The module opens the pool, quotes both ways over a ladder of amounts and
builds a leg for each quote and each of the bench's wallets. Every account
it asks for or names is read from the chain until one request (one slot)
answers for all of them, at most a hundred addresses. A program deployed
after that slot refuses the case. Extra addresses after the case name are
read at the same slot (for example the pool a complete curve migrated
into). A case is written beside the old one and swapped in only when
complete, and holds only what is public on chain. The node URL is read from
the environment, never the command line.

The four Raydium CLMM cases account for the token accounts of the bench's
first wallet only; recorded again, they would cover all eight.

### The proof of a new build

```
DAD_CONFORMANCE_RPC=<node URL> cargo run --release --bin prove
cargo run --release --bin prove -- <program> <sha256> <slot of its deploy>
```

When a venue deploys a build no module lists, `prove` runs the same trades
on the old and new builds from the same state, on every recorded case and
on cases recorded again on the new build, plus each module's own proofs,
and compares the runtime's answer, every account the transaction names and
the events. It answers `equivalent`, with the lines that accept the build,
or `differs`, with the first trades that differ (see
[when a program upgrades](../docs/upgrade.md)). Two variables serve it:
`DAD_CONFORMANCE_UPGRADE=<program>=<sha256>` runs that build in place of the
one a case names, and `DAD_CONFORMANCE_TRANSCRIPT=<file>` writes every
transaction the bench sends, one per line.

## What the bench is, and is not

- The SVM is [LiteSVM](https://github.com/LiteSVM/litesvm) 0.16, with the
  features that release takes for mainnet. It is not a validator: it checks
  no signature and no recent blockhash.
- The bench links the modules as they ship, at the same versions as the main
  workspace; it enables extra features of some dependencies, which the gate
  counts.
- The clock moves by the seconds a proof says; no proof depends on the slot.
- Of the chain's own accounts only the clock and rent come from a case. The
  bench has the runtime's built-in programs and the programs a case names:
  the token programs are the builds the chain had at the case's slot.
- Transactions are handed to the runtime as `dad-tx` writes them, version 0
  with no lookup table, whatever their length.
- Loaded bytes are not proved here (see `simulate` above); only that each
  program's image is as long on chain as declared.

## Orca V1

| Case | Slot | State |
|---|---:|---|
| `orca-v1-sol-usdc` | 483,922,113 | Wrapped SOL against USDC |
| `orca-v1-usdc-usdt` | 483,922,177 | Two classic SPL stablecoins, no SOL |
| `orca-v1-thin` | 483,922,235 | 4,793 lamports of wrapped SOL against 273 USDC atoms |
| `orca-v1-empty` | 483,922,289 | Both vaults empty |

The immutable program `DjVE6JNiYqPL2QXyCUUh8rNjHrbz9hXHNYt99MQ59qw1` is
loaded from its mainnet executable (`4f316b5d1eb435105dc8166e77e9dc44569e9a30ed0d8ec8636f6a14e74b2739`). It pays 28 exact-input quotes to the atom both ways, refuses 28 other
ladder points, and takes less than the input ceiling on 17 of the fills.
The minimum one atom above a quote reverts. A recipient or payer other
than the trader works in both directions. The largest measured swap
burns 16,975 CU (21,000 declared). No output is pinned.


## Classic AMM quote proofs

The tests send swaps to the recorded mainnet builds in LiteSVM, in both
mint directions. Amounts are compared in atoms, not basis points.

| Test | Exact fills | Refused by both | Unsupported ladder points |
|---|---:|---:|---:|
| `token_swap` | 44 | 26 | 14 |
| `orca_v1` | 28 | 28 | 0 |
| `orca_v2` | 66 | 32 | 0 |
| `penguin` | 28 | 28 | 0 |
| `saros` | 41 | 15 | 14 |
| `dexlab` | 86 | 40 | 0 |
| `stepn` | 43 | 13 | 0 |
| `bonkswap` | 37 | 19 | 0 |
| `guacswap` | 34 | 8 | 0 |
| `crema` | 208 | 80 | 0 |
| `aldrin` | 44 | 26 | 0 |
| `scale_amm` | 74 | 4 | 0 |

Orca V2 covers its deployed stable curve as well as constant product.
Other SPL Token Swap curves, including constant price and offset, are
not quoted.
Each case's `case.txt` names its pool, slot and executable build.

## Crema

Five pools with liquidity and one without; one of them has only dust at
its price before a gap. The recorded build runs 101
exact-input and 107 exact-output swaps to the atom, up to 57 turns, and
refuses 80. A limit one atom past the quote is rejected. The program pays
only its signer. A swap of one turn burns up to 103,372 CU, one of 57
791,137; a leg declares 125,000 and 16,000 a turn past the first.

## Aldrin

Five pools of the first program, one of a coin of huge supply and one
empty. The recorded build pays 44 exact-input swaps to the atom and
refuses 26; on 25 it takes less than the input, as quoted. It pays only
its signer. A swap burns 39,317-53,671 CU.

## Scale AMM

Five pools: against SOL, of a Token-2022 coin, of a coin in the platform's
own, one never sold and one whose fee account is not there, which the
module says is `inactive` and the program fails. The recorded build pays
38 exact-input swaps to the atom, and 36 more on pools given from none to
the five fee accounts one has room for. It pays only its signer. A swap
burns 37,675-58,549 CU, 4,685 more for each fee account past the first.

## Omnipair

Seven mainnet pairs exercise empty debt, one and two borrowed reserves,
fixed and growing rates, two stablecoins, and a shallow reserve. The
recorded build pays 70 exact-input swaps to the atom and refuses 28.
A minimum one atom above a quote is rejected. The clock test measures
180 exact fills and 16 matched refusals, from one slot ahead to two
years. The separate rate-model grid measures 616 exact fills and 344
matched refusals, including interest that would overflow an amount.
The recorded swaps burn 81,008–86,865 CU, and the time and interest grid
burns up to 91,977 CU; a leg declares 100,000.
