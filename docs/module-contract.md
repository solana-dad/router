# The module contract

One protocol is one module: one crate in one folder, and the only place the
protocol is named. Nothing outside a module matches on a venue, so a new
protocol is a new folder and a line in the list a binary registers.

This page is the swap half of a module, the crate `dad-venue`
(`crates/venue`): what a module declares, what it answers, and what the code
around it may rely on. The types are documented in the crate; this page says
how they fit together.

## The rules

| Rule | What it means |
|---|---|
| Pure | No network, files, clock, threads, async or global state. The chain comes in through `Accounts`, the time through `Clock`. |
| Never a guess | An account the caller does not hold is answered with its address (`Refusal::NotHeld`), never with a default. A number is what the program pays on the state held, or there is no number. |
| The trader's boundary | Every amount is what leaves or reaches the trader's accounts, Token-2022 transfer fees included. |
| Check the owner | A pool is opened only from an account its venue's program owns (`Accounts::owned`). |
| No panic | On any input. Integer arithmetic is checked. `#![forbid(unsafe_code)]`. |
| Registered by the binary | Explicitly, in a `Registry`. Nothing registers itself. |

## What a module declares: `Info`

A `static Info`, read without touching the chain.

| Field | What it says |
|---|---|
| `id` | The venue's number, stable for ever: the `venue_id` of its row on chain. `0..=12` the first public modules, `13..=127` modules outside this repository, `128..` public modules added later. |
| `name`, `label`, `aliases` | The identifier, one word of ASCII letters and digits (`RaydiumClmm`); the name for people (`Raydium CLMM`); other spellings accepted on the way in. Compared without case or punctuation. |
| `program`, `image`, `also_loads` | The program a swap calls, and every other program its instruction names, each with the size the runtime loads. |
| `kind` | Where the price lives: the pool account (`Curve`), the vault balances (`Vaults`), the arrays a swap walks (`Walk`), or only what its swaps did (`Observed`). |
| `inverse` | Whether the module computes what a pinned-output swap takes, or the caller searches for the input on exact-in quotes. |
| `pins_output` | On which sides the program has an instruction that pins a swap's output. See below. |
| `signer_bound_output` | On which sides the program pays only the wallet that signs. See below. |
| `watch` | Which accounts are the venue's, as an owner, a prefix and a length. A feed is asked for the owner and the prefix, and for the length only where there is no prefix. An account a pool reads that is a watch's but for its length is claimed by none: `/ready` names it (`outgrown:<venue>`). Leave the length out (`None`) where the program makes the account longer in its normal work. Where accounts have no first bytes and the program owns few, a last watch of `Role::Other` with neither has the feed send whatever it owns, at any length. |
| `proved` | The builds of the program the module was proved against. |
| `words` | What a list of venues says of it, where its kind or its inverse does not say it: where a quote reads a pool's depth, how a split through its pools is priced, how a pinned output is priced, and the spellings listed for it where they are not its aliases. `Words::OF_ITS_KIND` for none. |

## From an account to a swap

