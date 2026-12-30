# Building a route

A search serves a route: its steps, each a swap on one pool at the amounts
the pool's module priced. `dad-assembler` writes that route as the
instructions of one unsigned transaction, and as its bytes where a
blockhash is given (`dad_assembler::build`). It reads the pool states it is
handed and the facts of the wallet it is told, never the chain; it never
signs and never sends.

This page says what a built transaction is made of and why. The types are
documented in the crate.

## Two forms

| Form | When | What is sent |
|---|---|---|
| Through the `swap` program | every route of two to four steps, and a single step whose venue has a live row in the deploy's config | the program's one instruction, which calls each venue in turn and holds what the wallet gives and receives |
| A step alone | a single step whose venue has no row in the deploy's config | the venue's own instruction, with what a route has around it |
| A split | two to four routes a search served together, exact in | one of the program's instructions a route, each fed its share |

The `swap` program knows no venue. A step may invoke a program only through
its row in the config of the deploy the build is told to use, and the row
says where the venue's instruction carries a real minimum. The program is
multi-deploy: anyone can deploy the same build at an address of their own,
with a config of their own, and the build reads the config of the deploy
it is given. A venue with no row in that config is served on single steps
only, as its own instruction; a route of several steps through it is
declined (`venue_not_allowed`), and so is a route through a row its
program refuses (a row that holds funds between calls).

A step sent alone has no program to hold it. The floor is the leg's own
minimum and the ceiling of an exact-out the leg's own maximum, both in the
venue's instruction. An exact-out on a venue that does not pin its output is
its exact-in leg fed the most the wallet accepted, its minimum the output
asked, and it spends that most (`spendsThreshold`). It takes no integrator
fee, which only the program takes: a fee asked there is declined
(`platform_fee`). The trader and the payer may be two wallets, and both
sign. Through the program, the payer is the only signer, and the trader
must be the payer.

## A venue that does not serve the wallet

A venue may refuse a wallet, or price it apart from its quote: its module
declines the leg `trader`. What the router does then depends on the plan:

- **a pair** is quoted and built once more, for the same wallet and under
  the same venues, limits and flags, with that venue left out of every
  step. The answer is that route's, its `quoteId` and its amounts too. One
  second try at most: where it gives no route, the first decline is the
  answer;
- **a quote sent back, or a ticket**, is declined and never changed.

The decline is 409 and names the venue by its label, which `excludeDex`
takes:

```json
{"error":"declined","reason":"venue_unavailable","quoteId":"5f3c2a1000000010","code":"venue_unavailable","venue":"Kit Vaults"}
```

### Where the venue's word on the wallet is not known

Some venues can only say whether they serve a wallet from an account of
that wallet's: its module names it (`Pool::trader_needs`). The build reads
each in its one call to the node, whatever `userAccounts` says of it and
with `build.read_wallet` off too. An account that is there and one that is
not on chain are both answers, and the module judges them: the leg is
built, or declined `trader` as above.

A read that failed, came late, lacks the account, or is of a slot more
than 8 behind the head is no answer, and no leg of that pool is built on
it:

- **a pair** is quoted and built once more without the venue, as above. It
  is the same one second try: a build is never made a third time;
- **a quote sent back, or a ticket**, is declined and never changed.

The decline is 503, apart from the venue's own refusal: the same request
may pass once the node answers. It names the venue, and neither the wallet
nor the account:

```json
{"error":"declined","reason":"trader_unread","quoteId":"5f3c2a1000000011","code":"trader_unread","venue":"Kit Vaults"}
```

A build is held to `request.build_ms` as ever. Where a venue of its route
must know an account, the call waits half the time left at most, so that
the second try, or the answer, has the rest.

No other decline is tried again. Where the second try gives no route the
first decline is the answer, unless the second failed with a 5xx, which is
said as it is (a second venue that could not be judged is one), or found
that the recipient the request names is not a wallet, 400 `bad_recipient`.

### The `quoteId` of the two declines