1. **Find.** `Registry::roles(owner, data)` says which venues an account
   matters to and what it is to each: a pool to its one venue, a config two
   modules read to both. A pool that does not name its mint is found from the
   mint instead: `Venue::derive(mint)`. The pools a launch curve of a coin
   migrates into, where they are at addresses of the coin under a venue's
   configs and are not that venue's own market of the coin, are a second
   tier: `Venue::successors(coin)`, which a caller reads only where the coin
   has no pool that trades and when a curve of the coin stops, never for
   every coin it is asked for. Such a pool names its mints and is found by a
   scan as well. A curve whose own accounts name the pool it moves to (under
   a config its platform chose) gives it itself, `Pool::successor`; and
   `Pool::moved` says whether a stopped curve still waits for its migration
   or moved, and what it raised. A pool that holds its pair where none of its
   vaults says it (shares of a vault of every pool's) says what it holds,
   `Pool::reserves`: a curve's pool is told by it from an empty one. What a pool's account says before it is opened is below.
2. **Open.** `Venue::open(candidate, accounts)` decodes the pool once, when its
   account is written. The result, a `Pool`, is kept until the next write.
   At that write the caller asks the pool it holds first: `Pool::reopen(accounts)`
   answers the pool at its new state with what the module derived for it kept
   (the addresses of its arrays), or `None` where the module carries nothing
   over and the venue opens it again. Deriving an address costs tens of
   quotes: a module keeps the addresses it derived for a pool, so that the
   quotes of a pool that is followed derive none. Opened, a pool may also
   work out once what its quotes would read of the other accounts at every
   call (the initialized ticks of a tick array, and the price of each),
   from the accounts it is handed then: a quote reads what was worked out
   where the account it is handed is that one, the same bytes, and the
   bytes otherwise, with the same answer either way. What it keeps of
   that it says (`Pool::prepared_bytes`), and the caller counts it with
   the state.
   A caller whose accounts do not change under a pool says so with a
   number: `Accounts::moment()`. Two sources that answer the same number,
   zero aside, hold the same accounts for the pool, but for the supply of
   a mint of its pair and the lamports of an account that is not the
   pool's own: no quote reads those. `Accounts::supply_moment()` is that
   number while no such supply moved either, for a pool whose quotes read
   one.
   The caller asks the pool it alone holds to work out what its quotes
   read of those accounts, `Pool::work_out(accounts)`: the vaults'
   balances, a config's fees, what a mint withholds, the places of the
   arrays, each with the refusal it gives where it gives one. The pool
   keeps it with the number (`Worked`), and a quote whose accounts answer
   that number reads no account; on any other accounts it reads them, and
   the answer is the same bit for bit. What depends on the clock or on the
   query stays at the quote. A pool whose quotes read the supply of a mint
   of its pair keeps what it works out by the second number
   (`Worked::out_with_supply`). `dad_venue::check::worked_out` holds a pool
   to it: on its accounts, on the same with other supplies and lamports,
   and on each state one of them can move to.
3. **Hold.** `Pool::reads(input, walk, accounts)` lists what a quote and a leg
   read besides the pool: vaults, configs, arrays, mints. On a pool that
   walks the list moves with the price and with what the caller holds of
   the accounts that index its arrays.
4. **Quote.** `Pool::quote(query)` answers what a swap pays, or one refusal of
   a closed list. Before it, `Pool::touch(base_in, amount)` may be called on
   a pool among many about to be priced: it reads a word of each line of
   memory a quote that way reads first, so that they are fetched together.
   It moves no answer and reads no account; a module that does not write it
   touches nothing.
5. **Measure.** `Pool::at_spot(query)` answers what the same amount is worth
   at the pool's price before a swap moves it, or one refusal of the same
   list: what a quote is measured against. `Pool::small_trade_bound(query)`
   answers the most a swap of it beats that answer by, where the venue's
   program rounds a fee down: nothing elsewhere.
6. **Build.** `Pool::leg(request, accounts, clock)` answers the venue's own
   instruction, or one decline of a closed list. `Pool::leg_shape`, the same
   leg by default, is what a search measures before there is a wallet
   ([below](#a-leg-measured-before-there-is-a-wallet)).

### Before a pool is opened

Three methods read a pool's account alone, with no other account and no
address derived, so that a caller can index a pool when its account is
written:

| Method | What it answers |
|---|---|
| `Venue::names(role, data)` | The pool's two mints in the order of its pair, base then quote, and the vault of each: the token account its quotes read for that mint, or, where they read none or several (a fee vault a leg reads to know whether its swap creates it), or one held by another than the owner of both vaults its account names (a fee vault, where the pool reads none of its own), the one its account names and its leg names too, and where they read several, one held by the owner of the other vault named. `None` where the account does not carry both mints (a curve that is a PDA of its mint, a pool that keeps its quote mint in its config): such a pool is indexed once it is opened. |
| `Venue::trading(role, data)` | `Some(false)` where the bytes stop the pool (a curve complete, a status that does not swap): every quote of it is `inactive` until the account is written again. `Some(true)` where they do not; a quote can still be `inactive` for the clock or another account (a time it opens at, a vault frozen, a mint paused). |
| `Venue::scan(mint)` | The scans of the venue's program (owner, length where the pools have one, 32 bytes at an offset) that find the pools carrying `mint` that `derive` does not give. Empty for a venue whose pools are all derived. |
| `Venue::census()` | Whether a router lists every pool of the venue once at its start, by a scan of the program per `Watch` of `Role::Pool` in `Info` (owner, first bytes, length), keeping each account `names` reads as a pool: `true` for a venue of thousands of pools at most, many of which trade seldom, so that a pool is quoted before its next trade. Its watch of pools needs first bytes or a length. `false`, the default, for a venue of many pools (a launchpad's curves). The router runs it where its provider scans (`rpc.program_scan`). |
| `Venue::pairs(data)`, `Venue::names_pair(role, data, pair)` | How many pairs the account trades, and the two mints of each: 1, the default, but for a pool of more than two mints. Each pair is a pool of its own to a caller, opened with its place (`Candidate::pair`) and with the account's address as its key. A swap on one moves the others: no route, and no split, crosses two pairs of one account. `names` answers the first. |
| `Venue::known(mint)` | The accounts, known without a read, that may trade `mint` in one of their pairs: a venue of one pool for many mints. Empty, the default. |
| `Venue::tiers(a, b)` | The pools of two mints at the venue's fee tiers, where an address takes both mints and a tier (a concentrated venue): most do not exist. Read for the coins a light profile is started for, whose provider may offer no scan. Empty, the default. |
| `Venue::swaps()` | The instructions of the venue's program that are swaps, each by the first bytes of its data (an Anchor discriminator, a tag): what the self-check counts as a trade of the venue, with no decoder. A fee claim, a liquidity change, a creation or an event the program logs to itself is not one. Empty, the default: no trade of the venue is seen. |
| `Venue::is_swap(data)` | Whether an instruction of the venue's program with this data is a swap: what a caller asks, on bytes anyone wrote. The default: it starts as one of `swaps`. Written by a module whose program tells a swap by something else: a tag that is not at the start, the length of the data. |
| `Venue::unwritten()` | Where the swaps of the venue do not write the pool's account: the places, among a swap's accounts, of the pool and of the two mints of its pair. No feed brings such a pool, so the router notes it from every trade on it, with no read. `None`, the default: a swap writes its pool. |
| `Venue::revision()` | Raised by one each time the module is corrected to price otherwise on builds it named already: what a router keeps of how the venue's quotes stood to its fills begins again there, and a new build is not let in with a gap of the module before. `0`, the default: never corrected so. |

`dad_venue::check::bytes` holds the three to the pool opened from the same
account, and `check::descriptor` calls it, with the module's `Venue` as its
first argument: the pair named is the pool's, its vaults are token accounts
of their mints and accounts of its leg, a pool its bytes stop answers no
quote, a pool not derived is found by a scan of each mint its account
carries, and `None` for its pair or for whether it trades is red where the
account could say. The three are defaulted, so a module written before them
builds; its descriptor check fails until it answers them, and a module
lands with them.

### Refusals and declines

Both lists are closed and their labels are fixed strings, so they can be
counted.

| `Refusal` (no number) | When |
|---|---|
| `not_held` | An account the formula reads is not held. The address is in the answer. |
| `absent` | An account the formula reads is not on chain. |
| `not_the_pool` | The input mint is not one of the pool's. |
| `inactive` | The pool does not trade now. |
| `no_depth` | From a quote: the pool cannot fill the amount. From a spot answer: the pool has nothing to trade that way at any amount. |
| `unsupported` | A shape the module does not quote: an exact-out query where the venue has no pinned-output instruction to price or the pool is of a kind the module does not invert, a curve type it does not know, a mint whose transfers it does not price. |
| `degenerate` | A state or an account that does not read as the venue's, or an amount of zero. Zero is answered before anything else is looked at, the mode included. |

| `Decline` (no leg) | When |
|---|---|
| `layout` | The request does not fit the pool. |
| `config` | The venue's config does not carry what the leg needs. |
| `exact_out_shape` | The venue has no instruction that pins the output on this side. |
| `recipient` | The venue cannot pay the wallet the request names. |
| `not_held`, `absent` | As above, for an account the leg reads. |
| `trader` | The venue does not serve a wallet of the request at what the pool quotes: it refuses that wallet, or prices it apart. Never for a state that is short or not held. |

`exact_out_shape` and `recipient` say what the venue's program cannot do. A
module answers them from its descriptor, before it reads anything.

`trader` is about the wallet, not the pool, so a router may leave the venue
out and look for another route: a module answers it only where the venue's
own rule for that wallet is what stops the leg.

Where that rule reads an account of the trader's (one whose being there, or
whose bytes, has the venue refuse the wallet), the pool names it in
`Pool::trader_needs(trader)`, none by default. The leg then finds one of
three things:

| The account | The leg |
|---|---|
| there | Judged by its bytes: a leg, or `trader`. |
| not on chain | Known too: a leg, or `trader`. |
| not held | `not_held`. Never a leg, and never `trader`: nobody knows. |

The router reads the accounts named for each build, never takes what the
request says of them for a read, and builds no leg of a pool whose account
was not read, whatever its module would answer: 503 `trader_unread`
([building a route](build.md#where-the-venues-word-on-the-wallet-is-not-known)).
An account a leg can do without (one it only budgets for) belongs in
`Pool::trader_reads`.

### A leg measured before there is a wallet

A search asks what a route costs (its keys, its bytes, its compute) and which
accounts it writes before any wallet is known. It asks each pool for
`Pool::leg_shape(request, accounts, clock)`, with made-up wallets in the
request, and it reads nothing of them: no account `trader_needs` names is
held, and none is taken as not on chain.

| Method | Who asks | What it says of the wallet |
|---|---|---|
| `Pool::leg_shape` | a search, for wallets nobody has | Nothing. The leg of a wallet the venue serves, at the most it has where an account not held moves it. |
| `Pool::leg` | a build, for the wallet that signs | Whether the venue serves it, by the table above. |

The default of `leg_shape` is `leg`, and a module that names no
`trader_needs` keeps it. One that names any answers both: `leg` judges the
wallet and then builds what `leg_shape` builds. With the default its leg is
`not_held` for every made-up wallet, and no route through the venue is
quoted. No address is special: a module never tells a made-up wallet from
another, and `leg` declines the one as it does the other.

A leg measured is never sent. A quote through the venue therefore says
nothing of whether it serves a wallet: the build says it, with the same 409
and 503 as ever.

A pool that wraps another passes `leg_shape` on together with
`trader_needs`; one that forgets it is not quoted, and never builds unread.
`dad_venue::check::descriptor` holds a pool that names accounts for its
request's trader to all of this.

### The spot price

`Pool::at_spot` takes a quote's query and answers an amount: what the
query's amount is worth at the pool's **spot rate**, which is what an
exact-in quote pays for an atom as its amount goes to nothing, on the state
held, the venue's fees taken. On a pool that walks it is the price at which
the next atom trades that way, not a price stored where no liquidity sits.

**An answer is never less than a swap of that amount would be paid if it did
not move the price**: that is what makes it a reference. So a fee that can
only grow with a swap's size is the fee of a swap of no size, and its growth
reads as impact. A fee that can fall with size is taken at the amount: what
a mint withholds on a transfer, which has a maximum, is the mint's own fee
for the amount each side really moves (what arrives of the amount sent in is
priced at the rate; what is left of what the pool sends is the answer). A
module that cannot do that for a fee states the exception on its page, with
its exact bound.

**It never refuses for the amount.** Past a u64 the answer is `u64::MAX`, not
a refusal. The search takes it at its word: a pool that refuses one amount is
not asked for another in the same request. `check::spot` asks at one atom, at
2^32 and at `u64::MAX`, beside the amounts a test gives, and the bench asks
the same of every module on its recorded pools (`check::spot_ends`).

**A program that prices its caller.** Where the venue's program reads the
transaction that calls it (the instructions sysvar) and pays by it, as a
pool that charges some callers more than others, the answer is for the
router's own transaction. The pool says so (`Pool::prices_caller`), and
`Pool::quote_called(query, called)` answers for the call that ran a swap
(`Called`): the transaction's sysvar as the swap read it, and the swap's
own call, its data, its accounts with which the transaction signed, how
deep it ran and the program that called it. The self-check hands it the
call of each fill it judges, rebuilt from the fill's transaction. An
address a program signs for in a call it makes is not marked signed: the
transaction does not say it, and the module knows which program signs
for which of its addresses. A pool that says nothing is answered alike in
every transaction.

**The small-trade bound.** Where the venue's program rounds a fee down, a
swap keeps what the rounding leaves, which is no share of its amount: a
small swap can be paid over the answer. The pool declares by how much,
`Pool::small_trade_bound(query)`: for an amount of the input, the most a
swap of it is paid over the answer, in atoms of the output; for an amount
of the output, the most a swap that pins it takes under the answer, in
atoms of the input. It is the module's formula at the amount and on the
state held, as its page states it: what the rounding leaves at that amount
where the module can tell it without pricing the swap (a fee taken on what
enters), the most it can leave where it cannot (a fee taken on what the
curve gives), and nothing from the amount where the pool's own impact
covers the rounding, where the module knows that amount. The module's
tests pin how near a swap comes to it. It is
nothing by default: a module that declares nothing is held to "never less
than a swap" at every amount. It reads no account `at_spot` does not
read, allocates nothing, and is nothing where there is no answer.

| `mode` | The answer |
|---|---|
| `ExactIn` | What `amount` of the input would pay at the spot rate, rounded up. |
| `ExactOut` | What `amount` of the output would cost at the spot rate, rounded down. Answered on every side, whether or not the venue pins its output there. It can be zero. |

No ratio leaves a module: the rate is taken whole from the state (reserves
and a fee's two halves, a `√P` squared in 256 bits), applied to the amount
and rounded once. An answer past `u64::MAX` is `u64::MAX`: more than any
swap pays, and less than the amount is worth.

What a caller may rely on:

- **never worse than a swap**: a quote of an amount pays no more than the
  spot answer, and a pinned swap takes no less, outside the exceptions a
  module's page states with their bounds, and but for the bound its pool
  declares, which a caller adds to the answer (`dad_search::guard`);
- **one rate, rounded once**: between the amounts the pool itself moves,
  every answer is the exact rounding of its amount at one rate. Where no
  mint withholds, those are the trader's: twice the amount is twice the
  answer, an atom of rounding apart, until it saturates;
- **an answer of `u64::MAX` is that much at least**, not a number: a caller
  does not measure against it;
- **a route's price is each pool's answer fed to the next**, forward from
  what a trade gives and backward from what it receives. A trade's impact
  against its own route is read forward, which is never under its loss,
  and backward only where the forward answer is cut and no mint of the
  route withholds: across a mint whose fee falls with size, wherever it
  is on the route, backward reads under the loss. A split is read by
  what its routes lose of all it gives, each route against its own price
  (`dad_search::guard`).

It is refused as a quote is for the pool's state and the mint (`degenerate`
for an amount of zero, `not_the_pool`, `not_held` and `absent` with the
address, `inactive`, `unsupported`), and never for the amount or the mode:
a pool that cannot fill the amount still has a spot rate. `no_depth` here is
a pool with nothing to trade that way at any amount. It reads no account a
quote of the same direction does not read, allocates nothing, and derives no
address a quote of the pool does not derive.

`dad_venue::check::spot` holds a pool to this on a ladder of amounts, and a
module calls it in its own tests (`check::spot_net` where a mint withholds,
given what the mint leaves of a transfer). It holds the refusals; that no
quote beats the answer by more than the bound its pool declares for the
amount, and that a pool with no answer declares none; that every answer it
asks for (the ladder's amounts,
their doubles, the amounts an atom either side) is the exact rounding of one
rate; and the rate itself where the pool is deep enough for its quotes to
tell: two quotes on one curve point to the price before either, and the
answer is held to it to a part in 16,384, so that a rate with a fee left out
fails. It does not hold the rate of a pool too shallow to tell (the count it
returns says so), a fee under a part in 16,384, or that the quotes are the
program's: point 7 below does.

### What a leg carries

A `Leg` leaves nothing to be guessed from the instruction's bytes.

| Field | What it says |
|---|---|
| `swap` | The venue's own instruction. |
| `amount_in_at` | Where the input amount sits in its data, for a step inside a route. `None` when the data goes verbatim. |
| `amount_in_mask` | The mask the venue's program reads that amount through, where its data carries `amount ^ mask` (a little-endian `u64`) at `amount_in_at` and not the amount itself. The `swap` program then writes what the step before delivered masked the same way. `None` for a venue that reads its amount plain, and always where `amount_in_at` is `None` (`check::descriptor` holds it). It says nothing of the leg's other numbers: a floor the venue's row admits is written as the row's rule says. |
| the limit in its data | The request's own, zero included, wherever the venue's program takes it: `LegReq::min_out()` for an exact-in leg, `LegReq::max_in()` for an exact-out one. One rule, and an assembler computes the same number. A module moves it only where its venue's program refuses it (a minimum of zero, on an instruction that takes none), or where its program's check reads another number than what the trader receives: a venue whose check reads a release that can exceed what reaches the trader writes the minimum plus the most it can fall short. The page of its crate says exactly where. A rent the venue takes beside the swap is not such a reason: the leg declares it (`payer_rent`). |
| `source`, `destination` | The account it takes from and the one it pays into. |
| `before` | The instructions the venue needs run first: its own, and a transfer of lamports by which the payer pays ahead what the venue's program would take from the trader. |
| `token_accounts` | The token accounts the leg's own instructions must find when they run, each with its owner. The rule is the assembler's: ahead of the leg's instructions it sends, for every one of them, an instruction that creates the account if it is missing, and leaves that instruction out only for an account it holds as there (`dad_tx::ix::create_associated_account` writes the instruction and what the compute limit is told of it together). The leg's numbers are of a swap that finds them all. Leaving one out for an account that is missing is not always a refusal: a venue's program may create the account by itself, the wallet that signs the swap paying its rent, with compute no number of the leg's declares. On Pump.fun's coins quoted in a token that is 17,809 to 28,433 units for one account, and 4 of the 12 trades measured end 13,595 to 16,595 units past the limit of the leg alone (`conformance/README.md`). |
| `payer_rent` | The most lamports the leg's own instructions (`before` and `swap`) take as rent on top of the swap's amounts. They are the payer's: where the venue's program takes them from the wallet that signs the swap and another wallet pays, the leg has the payer pay them ahead of the swap. |
| `rent_ahead` | Of `payer_rent`, what the leg's `before` pays, ahead of the swap: an account the venue keeps for each trader created there, a transfer by which the payer pays ahead what the venue's program would take. The rest, `Leg::rent_in_swap`, is what the `swap` instruction itself takes from the payer, and the only rent a route's `swap` program lets the payer's lamports fall by: it measures them across that instruction alone. Never more than `payer_rent`; zero for a leg with no `before` (`check::descriptor` holds both). |
| `compute_units` | What the leg's own instructions (`before` and `swap`) are declared at: the module's model of what they burn, and of nothing else. What a transaction carries beside them is the assembler's to count: the creation of each token account the leg names burns compute also where the account is there (`dad_tx::budget::Creation`). The margin over a transaction's sum is the assembler's. A leg that walks is declared from its quote's turns, however many: the sum is the model's, also past what a transaction has, and whether a transaction declared that high is sent is the assembler's rule. Built without them it declares 1,400,000, the most a transaction has: "not known". |

An address that holds lamports and no data, the System program's, holds no
account: where the venue's program creates one there, the leg declares the
creation as where nothing is, its rent less those lamports (to nothing) and
its compute, whoever pays. `check::funded`, which `check::descriptor` calls,
holds the rent to the lamport, and the compute only as a floor: the leg
declares no less over lamports than over nothing. What the creation burns
over lamports, which can be more, is held by the bench, where every swap is
held to the compute it burns. A leg that declares a creation the lamports
pay is not declined over them; one that declares none there may be, as its
program is refused there: a program that calls the System program's
`create_account` itself (`AccountAlreadyInUse`), or a transfer of less than
the rent into a wallet that holds nothing.

Creating token accounts, wrapping SOL, the compute budget and the `swap`
program's instruction around a route are not a module's: they are written
once, by the code that assembles the transaction.

Four answers of the pool say what an assembler must do with a leg whose
program holds less than the others, or touches more:

| Method | What it says |
|---|---|
| `Pool::requires_swap_program(input, mode)` | `true` where the venue's program holds no minimum: it fills what it can and succeeds, or limits something else than what it pays (the pool's price after the swap), or scales the minimum down where it fills in part, for a trade of `input` in the leg's `mode`. `false` promises that the instruction alone pays the request's minimum or fails, wherever the pool stands when it lands. Its legs are then built only inside the `swap` program, which holds the route's floor; a direct swap is declined, and so is every route while no row of the config names the venue. |
| `Pool::amount_in_divisor(input)` | The atoms in one lot of the input, where the number at `amount_in_at` is of lots. The route divides what reaches the leg by it. `None`: the number is of atoms. |
| `Pool::keeps_input(query)` | What the leg may leave of the query's amount in its source: `Kept::Dust`, atoms worth less than an atom of the output, or `Kept::Lots`, what is under a lot or under the price of one. The route then holds its source to spend at most the input, not all of it. An account in the middle that the leg takes from closes over dust where it is wrapped SOL, and over nothing else: dust in another mint is routed only through an account the wallet has, since one made for the route would stay open and cost its rent. Asked of one amount, it answers for the reserves the swap may land on, not only for those it reads. |
| `Pool::syncs_output(output)` | `true` where the program calls the token program's `SyncNative` on the account it pays wrapped SOL into. The call writes the account's rent reserve again, which the `swap` program refuses where it changes: a route syncs the account first, unless it makes it. |

A module that answers one of them says why in the page of its crate; the
others keep the defaults (`false`, `None`, `Kept::Nothing`, `false`).

## Two facts a route depends on

A search ranks routes with them, an assembler chooses a route's form with
them, and the module's own `leg` builds or declines by them. Each is one
predicate of the descriptor, asked with the pool's pair and the mint that
goes in, and `dad_venue::check::descriptor` holds any pool to them: a module
calls it in its own tests.

### Does the venue pin the output? `Info::pins(pair, input)`

| The venue | An exact-out swap spends |
|---|---|
| pins the output on that side | what the output costs when the transaction lands |
| does not | its ceiling: the venue takes whatever it is handed |

`pins_output` says it per side, `buy` and `sell` of the pool's base.
`Mode::ExactOut` is the venue's pinned-output instruction, in a query as in a
leg:

- on a side that pins, `leg` builds it, sent verbatim (`amount_in_at: None`,
  no `amount_in_mask`), and `quote` prices what it takes where the module inverts its formula
  (`Info::quotes_exact_out`). A pool can narrow that for itself
  (`Pool::quotes_exact_out`): a kind of pool the module does not invert
  answers `unsupported` and still builds the pinned leg. Where the pool
  says yes, the mode is never why a query has no number: a swap an exact-in
  query prices is not `unsupported` asked the other way. A venue that only
  pins on that side, with no instruction that takes an input whole, is
  `unsupported` as an exact-in query, and its exact-in leg declined;
- on a side that does not, `leg` declines with `exact_out_shape` and `quote`
  answers `unsupported`. Whoever must deliver an exact output there searches
  for the smallest input whose exact-in quote reaches it, and sends an
  exact-in leg.

### Can the leg pay another wallet? `Info::pays_another_wallet(pair, input)`

A request names a `recipient`: the trader, or another wallet. For another
wallet the leg pays into that wallet's token account and the trader's own
account of that mint receives nothing. Two cases cannot be served, and `leg`
declines both with `recipient` instead of building a swap that would revert
or pay the wrong wallet:

- the program pays only the wallet that signs on that side
  (`signer_bound_output`);
- the output is native SOL (`Side::native`), which reaches the signer's own
  lamports.

`signer_bound_output` says it per side, `buy` and `sell` of the pool's base:
a program can pay a buy's tokens into any token account and still check that
a sale's proceeds go to the seller. It is measured by running the program,
not read off an instruction's account list: the check is inside the venue's
program.

## The row

The `swap` program knows no venue. A step of a route may call a program only
if the deploy's config has a row for it. `Venue::row()` declares what the
venue needs there: how much of a route's slack a leg may take, the ceiling of
a price-impact bound, and where in the venue's instruction a minimum output
is a real minimum. `Row::of(info)` builds the row and checks its 96 bytes
with the program's own rule.

## Registering

```rust
use dad_venue::{Registry, RegistryError, Venue};

fn registry(modules: Vec<&'static dyn Venue>) -> Result<Registry, RegistryError> {
    Registry::new(modules)
}
```

`Registry::new` refuses two modules that claim one number, one program or one
spelling, or that load one program at two sizes; and a module whose
identifier is not one word, whose spelling has no letter or digit, or whose
row the `swap` program would refuse. A build that adds modules of its own
lists them the same way.

## What a module is proved on

A module is proved against its venue's real program, on accounts recorded
from the chain, with no slippage allowed:

1. what reaches the recipient is what the quote said, to the atom. What
   leaves the trader is what the request said and never more; it is one
   atom less where a venue's program leaves an atom of a spend with the
   trader, and the fee the quote states carries that atom. The limit in
   the leg's instruction is the request's: the same swap asked one atom
   more than it pays, or allowed one atom less than it takes, is refused
   by the program for that;
2. the trader and the payer are the only signers; of the trader's token
   accounts only the leg's source changes, and its destination when the
   trader receives; no lamports leave the payer beyond the fee, the
   swap's own amounts where the payer is the trader, the rent of the token
   accounts the transaction creates and the rent the leg declares
   (`payer_rent`); and a trader who is not the payer gives and receives
   the swap's own amounts and nothing else;
3. where the module refuses a quote for the pool's state (`inactive`,
   `no_depth`), the same swap sent anyway is refused by the program, with
   an error of its own where a transaction has the compute to reach it;
4. a leg for another wallet pays that wallet and not the trader; where the
   module says the program pays only its signer, the same leg redirected to
   another wallet is refused by the program;
5. an exact-out leg exists exactly on the sides `pins_output` names;
6. the builds the cases were recorded on are the ones `proved` lists, and
   it lists no other;
7. what the module says an amount is worth at the spot rate is the price
   the program trades at before a swap moves it: no swap the program runs
   pays more than the answer for its amount, where the module says so; a
   swap small against the pool pays the answer to the bound the module
   states; and where the program states a price itself (an event, a field
   a swap writes) the answer is that price's, to the precision it states.

Points 4 and 5 are first held without a program, by
`dad_venue::check::descriptor`, and so is what a pool's account says before
it is opened, on every recorded case (`check::bytes`). A chain that runs another build of the
program makes the module unverified until it is proved again.

The proofs are in [`conformance/`](../conformance/README.md): the bench,
the recorded cases, and what each module is held to on them.

## What a module is held to in cost

What a module answers is proved on its program; what the answer costs is
counted. For every module in `venues/`, the workspace `perf/` counts, on one
of the module's recorded cases, what `open`, `reopen`, `reads`, `quote`,
`at_spot` and `leg` allocate (how many times, and how many bytes), how many
accounts they read and how many addresses they derive, and holds each to a
row of `HELD` in `perf/tests/counts.rs`. A quote allocates nothing, and the
quote of a pool that is followed derives no address, inside what its module
keeps of the addresses it derived: a walk past that derives one an array, at
every call. A leg names its pool's addresses from what the pool keeps, and
its wallets' through `dad_token::pda::ata` and `dad_token::pda::of_wallet`,
which the assembler answers from what its thread remembers (a key asked again
before two others of its pair of places is never forgotten): the shape of a
route on a pool that is followed, and its build for a wallet the thread built
for, derive no address while the thread remembers them. A spot answer
allocates nothing, reads no account the quote of its direction does not read,
and derives no address that quote does not derive; a small-trade bound, where
a module declares one, allocates and derives nothing, and reads no account
its spot answer does not read, no more times. A module's first calls
in a thread or in a process must cost what its later ones do
(`perf/tests/first.rs`): a module keeps nothing it set up once.

A new module is added to `modules()` in `perf/src/ops.rs` (its folder's name,
its `MODULE`, the recorded case its pool is opened from) and to the
dependencies of `perf/Cargo.toml`. `cargo test --manifest-path
perf/Cargo.toml` then fails and prints each row the table lacks as a line to
paste into `HELD`. A number that changes later is changed there on purpose.