On `/swap` and `/swap-instructions`, both declines of a quote sent back or
a ticket carry that quote's `quoteId`, as the 200 of its build does: a
client that checks the id of its quote checks it the same way on all three.
It is written in the router's own form, sixteen lower-case hexadecimal
digits.

A pair, a `quoteResponse` with no `quoteId` or with one that does not read,
and every other refusal have the request's own id, or none where they had
none (a body that is not read). The log's `request` line keeps the
request's own on the two declines too. The id is a name for a quote and
proves nothing about who asks.

## The order of a transaction

1. **The compute budget**, in a version 0 message only: a version 1
   message says its limits in its header.
2. **The tip**, only where the request asks for one. It goes before the
   route because a guarded `swap` instruction refuses a later write to
   the payer (see below).
3. **The token accounts the legs need**, each once, created by the
   associated token program's idempotent instruction: leg by leg, the
   account the leg takes from, then the one it pays into (the trader's,
   or the recipient's on the last leg); any other of the trader's or the
   recipient's a leg names; the fee's account; every other account a leg
   names. An account the request knows to exist gets no instruction.
4. **What a venue asks run first**, each once: an account it keeps for each
   trader, a rent it takes paid ahead.
5. **The wrap**: where the route starts from wrapped SOL and the request
   asks for it (`wrapAndUnwrapSol`), the seed moved from the trader's
   lamports into its wrapped account, and synced.
6. **The swap**: the `swap` program's instruction, or the venue's own;
   a split's, one a route, the first route's first.
7. **The closes**: the output's wrapped SOL closed to the trader where the
   trader receives it; the input's wrapped account closed; an account in
   the middle of the route closed where this request read it absent.

## The `swap` instruction

Its accounts by index: `[0]` the payer, its one signer and writable; `[1]`
the deploy's config, read only; then every account the legs name, once, in
the order they name them; the mints the program checks; the fee's account;
the Instructions sysvar where the instruction is guarded. At most 64.

**The guard.** Unless the deploy's config turns it off, the program reads
the instructions after its own and refuses one that writes an account of
the wallet, but another `swap` instruction of the same deploy and a close
of the wallet's token account to the payer. The router asks for the guard
on every such deploy (its flag and the sysvar), so a build that does not
read the config's switch holds the instruction to it too, and puts the
tip before the route. Its compute counts the guard's reading of each
instruction after it.

**The steps**, one a leg, each the venue's instruction as its module built
it, at its row's slot:

- the running input written where the leg says
  (`Leg::amount_in_at`): what the step before delivered, or the seed,
  XORed with `Leg::amount_in_mask` where the venue reads its amount
  masked (the patch carries the mask, 8 bytes more in the step);
- the leg's floor written over the venue's own minimum only where the
  chain's row admits a minimum at that place in those bytes; elsewhere the
  leg's defence is the rate;
- each patch's expected value read back from the bytes the module wrote;
- the rate, the quote's own, on a pinned first leg too; on a native output
  net of the rent the venue's call takes from the payer inside the swap
  (`Leg::rent_in_swap`), and of nothing the leg's `before` paid ahead.
  Such a leg is the route's last or none: it delivers the leg after it
  that rent less than its step, which the steps after it were priced on,
  and the route would end under its floor (`unbuildable`);
- between two legs that do not chain, the program's own unwrap or wrap of
  the payer's wrapped SOL.

**The claims**: the program reads, before and after, every account of the
wallet the instruction writes, and holds each change to a box.

| Account | Box | Checks |
|---|---|---|
| The source | exact-in `[-A, -A]`, or `[-A, 0]` where the first leg may leave some of its input (`Pool::keeps_input`); exact-out `[-M, 0]` | its associated account of the input mint, or the payer's lamports on a native leg |
| The destination | `[R, +∞)` | the recipient's associated account of the output mint, held to the recipient's wallet where it is another; the payer's lamports on a native leg, never another wallet's |
| A route back to its own mint | `[R − A, +∞)`, that returns an atom | one account for both ends |
| The payer, where no end is native | `[-allowance, +∞)` | the rent the venues may take in their calls, at most 0.1 SOL: the legs' `Leg::rent_in_swap`, never what a leg's `before` paid ahead, which the program does not see |
| Each account in the middle | `[0, +∞)` | `FRESH` where the request read it absent |

`A` is the seed, `M` the most the wallet accepted, `R` the floor: exact-in
the quote's output lowered by the slippage, exact-out the output asked.
Where an end is the payer's own lamports, its box carries the allowance
too, the payer having one change of lamports: the floor lowered by it, the
source's box widened by it; and by nothing a leg paid ahead.
For an exact-in cycle asked with `minProfit`, `R` is the larger of that
slippage floor and `inAmount + minProfit`. The profit is in atoms of the
cycle's mint; `0` asks for a cycle that cannot lose. Without it the
floor is the slippage's alone, and a cycle a client splices is built as
it is sent. If the quote cannot reach the floor it answers `no_cycle`. Send the quote back with its `minProfit` or use its signed
ticket, or name `minProfit` in a build of the pair (`/swap-instructions`
with the pair's fields, or `/quote` with `userPublicKey`); a build's
slippage override cannot lower the profit floor.

**Written for a caller's own transaction.** A caller that builds the
transaction around the instruction itself (its own token accounts, wrap,
checks and tip, legs its own code or a module built) has it written by
`dad_assembler::encode_swap`, with the code the build writes its own with:
the same table, steps, patches, rates and claims, from the deploy's config
as the program reads it (`SwapConfig`, which also says whether the program
is paused, its rows, its ceilings of fee and slack and the Token-2022
extensions it refuses at an end). It is handed each leg's instruction, the
place of its input, the accounts it takes from and pays into, the amounts
it was priced at and the rent its call takes from the payer
(`SwapLeg`, or `SwapLeg::of` a module's `Leg`), the route's ends, what it
spends (exactly, or at most), its floor, slippage, fee and the accounts in
its middle (`SwapRoute`), and declines what the build declines, with the
same words. A caller that encodes on a hot path hands it its memory of
the associated accounts derived (`encode_swap_in`, with a
`dad_token::pda::Atas` it keeps), and the accounts of a mint seen before
are not derived again.

## The size of a cycle

A cycle asked with `maxAmount` names a range of sizes, from `amount` to
`maxAmount`, instead of one: the router answers the input in the range
that pays most (`inAmount`). A cycle's profit is concave in its size, as
each pool's output is concave in its input, so a golden section finds its
top: the pair's pools are read once, at the least size, then at most 32
sizes are quoted from memory until the range left is within a
ten-thousandth of the size, and the size that paid most is quoted and
answered as any quote is, its threshold, `minProfit` floor and ticket of
that size. A build of the pair (or `/quote` with its wallet) builds that
size.

## A quote and its build in one call

`/quote` that names its wallet (`userPublicKey`, alias `wallet`) is
answered with its build: the request is read as `/quote` reads it and as
a `/swap-instructions` build of the pair, with the build's fields
(`serialize`, the priority fee, the tip, `userAccounts`, ...). The pair is
quoted once, as a build's quote is (it waits for what its coins miss),
and that quote's route is built; the answer is the quote as `/quote`
writes it, with what `/swap-instructions` answers for it in `build`:
the same id, amounts, threshold and pools, priced and built on one state.
A `quoteResponse` or `routeTicket` in such a request is not read; a
`platformFeeBps` is the build's `feeBps` and needs `feeAccount`. The
request is held to `request.build_ms`. The
cycle's destination or net claim does not subtract an allowance for
rent paid within `swap`. The floor does not cover transaction fees or
other instructions outside `swap`.

The slippage is one budget the steps share. The integrator's fee is the
program's to take: on the input it leaves the deposit before the first
step; on the output it is taken from what the wallet receives, never from
another wallet's account; an exact-out takes it on the input. A fee past
the deploy's ceiling, or to a wallet other than its fee authority where
the config pins it, is declined. The encoder parses its own bytes back and
runs the program's static checks before they leave: what comes out is an
instruction the program takes, or a decline with the name of the
program's error.

## Several wallets' swaps in one bundle

A bundle that sends several wallets' swaps of one pair runs them in turn:
the second on the pools the first left, and so on. Each built from a
quote of the pools as they are held would be priced too high, and so
would its floor: the later in the bundle, the more of its slippage it
spends on the swaps before it. `/quote` with `next`, the amounts of the
swaps that follow the quote's own, in their order, answers a quote for
each of them in `next`: the route the first swap is served, priced again
for each amount on the pools as the swaps before it leave them
(`Pool::quote_after`), and held to the guard as a route sent back is. Each
is the `quoteResponse` its own wallet's build is sent, so that its floor
is the one of its place.

One route serves them all (no split), exact in, at most 31 swaps after
the first, and only through pools whose module says the pool a swap
leaves (a launch curve's, today): any other route is `unsupported`. A
quote that builds (`userPublicKey`) and a stream's quote price one swap.
The prices hold for the bundle's order, with no other trade between its
swaps.

## An exact-out route

Amounts flow forward only. One step on a venue that pins its output on
that side is the venue's pinned instruction, sent as written. A route of
several steps pins its first step, to what the second needs and a margin
of half the slippage, at most 25 basis points, where the first venue pins
that side, the deposit has 16 atoms of room under its cap, no mint is
crossed twice and no mint withholds a transfer fee (the first three are
`dad_tx::exact_out`'s, the last two the build's); the steps after it swap
exactly what it delivered.
Otherwise every leg is exact-in, fed with the most the wallet accepted,
which it spends.

The head is chosen once, before a leg is built, by one rule:
`dad_tx::exact_out::ExactOutRoute::head`, the margin and the headroom and
the two conditions (no mint crossed twice, no mint that withholds), which
the search ranks exact-out routes by what each spends with. The build reads
whether a mint withholds from what each step holds of its mints, as the
search reads it from its market: a route the search serves spends as it is
built, and says so (`spendsThreshold`) where it is the chain fed with the
cap. A test asks the search on the kit's venues and builds what it serves:
a pinned head, a coin that withholds at either end, a first pool that pins
nothing, a pinned head before a walking pool. A pinned head that does not
build is declined with its own label: it is never built again as the chain
fed with the cap, which would spend more than the route was served at.

## Several routes in one transaction

A search serves a split where two to four routes pay more than one: exact
in, no cycle, each route priced on its share on the state before the
transaction. The build takes it so:

- exact in only (`exact_out_shape`);
- an integrator's fee route by route: the program takes it for each
  instruction, on its deposit or its output, rounded down, into the one
  fee account. A quote that priced the fee on the input gave each route
  the least deposit that leaves its first step its input; the routes'
  deposits must add up to the quote's input (`platform_fee`);
- every route from the input to the output, and no leg on native SOL
  (`wire`): such a leg moves the payer's own lamports, which every
  instruction would measure;
- **no account one route writes that another names**, but the payer, the
  token accounts its legs take from and pay into, and the fee account
  (`shared_account`, with the account): a later route runs after an
  earlier one and was priced on the state before it. Two pools that are
  two accounts and write one vault are declined with the vault. The
  account another recipient is paid into is not the payer's, and a split
  to another wallet is declined with it, as before.

Around the instructions, once each: the token accounts the routes need,
the first route's first; one wrap of all deposits; the closes. Each
instruction is the one its route alone would be, held to its own floor;
the transaction's floor is their sum. The compute counts the legs of all,
each instruction's own compute and every creation once.

## Candidates priced when the transaction runs (`JIT`)

A split's routes are priced on the state the search read. Between the
quote and the slot the transaction lands in, other swaps move those
pools: the busier the pool, the more often (launch pools, a coin's pools
under a buying wave, the pairs arbitrage crosses). A `JIT` group lets the
program price the candidates again when it runs and share the input as
the pools stand then (SPEC §4.6.1): the trader gets the better pool of
that slot, and the minimum is the one the quote set, held on chain as
for any route.

**Which pools can be candidates.** A module answers `Pool::jit` with
where the program reads its two reserves and its two fees, for a pool
whose swap the program's kernel prices to the atom: today kernel 1, a
constant product with a fee on the input and one on the output, which
the constant-product AMMs answer (one where both mints are of the token
program, one whose fee is in whole parts per million). Each answer is held in
`conformance/tests/route_jit.rs` to pay, on the venue's own program, what
the module quotes for the share the program gave it. A venue whose math
is not one of the program's kernels is never a candidate; the next
kernels, each a redeploy:

| Kernel | Venues | Read when the transaction runs | Program cost a candidate |
|---|---|---|---|
| 1, constant product | the constant-product AMMs | vault amounts less the fees the pool owes | about 4,400 units (`pred_jit` 4,500) |
| 2, curve with its venue's fee | the launch curves (a Pump.fun curve for a sale only: it takes a buy's spend only whole, which a candidate's share rarely is), and the constant-product AMM whose fee is a tier (the tier at the quote) | vaults and virtual reserves, and what the venue can still take and pay | about 4,400 units (`pred_jit`) |
| 3, one turn of concentrated liquidity | the concentrated-liquidity pools with no adaptive or dynamic fee, classic-token mints | `√P` and `L`; the range the quote held, in a literal | about 5,800 units (`pred_jit_cl` 20,000) |
| 3, position form | the AMM of positions on one position, with tracked amounts, a fee that stands (no dynamic fee, no schedule by price or size, the same a day later), classic-token mints | `√P`, `L`, what the pool tracks of the output; its range | as kernel 3 |
| none | bins, that AMM's compounding pools, prop AMMs, order books | | a fixed route |

Where a group is not all constant products, the program shares it by
sixteenths (`dad_wire::jit::split_fine`), and each of its candidates costs
`CU_MODEL.jit_quotes(n)` more quotes on top of the table's figure
(`jit_quote` 300 units for a constant product or a curve, `jit_quote_cl`
6,500 for a walk of up to three turns or a position, `jit_quote_bins`
18,000 for eight bins): a group of four with three concentrated
candidates burnt 690,000 to 800,000 units on live states. The router folds only where the program's
own pricing of the group, as the build the deploy runs shares it
(`dad_assembler::jit::worth_folding`), pays at least the split's quote.
The group carries the split's own shares; when it runs, the program runs
them, each leg held to its route's minimum as the split's, wherever its
own sharing pays no more or its kernels cannot price both: the group lands
where its split lands and pays what it pays or more. A
route whose step does not patch its venue's minimum (the config's row
admits no `HOP_MIN_OUT`) is no
candidate: the program would give it a share with the minimum its route
was built with, and the venue refuses a share under the route's amount.
A group holding a pair of liquidity bins (kernel 4) is folded only where
`build.jit_bins` is `on` (the default). And a group is folded only where
what the program prices it at past the split's quote covers what its
compute past the split's costs at the transaction's price a unit
(`dad_assembler::jit::compute_cost_out`; nothing more where the priority
is a total), in output atoms where one side is wrapped SOL.

A concentrated pool's range: toward the swap's move, as far as the
module's own quote walks in one turn; the other way, the next tick of the
spacing. A pool whose price left that range by the landing, or a share
that would cross a tick, is priced at nothing and left to the others. A
fee tier the venue crosses between the quote and the landing is not seen
(the venue's minimum and the route's claims still hold).

**How a group is built.** The search serves its split as usual; where
its routes are one step each on the same two accounts and every pool
answers `Pool::jit`, `dad_assembler::jit::fold` makes the split's
instructions one: the routes' steps as candidates, their accounts named
once, each claim the sum of the split's claims on its account, the group
at the split's quoted rate. The transaction names the same accounts as
the split, so it loads the same bytes and fits where the split fits (a
lookup table, version 0 or 1, as any route of that many accounts); it
calls the program once instead of once a route, which pays for the
kernel's reads.

**When the router folds.** The router's `build.jit_routing` setting is
`off` by default: no build folds, whatever a request says, until the
deploy runs a build with `JIT`. Where it is `auto` or `on`, a request's
`jitRouting` (`auto`, `on` or `off`) chooses, the setting being the
default: `auto` folds a built split whose routes are one step each on
pools that answer `Pool::jit` (every candidate may take a share), and
builds the routes as they are otherwise; `on` folds such a split or
refuses the build (400); `off` never folds. A group names the same
accounts as the split, and costs the kernels' units for every candidate
on top of one call of the program instead of several.

## Budgets

- **Compute**: what each leg declares (a walking leg from the turns its
  quote walked; in an exact-out route built as the chain, which feeds its
  legs up to twice their quote, from the turns each walks fed that, its
  pool asked again, and declined where the pool does not price it there),
  each `swap` instruction's own compute (the program's
  model on the instruction as written, and a reserve), and every creation
  of a token account by what it will meet, made where the request read
  the address empty and at the most a creation burns otherwise; a fifth
  over the sum (`dad_tx::budget::compute_limit`). Past 1,400,000 the route
  is declined (`compute_budget`), and a search that asks first does not
  serve it.
- **Loaded bytes**: every key once, a program at its whole image, the
  deploy's program data at its length, the config at its exact length,
  1 KiB an account whose length is not held, 64 KiB over the sum. A
  program the guard follows (`docs/upgrade.md`) counts at the larger of
  the image its module or `dad-tx` declares and the length of the
  account its code is in, as the guard read it for the build it runs, in
  the same load of the guard's verdicts the build checks its venues in:
  a program deployed again in a longer account loads all of it.
- **The message**: its keys and signers counted once each, its bytes by
  the format's own layout (`Counted::wire_bytes`, held equal to the bytes
  written on every case of the shape's corpus); a route past 64 keys, 64
  instructions, 12 signers or its version's bytes is declined
  (`wire_limit`) before a byte is written.
- **The priority fee**: a total as the client wrote it, or a price a unit
  on the limit the build declares, rounded up.

A thread keeps one `BuildScratch` for every build it runs: the message is
compiled in its buffers, and the wallets' addresses it derived are
remembered there: their associated token accounts, and what a program
keeps of a wallet at an address of its own, a trader's volume account
(`dad_token::pda::of_wallet`). The memory has 16,384 places in pairs,
each key in the pair its bytes point to: a key asked is the fresher of
its pair, and a new one takes the place of the less fresh, so that a key
asked again before two others of its pair is never forgotten. Nothing is
refused, and a key forgotten is derived again when it is asked. The
memory is lent to the legs the thread builds
(`dad_token::pda::Atas::lent`), so that a build derives each of its
wallet's addresses once however many legs name it, a build for a wallet
its thread built for derives none of those it still remembers, and a
shape, whose wallets are made up and always the same, derives a mint's
accounts once a thread, and again only after two other keys of their
pair were asked. What it remembers is what a derivation gives, never a
fact of the wallet. The places are made at the first account remembered,
130 bytes each, 2,129,920 bytes a thread
(`dad_token::pda::Atas::BYTES`); a router charges them to its ledger as
it starts, for every thread that may answer: the fixed part
`addresses.threads` ([the metrics](metrics.md#the-memory)).

**What a build costs**, on the kit's pools (`perf/src/router/build.rs`,
held by `perf/tests/router_build.rs`): its own part, its legs left out, is
within 25, 40 and 55 µs for one, two and three steps (about 5, 8.5 and
12 µs, release); with its legs, 26, 50 and 82 µs, nearly all of it each
leg's derivation of the wallet's accounts, which a leg handed the
addresses its caller remembers will not make. One step allocates 26
times, two 38, three 52, held exactly so that they cannot grow: of one
step's, the leg's 5 and the wire's 11 (the `swap` instruction's builder,
and its bytes parsed back and rebuilt to be checked) are a floor of 16
while the wire's encoder checks itself so.

## Rent

What the transaction deposits: the rent of every token account it
creates, at its mint's account length (`dad_tx::cost::rent`), and each
leg's own (`Leg::payer_rent`); what comes back: what its own closes return
of accounts it created. The number is exact only where every creation's
state was read in this request and every mint's account length is known:
an account not known is counted as created, the most it can be, and a
Token-2022 mint not held at the least such an account is. A leg's own rent
is its module's number, exact where its module holds what decides it.

## What a route costs before it is built

A search asks every route it serves what it would cost
(`dad_assembler::shape`, through `Buildable`), and serves none the build
would decline. The answer is the build of the route for made-up wallets
with nothing known of their accounts, by the same code, with no bytes
written: the keys, the compute, the loaded bytes, the length on the wire
and, exact-out, the route the spend is read off. It counts what a request
may add at the most (every creation, a priority fee, the fee, the tip,
another recipient where asked) and keeps the keys a client reserves. A
leg the caller keeps for the made-up wallets (`LegShape`) is read in place
of building it.

The shape counts every creation at the most a creation burns, as for a
wallet nothing is known of, and every account in the middle of a route
closed after it, as for a wallet whose accounts were read absent. A
wallet's build is within it on keys, bytes on the wire, loaded bytes and
instructions: one whose accounts are there creates fewer and closes none
of them, one read absent creates and closes what the shape does. Its
compute is within the shape's but for the bumps of the accounts it
creates, which the compute of a creation goes by (1,500 units an address
tried). On 2,304 cases of the kit's venues (twelve route sets with splits
among them, both modes, the fee on either side, a tip, another recipient,
with and without the wrap, both versions, two deploys) the shape agrees
with the build for the made-up wallets knowing nothing on keys, compute,
loaded bytes and spend, and with the one reading their accounts absent
on its bytes on the wire, or both decline with one word; and a wallet
whose middles are read absent never builds past its shape.

## No lookup tables

A version 1 message carries 64 keys, 64 instructions and 4,096 bytes
inline, and every route this build serves fits it: a route past any of the
three is declined (`wire_limit`), and the search keeps room for the keys a
build adds (two for a fee, one for a tip, one for another recipient, and
the client's own). There is no lookup table to publish, and none to make:
a client that adds instructions of its own asks the search to keep their
keys (`reserveKeys`).

## The blockhash and the chain's price

A build takes both from what the router holds, and never asks the node
for either on its path: a build told the wallet's accounts
(`userAccounts`) that asks for its bytes makes no call to the node, once
the router holds its coins (a pair's quote fetches a coin it never saw
on its own path), unless it pays another recipient, whose account it
reads (below), or crosses a venue that must know an account of the
trader's (above).

- **The blockhash** is the newest the router holds: each block's, as the
  feed's block meta brings it, or, where the feed brings none (or none for
  2 s), the node's latest, asked every 2 s off any request at `processed`.
  It is served only while at least 100 of its 150 blocks of life are
  left, counted in blocks: a block for each slot passed, so a skipped slot
  never lends it life. The slots passed are the more of two counts: those
  the head moved since the hash was taken (from the hash's own slot, or
  from the head then where a node ahead of the feed gave a later one), and
  those in the time since it was taken, 50 in 20 s. A head that stops,
  with the feed and the node silent together, never keeps a hash past
  20 s. A hash whose slot the feed says is dead is dropped, and a block of
  the same height at a later slot replaces the one held. With none
  served, a route that builds is answered 503 `blockhash_unavailable`,
  after its own refusals, if any.
- **A priority fee the request delegates** (`prioritizationFeeLamports:
  "auto"`, or a most in lamports) is a price a unit, read every 20 s off
  any request. Where the node offers each block's prices
  (`getBlockStats`, the `block_stats` ability): of the newest 150 blocks,
  the middle one's 90th percentile of what its non-vote transactions paid
  a unit, the price that is ahead of nine in ten of a typical block's
  transactions. Elsewhere, or where that read has no answer: the 75th
  percentile of the chain's recent prioritization fees on three of its
  most written accounts (two pools of the most traded pair, a launch
  venue's global account), the zeros of the window kept. Those fees are
  each slot's least, and a price there is mostly the floor. Either at
  least 10,000 micro-lamports and at most 1,000,000, said `chain`,
  `floor` or `ceiling`. A price read more than 300 s ago, or
  none read, is the floor, said `floor`. A number the request writes wins,
  said `client`, and a zero written stays zero: no priority fee, said
  `none`.

## What the wallet is known to hold

From this request alone: what the client said, or what was read for it.
An account known to exist is not created; one read absent is created, its
claim says it starts empty, and in the middle of a route it is closed
after; one not known is created idempotently, never closed, and its
creation is declared at the most it burns. Nothing is remembered from one
request to the next: a fact kept across requests would make a close revert
or a creation go missing for a wallet that trades again within seconds.

**Another recipient is a wallet.** `destinationTokenAccount` names the
wallet the output goes to, paid into its associated account of the output
mint. Where it is not the trader, its own account is read, in the wallet's
one call, or alone where nothing else of the wallet is read. An account of
a token program that is not a multisig (a token account, a mint) is
refused, 400 `bad_recipient`: the output would land in an associated
account it owns, out of the wallet's reach. Where that read fails or comes
late, the build is refused 503 `rpc` rather than paid blind.

Where that call did not answer an account a venue of the route must know
either, the decline is that venue's, `trader_unread` ([above](#where-the-venues-word-on-the-wallet-is-not-known)):
a pair then has its one second try, which reads the recipient itself. It
builds only where the recipient is found a wallet. Not read there either,
the answer is 503 `rpc`; found a token account, 400 `bad_recipient`.

## Proved on the programs

The bench (`conformance/tests/route.rs`, its page says more) loads the
`swap` program's own executable, the build mainnet runs, with a config
written from the modules' own rows, and the venues' programs on recorded
pools. Routes of one and two steps, exact-in with no slippage, and an
exact-out of two steps with its first leg pinned, at 50 basis points (a
pin needs a margin), are built and run as built: each pays
its quote to the atom, burns under the compute it declares, the `swap`
instruction itself under what is declared for it (`envelope_units`), and
closes what it made; a quote one atom over what the venues pay is refused
by the program. A step whose venue has no row runs alone. A split of SOL
to USDC, on a pool of bins and on a constant-product pool, runs as two
`swap` instructions and pays both quotes together to the atom; its second
route asked one atom more is refused at that instruction's floor. A
walking leg fed past its quote's turns runs on the limit's margin only a
few bins far (one quoted, seven fed, on the pool of bins; eight run out of
compute), and an exact-out chain fed twice its quote, declared from what
it walks fed that, runs where declared from its quote it would not.

## Choices a build makes

- A single step on a venue with no row in the deploy's config is sent as
  the venue's own instruction alone.
- An account the request knows to exist is not created. The creations go
  leg by leg, the account the leg takes from, then the one it pays into.
- An account in the middle of a route that the next leg may leave dust in
  (`Kept::Dust`) closes over it where it is wrapped SOL. In another mint
  the route is declined unless the request knows the account exists: one
  made for the route would stay open, and its rent is more than the dust
  is worth. The search asks the same without a wallet, so it serves no such
  route.
- An account in the middle of a route, read absent in the request, is
  closed after the route on a mint of the token program also where the
  mint's bytes are not held: such a mint carries no extension and keeps
  nothing withheld, and the close returns the rent. On any other mint it
  is closed only where the mint's bytes are held and carry no transfer
  fee config; one that carries any, a fee of nothing included, keeps its
  account open.
- The compute limit is counted from the legs' own numbers, the program's
  model and each creation, not from one model of the whole route.
- A pinned exact-out head that does not build is declined, not replaced in
  silence by the chain fed with the cap.
- A Token-2022 mint whose bytes do not read stops the route; one not held
  is let through.
- A partial fill (a buy past what a curve still sells) is not built: the
  module contract has no word for a leg that may take less than it is
  given.
- In an exact-out route built as the chain, a walking leg is declared
  from the turns it walks fed the cap, its pool asked again: declared
  from its quote's, a leg fed twice its quote can walk past the limit's
  margin (proved on a recorded pool of bins).
- A blockhash is served while 100 blocks of its life are left, counted
  in blocks by the head and by the time since it was taken, 20 s at most.
- What a route costs is the build's own count for made-up wallets, keys,
  compute, loaded bytes and wire bytes, the fee, the tip and another
  recipient counted where asked.
