# The trade decoder

A protocol's folder says how its swaps are quoted and built (`dad-venue`,
[the module contract](module-contract.md)) and how its program's calls are
read back from a transaction. This page is the second half's ground, the
crate `dad-decode` (`crates/decode`): the transaction it reads, what it reads
of it that is no protocol's, and the contract a protocol's decoder meets. The
types are documented in the crate; this page says how they fit together.

`dad-decode` links no crate of ours and depends on the address type alone. A
protocol's decoder is a face of its folder (`venues/<protocol>/src/decode.rs`),
beside its quote and its leg; a protocol that is only decoded is a folder with
that face and no venue.

## The rules

| Rule | What it means |
|---|---|
| Pure | No network, files, clock, threads or global state. A price, a time, or the decimals of a mint the transaction does not hold, are the business of whoever reads the records. |
| Exact | Amounts in atoms, accounts by address or by their place among the keys, calls by position. No float, and no text but the transaction's own. |
| Never a default | Bytes that do not read are `Undecoded::Layout` and give no record. A number the transaction does not say is `None`. |
| No panic | On any input: a transaction whose parts disagree is `Malformed` and read no further, a file that does not read is refused. `#![forbid(unsafe_code)]`. |
| Nothing allocates once warm | One `Scratch` reads transaction after transaction; once it has read one as large, it asks the allocator for nothing. The perf workspace holds that to 0 (`perf/tests/decode.rs`). |
| Names no protocol | The chain's own programs are named (System, Compute Budget, SPL Token, Token-2022, the associated token account program); no venue is. Its tests use made-up programs. |
| Registered by the build | Explicitly, in `Decoders`. Nothing registers itself, and a decoder kept outside this repository registers the same way. |

## The transaction: `Tx`

A transaction as the chain ran it, borrowed from whoever read it: a feed's
frame, a node's answer, the bench's run, a file. The caller builds it, and
`dad-decode` reads no wire format.

| Part | What it is |
|---|---|
| `signature`, `slot`, `index`, `block_time` | Where it landed. |
| `ok`, `fee`, `compute_units` | Whether it succeeded, what it paid, what it burnt. |
| `keys`, `header` | The message's own keys, then those loaded writable, then those loaded read-only; how many sign and how many of each kind are read-only or loaded. |
| `calls` | Every call in the order they ran: each top-level instruction, then the calls made under it. A call names its program and its accounts by their places among the keys, and says its height where the source does. |
| `logs`, `lamports`, `tokens` | What the programs logged; every key's lamports before and after; the token accounts' mint, owner, program, decimals and amounts before and after. Each `None` where the source has none. |

`Tx::check` holds the parts to each other: no more than 256 keys, a header
that counts what there is, calls in order (top-level instructions from 0 in
turn, each followed by its inner calls from 0 in turn) that name only keys
there are, lamports for every key, one token balance an account at most.

`TxBuf` owns the same parts, for a test, a corpus or a tool, and hands them
over as a `Tx` (`TxBuf::view`). Its file is eight bytes `DADTXBUF`, the
version as a `u16`, then the parts in order, little-endian, every list with
its length and every optional part with a flag. The reader takes its own
version only and refuses a file that is cut, has bytes past its end, a flag
that is neither 0 nor 1, text that is not UTF-8, or a transaction that does not
pass `Tx::check`. A file is named by the SHA-256 of its bytes in lower-case
hex, with the extension `dadtx`, and `TxBuf::named` refuses bytes that are not
their name's.

## What is read of every transaction

`Decoders::decode(tx, scratch)` reads, in this order:

1. **The logs.** The runtime's `invoke` and `success` lines are followed over
   the calls, and each call's `invoke` line says its depth. A `Program log:`
   line is the text of the call on top, a `Program data:` line one payload a
   field, read as the runtime's base64 (a line with no field, none). A
   top-level instruction the runtime does not log (a precompile's) is passed
   over. Where the lines and the calls stop agreeing (another program,
   another depth, a height the transaction gives that the line does not,
   `Log truncated`), the walk stops: a call has all its lines, or none.
2. **The tree.** Each call's caller: the last call before it at a lower
   height whose calls have not ended, the chain's own stack. The heights of
   the calls under an instruction are the transaction's where every inner
   call has one and no line says another depth for one of them, else the
   depths their `invoke` lines say where every inner call has one. Where
   neither says, the instruction is read by the last program before each
   call: a call of one of the chain's own programs is the
   last call before it of any other program, or the instruction's; an event
   a program logs by calling itself is the last call before it of its own
   program; any other call is the instruction's. Such a tree is marked
   (`Decoded::heights` is `Heights::Guessed`), as it is wrong wherever a
   caller moves after another of its calls has returned: a route's own fee
   after its last venue is read as that venue's, and a venue's move after it
   called a program that is not the chain's own as that program's; a call
   two levels down is read as one level down. A reader of who called whom,
   or of what a transfer is for, flags or refuses what stands on a guess.
3. **What moved.** System `Transfer`; SPL Token and Token-2022 `Transfer`,
   `TransferChecked`, `MintTo`, `MintToChecked`, `Burn`, `BurnChecked`; and
   Token-2022 `TransferCheckedWithFee`, each read as its program reads its
   bytes. A token program's `Batch` moves what the instructions it carries
   move, each at the batch's place; one the program would refuse moves
   nothing, and its call is `Layout`. Each transfer says the call it was for: the nearest caller up the
   tree that is not one of the chain's own programs (the rent the associated
   token account program moves under a venue's call is that call's). The
   owners of its sides are the balances': a token account's owner, and for
   lamports the account itself or, for a token account, its owner. A token
   account the transaction opened and closed is in no balance: its owner and
   mint are those the instruction that opened it names (`InitializeAccount`,
   `InitializeAccount2`, `InitializeAccount3`, the associated token account
   program's create), a balance saying them first where there is one. A
   plain `Transfer`'s mint is the one its two accounts agree on, and none
   where they name two.
4. **What each account and owner ended with.** Lamports and tokens by account,
   both folded by owner; the accounts closed (those with lamports before and
   none after, and every one a `CloseAccount` closed, one the transaction
   opened among them), each with its lamports before and the account the
   close sent its lamports to, but not what it sent, which no part of the
   transaction says; and the Token-2022 fees withheld:
   for each account Token-2022 moved, what came in less what went out less
   what its balance gained.
5. **Each call of a registered program**, top level or inner, by its decoder,
   in the order they ran; but an event, which its caller's decoder reads.
6. **The trades** (below), from what the decoders wrote, the transfers and the
   balances.

A failed transaction moved nothing but its fee: of one, only the balances are
read.

## The trades of a transaction

What each wallet bought or sold, in atoms. It is read after the decoders, from
the legs they wrote, the transfers of the programs none of them reads, and the
balances; a build with no decoder reads it too, from transfers alone.

1. **Legs from transfers.** Each call of a program no decoder reads, but the
   chain's own, is read from the transfers it was for; so is a call its
   decoder gave back as `Undecoded::Needs` of the logs (a transaction with
   none, or whose lines a node cut short), on no pool and with no fee, so
   that the swap stays in the trades. Its sides are token
   transfers, mints, burns and lamports (as the native mint), but a third
   mint minted beside two to an owner neither transfer names (a pool's fee in
   its shares), and lamports beside two token mints (rent, a prepaid fee).
   The sides must move two mints, one of them a quote of the build, and
   neither all leave one owner nor all reach one. The swapper is, of the
   first mint's sender and the owner it reached, where each receives the
   other mint, the one whose accounts also move outside the program's calls
   (a wallet's or a router's: the next hop, the payout), where the other's do
   not (a pool's); else the one that signed; else the first sender; and the
   first sender where they do not each receive the other mint. Where
   lamports are a side, they are refused where one owner sends both or gets
   both, and the owner that took what the swapper paid must be one that paid
   what it got: a lamport fee to one owner beside tokens paid out by another
   (a claim) is no swap. That is the only side on which one counterparty is
   asked for: a deposit for a receipt minted to the wallet reads as a buy of
   the receipt, as a stake pool's deposit does. The leg names no pool: only a
   venue's decoder can.
2. **Layers.** A leg under the call of an aggregator that wrote legs of its
   own is a hop: the route's legs are the trades, and a hop is never counted
   again. Each route leg takes from the first unused hop under its call of
   its venue and its two mints what it does not say itself: the pool, the
   reserves after, the mint the pool prices. A route leg that names its pool
   takes a hop of that pool, else one that names none; one that names none
   takes a hop that names a pool first. A leg read from transfers
   with another leg under its call (a route's own moves around its hops), or
   under a decoder's leg's call (part of that swap), says that swap again; a
   leg read from transfers under another such leg is not restated by it. One
   whose side is under a thousandth of the most another leg of the trades
   moves of that mint is dust: a keeper's pay or a fee beside a fill.
3. **Wallets.** A leg is the trade of the trader its instruction names: the
   signer, or the wallet a relayer or a bundler signed for. Where a decoder's
   `Agent` of the leg's own call, or of a call the leg ran under, names that
   trader as acting for an owner (a limit order's escrow, a position), the
   owner's; an `Agent` of another call names nothing for it, as one escrow
   authority may fill two owners' orders. Where the trader did not sign, and
   kept none of what it bought and handed it to one owner after the leg, or
   kept none of what it sold and was handed it by one owner before, that
   owner's: the trader was a router's account. Not where that owner is a
   pool a record names, an account a decoder says never trades, or a program
   a decoder reads: tokens put back into a pool are a deposit. Nor is a move
   of a swap's own call a hand-off, or of a call that one made (a pool whose
   tokens another program's vaults hold): a trader that sells on one venue
   what it bought on another handed it to no one. Nor is the owner of a
   pool's vaults a wallet: one from whose accounts a swap's own call paid its
   output, that neither signed nor is that swap's trader (a router may have
   one venue pay the next pool's vault directly). The legs such a trader ran
   in one instruction that make one route are one wallet's: the one owner the
   route's output was handed to, else the one that handed in what it sold;
   not where a leg between handed its output to someone or was handed its
   input (an account filling the orders of several). Where neither side names
   one owner, because a router took its commission on the way or the side to
   follow is SOL, the one signer that paid most of what the trader's legs in
   that instruction sold and got most of what they bought, SOL counted by
   its moves or its balance. An account no one signed for is never taken so:
   it may be a pool the trader swapped with. A signer's trade is its own,
   whatever it does with what it bought. No rule asks the wallet's balances
   to have moved: a position that compounds its fees ends where it started,
   and the swap is still its own.
4. **Trades.** Each route a wallet's legs make, in the order they ran: legs
   that spend what an earlier one paid out (the next hop), legs that swap the
   same two mints the same way (a split's branches), and routes from one mint
   to one mint, are one route, from what its first leg paid to what its last
   got. A wallet's swaps that do not chain (two tokens bought, two sold, one
   bought with two quotes) are as many trades, each at what was paid for it.
   Legs that are linked but are no one clean route (one mint split into two
   others; a leg that pays out the mint the route starts from or takes in
   the one it ends in, as a round trip or a loop beside another swap does,
   which would count that mint twice) are a trade a leg, for each leg with a
   quote side (`Part::Leg`); linked legs with no quote side make none. A leg
   that is part of a round trip is marked so (`Part::RoundTrip`): every leg
   of a set that starts and ends in one mint, and every leg whose payout
   comes back through the set to what it took in, so that a loop beside
   another swap (SOL to A to SOL, then SOL to B) marks the loop's two legs
   and not the buy of B. A reader that books no row for an arbitrage or a
   volume bot's buy and sale reads it off the mark.
   Today's reader sums every leg of a wallet from its first input to its last
   output, and books one wrong trade where they do not chain, and none for a
   round trip: both are changed on purpose. A route from one quote to
   another through a token (SOL to a token to USDC) is one trade between the
   two quotes, the token's buy and sale its hops, as an aggregator's are. The
   base and the quote are by the build's quotes (`Decoders::with_quotes`,
   most a quote first; the native mint alone by default): a trade paid in a
   quote buys, one paid out in a quote sells. Between two tokens, neither a
   quote, a route all of which goes through a quote is two trades, the buy of
   what it ended in and the sale of what it started from, a mint it passes
   on both sides of that quote too. Where only a branch
   of it does, no quote says what the whole was worth, and it is one trade:
   the buy of what it
   ended in where a leg that paid it out says its pool prices it
   (`Leg::base`, a launch curve's coin) and no leg says its pool prices what
   it started from, else the sale of what it started from, whatever the
   order of its legs or branches. Each trade says the leg that moved its base (on a buy the
   last that paid it out, on a sale the first that took it): its program,
   pool and call, the reserves its venue states of that pool after it (of the
   base, and of the pool's other mint), and its route, the program of the
   top-level instruction that ran it where it is not the venue's own (the
   top-level program is the route, else the program). A route's leg takes
   its pool's reserves from its hop, as it takes its pool.
5. **A branch no leg reads.** Where the wallet's balances moved more of the
   base and more of the quote than its legs did, the gap paid at the legs'
   rate within a quarter (`4 |G_q L_b - L_q G_b| <= L_q G_b`), and the base
   under one and a half times the legs' (`2 N_b < 3 L_b`), the trade books the
   balances and says the gap (`Trade::unread`), on a buy as on a sale. The
   quote's side of a wallet in lamports is its own and its token accounts'
   lamports, the fee added back where it paid it. What the wallet moved
   itself at the top level (a tip, a payment) is left out; what else it moved
   of the quote inside programs' calls (a tip or a fee a program took, rent
   for an account it does not own) is in the branch's quote. A gap in one
   side alone is a cut, a fee or a forwarding: the trade keeps its legs'.
6. **The main trade** is the fee payer's first, else the first; the others are
   its co-trades.
7. **Funding candidates**: System transfers of lamports into an account with
   none before and some after, no token account at the end, not made a
   program's account by the System program in the transaction (created with
   space or a program owner, allocated, assigned), and no program a decoder
   reads, account a decoder says never trades or pool a record names. The
   reader keeps its own minimum, its lists of owners that are not wallets, and
   whether the account is on the curve. An account a chain program emptied
   into such an account, where no System transfer moved the lamports, is a
   candidate by the same rules (`Decoded::funding_emptied`): a stake or vote
   account's `Withdraw`, a nonce account's `WithdrawNonceAccount` (the
   lamports named); a wrapped-SOL account's `CloseAccount` (of its token
   program's own native mint: SPL Token's or Token-2022's) that no token
   transfer filled in the transaction, a `CloseLookupTable`, an upgradeable
   loader's `Close` (all the account held when it was closed: what it held
   before, and what the System program or an `UnwrapLamports` with an amount
   moved into it in the calls before the close, less the wrapped SOL a token
   `Transfer`, `TransferChecked` or `UnwrapLamports` sent on in them; wrapped
   SOL that reaches the close's recipient, by an `UnwrapLamports` into it or a
   transfer to an account also closed into it, is not sent on, less what that
   account itself sends on before its close; not read where the balance is
   not stated since the account's last close: after an `UnwrapLamports` that
   names no amount, out of the account or out of such a second account, or
   more sent out than seen come in); a wrapped-SOL account's `UnwrapLamports`
   with an amount, filled by a token transfer or not (the amount, unless a
   later close of the account into the same destination counts it, a close
   that is read: of an account no token transfer filled). A sale's proceeds
   unwrapped straight into an empty wallet fund it. A token program's `Batch` is read as the
   instructions it carries. Its funder is the payer that moved the most into the account
   where it held nothing before, else the authority the instruction names
   unless that is the recipient, else the account (`emptied::Emptied`).
8. **Holder edges**, where the transaction made no leg and moved no liquidity:
   each transfer between two different owners the balances name, neither a
   program a decoder reads, an account a decoder says never trades, nor an
   account the System program made a program's in the transaction.

**A guessed tree.** A trade stands on who called whom under its legs'
instructions. Where that was guessed (`Heights::Guessed`), the trade is still
read and says so (`Trade::heights`); its reader flags or refuses it. Under a
guess a leg after a route's call in its instruction is a hop of it where it
is of the venue and the two mints of one of the route's legs that no earlier
leg matched, and a trade of its own otherwise: a venue the route called is
not counted twice, and a swap called beside the route on another venue or
pair stays a trade. One called beside it on the very venue and pair of a hop
is taken for that hop; and routes nested in one guessed instruction are read
with the outer route's events given to the inner route's call, and counted
twice.

## What a decoder meets: `Decode`

```rust
pub trait Decode: Send + Sync + 'static {
    fn identity(&self) -> &'static Identity;
    fn needs(&self) -> Needs { Needs::CALLS }
    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded>;
}
```

| Part | What it says |
|---|---|
| `Identity` | Its identifier (one word of ASCII letters and digits), its name for people, other spellings, its programs, its kind (`Venue`, `Aggregator`, `Launch`, `Rfq`, `Lending`), and the accounts of its that never trade. Where the folder has a venue module, the same identifier, label and program as its `Info`. |
| `Needs` | What it reads besides the calls: the logs, the lamports, the token balances. A transaction without them is not handed over: each call is `Undecoded::Needs` with what was missing. |
| `Cx` | The call's program, accounts, data, caller and callees, and where its instruction's heights came from (`Cx::heights`); its events (`Cx::events`: each one's data past the event's tag); its own log lines and payloads (`Cx::logs`, `Cx::log_data`, `None` where they cannot be told to be all of the call's); the transfers it was for; balances, lamports and owners. Nothing it answers allocates. |
| `Records` | Where it writes: a swap's `Leg` (the program, the pool where the call names it, the trader, the two `Side`s in atoms, the fees, the reserves after, which of its two mints the pool prices where the venue says), a `Launch` (create, a trade's curve, complete, migrate; a complete and a migrate with the mint the curve was priced in), `Liquidity` (open, add, remove), or an `Agent` (an account its instruction names as trading for a wallet: a limit order's escrow authority for the order's owner, a position's account for its holder). An aggregator's leg names as its program the venue its hop ran on, as the route says it. Text is a `Span` of the call's data or of a payload, which `Decoded::text` reads back. |
| `Undecoded` | Why a call gave nothing it should: `Layout` (its bytes do not read), `Needs`, `Unbalanced` (what it says disagrees with what moved). What a call wrote before it failed is taken back. |

**The contract is frozen.** It was written down before any protocol used it,
and frozen after its first one, the launch curve's face
(`venues/pumpfun/src/decode.rs`), had read its calls through it. What each
proof holds of that use:

- its trades and their curve records: in the module's tests on
  transactions mainnet ran, on the conformance bench (single-leg buys,
  sales and buys that pin their tokens), and against today's decoder on
  the transactions compared;
- its creates: in the module's tests, and against today's decoder;
- its completes and migrations, and the part of a buy past its curve's
  last token: in the module's tests, and the migrations against today's
  decoder since the face of the pool program a migration opens is in
  (`venues/pumpswap/src/decode.rs`); the bench runs none.

That use added three fields and two rules: a leg's `base`, the mint its
pool prices, which types a swap between two tokens neither of which is a
quote, and which a route's leg takes from its hop; a complete's and a
migrate's `quote`; and given heights a log line contradicts are now a
guess. A protocol that needs more makes the smallest change in a commit of
its own, with its reason.

`Decoders::new` refuses a program two decoders read, a spelling two answer to
(compared without case or punctuation), an identifier that is not one word, a
spelling with no letter or digit, and a decoder of no program.

## What is proved, and where

- **A protocol's face** (Pump.fun's first): its tests on transactions mainnet
  ran (`venues/<protocol>/tests/decode.rs`, files in `tests/data/tx/`), each
  rule seen red on itself taken away; its read-back on the bench
  (`conformance/tests/decode_<protocol>.rs`): each single-leg buy, sale and
  buy that pins its tokens the cases run on the recorded curves that trade,
  run on the program and read back by the decoder alone as what the quote
  said, to the atom; its fees the fee the quote states (on a curve quoted in
  a token, less the atom of the spend the program can leave with the
  trader, which the quote counts in its fee and the leg does not); its
  reserves the curve's account as the program left it. Not read back on the
  bench: the part of a buy past the curve's last token, creates, completes
  and migrations. Its rows in `perf/tests/decode.rs`: nothing allocated,
  read or derived once warm.
- **The dynamic bonding curve's face** (`venues/meteora-dbc/src/decode.rs`),
  through the contract as it stood: its trades and completes in the
  module's tests, on the bench (buys of two spends, sales, buys that pin
  their coins, and the largest buy a curve takes, which completes it) and
  against today's decoder; its creates in the module's tests and against
  today's decoder; its migrations in the module's tests only, as each calls
  the pool program it migrates into. A swap states the quote its curve
  tracks after it and no coin, which the contract's pair of reserves
  cannot say: its leg says none, and the face's event reader gives the
  quote. The config a launch is branded by is the one its call names
  (`decode::config`), for whoever writes rows.

- **A face that reads its events from its lines**
  (`venues/raydium-cpmm/src/decode.rs`): an event is a `Program data:`
  line of the call's own (`Cx::log_data`), so another program's event of
  the same bytes is never the call's. A swap whose lines are not all there
  (the self-check's feed carries no logs) is read from its two transfers,
  on the instruction's pool, with no fee and no reserves: its output what
  the vault sent less what a Token-2022 mint withheld in the trader's
  account, as the token balances say where that transfer is the one into
  the account (`Needs` of the logs where another reached it too). The face
  needs the balances; a deposit or a withdrawal without its lines is
  `Needs` of the logs. Its read-back
  on the bench also runs two swaps on one pool in one transaction: the
  first's reserves after it are held to the pool as its program left it,
  the protocol's and the fund's shares of the trade fee owed out of it,
  which no event states and the next swap's event does.

- **A face with two pools in one call** (`venues/orca-whirlpool/src/decode.rs`):
  a route through two pools (`two_hop_swap`, `two_hop_swap_v2`) logs one
  `Traded` a pool, each read as a leg of its own at the route's call, the
  first pool's first; where the first pool's vault pays the second's, the
  two sides between name no account of the trader. A swap whose event says
  nothing went in and nothing came out (a swap through a range with no
  liquidity, which moves only the price) gives no leg. The instructions of
  the token program alone name no mint: a side's mint is its pool's vault's
  as the token balances say, so the face needs the balances. A swap through
  one pool whose lines are not all there (`swap`, `swap_v2`) is read from
  its two transfers, as the constant-product pools' are: no fee, its output
  less what the balances say the mint withheld (`Needs` of the logs where
  the coin reached the trader's account twice); a route and liquidity are
  then `Needs` of the logs. Its read-back on the bench runs three amounts
  each way and in each mode on every recorded pool.

- **A curve's face whose buys are what moved** (`venues/moonit/src/decode.rs`):
  a trade's `TradeEvent` line gives its leg and fees; a buy whose lines are
  not all there is the same leg from the moves under its call, the
  lamports the trader sent the curve and the two fee wallets (the fees)
  and the coins the curve sent back. A sale without its lines is `Needs`
  of the logs: the curve pays its lamports out of its own account, which
  no transfer says.

- **A curve's face whose trades are both what moved**
  (`venues/boop-fun/src/decode.rs`): a trade's event line gives its leg and
  fee; without its lines a buy and a sale alike are the same leg from the
  moves under the call, as the program pays a sale by transfers out of an
  account it signs for. A create is one record of two calls: the texts of
  the one that makes the coin, the curve and the creator of the one that
  deploys its curve. A curve's move into a pool is not read. Its read-back
  on the bench holds each trade with its lines and without them.

- **A curve's face that reads its trades from their two transfers**
  (`venues/memefun/src/decode.rs`): one `swap` with its way in a byte, and
  a `buy` and a `sell` that name the trader's own accounts. The event's
  line gives the curve's reserves alone, which the curve's trade states
  where the lines are there; the leg is the transfers' with them or without.
  The fees stay in the curve's vault, so a leg lists none.

- **A curve's face whose event states a buy with its fees off**
  (`venues/trends/src/decode.rs`): one `swap`, either way, and the event the
  program logs by calling itself. A buy's leg is what the trader gave, the
  event's amount and its three fees together; the third is a share paid to
  an account the call may name.

- **A pool's face read from its transfers alone**
  (`venues/metadao/src/decode.rs`): a DAO's `spot_swap`, its two transfers
  under the call, the token balances naming the mints a plain transfer does
  not. The output has what a proposal's markets gained in it; the fee, half a
  percent of the input, stays in the vault and is worked out.

- **A market's face that states a sale's worth between its amounts**
  (`venues/rise/src/decode.rs`): `buy` and `sell`, and the event the program
  logs by calling itself, its fee in three parts: the creator's, the team's
  and the floor's. A sale's holders' tax is what is left between what the
  coins were worth, the fee and what was paid; a buy's event states none,
  and it is what the buy moves into the market's reflection vault. A market
  mints and burns its coin, so no reserves are stated.

- **A pool's face that reads its four trades from one event**
  (`venues/sendfun-amm/src/decode.rs`): `buy_exact_in`, `sell_exact_in`
  and their exact-out twins, and the event the program logs by calling
  itself. A buy's leg is what the trader gave, the fees in it; a sale's is
  what it was paid, the fees off. Its reserves after the trade are the
  event's.

- **A launch curve's face that reads its four trades from one event**
  (`venues/sendfun-launchpad/src/decode.rs`): the same four trades and
  event shape as the pools' face, its two fees the creator's and the
  program's; its reserves after the trade are the curve's virtual ones.

- **A curve's face whose sale pays its fee after it**
  (`venues/virtuals/src/decode.rs`): the program's event states two amounts
  and no fee, so a trade is its three transfers. A sale's VIRTUAL goes whole
  to the trader, who pays the fee from it: the leg's output is what is left,
  and the fee is listed.

- **A face that reads its swaps from their transfers**
  (`venues/raydium-v4/src/decode.rs`): the program's line (`Program log:
  ray_log: `, one a call) states a swap's amounts, way and the reserves it
  was priced on, but no pool, mint or account, and its swaps name the
  pool's vaults and not their mints. So a swap is read from the two
  transfers under its call, into one vault and out of the other, the mints
  the vaults' as the token balances say (the face needs the balances); the
  line, where the call's lines are all there, is held to the instruction's
  amounts and way and to what moved, and gives the reserves after it. A
  swap whose lines are not all there is the same leg with no reserves. Its
  tests hold each side to what the vaults' balances moved on each of the
  program's four swaps, of both forms, top level and in a router's call,
  and the reserves after a swap to what the program's next line on the
  pool states it priced on; deposits and withdrawals to the vaults and the
  shares. No pool's creation (`initialize2`) was among the recordings it was
  checked on.
  Its read-back on the bench runs each way and in each mode on every
  recorded pool. The self-check hands such a face the token balances its
  feed carries (`dad_selfcheck::accuracy::balances`), with no decimals.

- **A face that reads its events as calls**
  (`venues/meteora-dlmm/src/decode.rs`): the pools of price bins log each
  swap's `Swap` and `Swap2Evt` events, and each liquidity call's
  `AddLiquidity` or `RemoveLiquidity`, by calling themselves, so they read
  without the logs. A swap's leg is its `Swap` event held to the
  instruction's pair, trader and way and to the two transfers between the
  trader's accounts and the reserves, a host's fee left out wherever it is
  paid (the trader's own account among them); its fees the `Swap2Evt`'s
  parts, in the mint it says. An output of a Token-2022 coin is what the
  reserve sent less what the mint withheld in the trader's account, as the
  balances say (an account no balance names, opened and closed by the
  transaction, held nothing back); where another move of the coin reached
  the same account no line says what was withheld of each, and the swap is
  `Unbalanced`. Liquidity is each event's, of its owner on its pair, held
  to what moved into or out of each reserve under the call; of one mint,
  the side its one amount says; a rebalance, which logs neither event, is
  read from what moved into and out of the reserves. Its tests hold each
  rule on recorded swaps of every form and on recorded liquidity, each
  seen red on itself taken away. The face needs the balances.

- **A face whose swaps without their lines are read from their
  transfers** (`venues/raydium-clmm/src/decode.rs`): the
  concentrated-liquidity pools log a swap's event (`Program data:`), which
  states the pool, the trader's two accounts, the way, what the vaults
  received and sent and what each mint withheld, and the fee; the event is
  held to the instruction and to the two transfers under the call. A swap
  (`swap`, `swap_v2`) whose lines are not all there is read from those two
  transfers, as the constant-product pools' are: no fee, its output less
  what the balances say the mint withheld. `swap` names its vaults and not
  their mints, so the face needs the balances. A route of the program's
  own (`swap_router_base_in`) and a position's liquidity (opened,
  increased, decreased) are read from their events, and without their
  lines are `Needs` of the logs.

- **A curve's face that holds its event to its transfers**
  (`venues/raydium-launchlab/src/decode.rs`): the program logs its events
  by calling itself, so they are there without logs. A swap's event is
  held to the instruction's curve, way and pin, and to the two transfers
  under its call: what the trader's account sent into the curve's vault
  is the input (the event's input is what reached the vault, a mint's
  withheld part taken), what the vault sent is the event's output, less
  what a Token-2022 coin withheld in the trader's account. Its fees are
  the event's four parts in the quote, its reserves after it what is left
  to sell and what was raised, the curve's virtual pair beside it, and a
  status past 0 a complete. A create is read from its event, its texts
  spans of the event's bytes. No migration was among the recordings it was checked on.

- **A face that reads a swap through a second program**
  (`venues/meteora-damm-v1/src/decode.rs`): a swap deposits into one of
  Meteora's vaults and withdraws from the other through the vault
  program, so it is read from what moved under its call and the vault
  program's calls it made: what left the trader's account of the input,
  what reached its account of the output. The event, where the call's
  lines are all there, is held to the output (what the pool's reserve fell
  by, the trader's amount or one atom more) and to the protocol's and a
  host's parts, and gives the fees; its input, which the vault's rounding
  moves, is not held. Without the lines, the same leg with no fee.

- **A face whose event names nothing** (`venues/heaven/src/decode.rs`):
  a trade's line states the amounts, the fee and the pool's reserves
  after it, but no pool, mint or trader, so a trade is read from the two
  transfers under its call, held to the line where the call's lines are
  all there; a standard pool's creation is read from its accounts, with
  its creator's buy. Without the lines, the same leg with no fee and no
  reserves.

  These three faces were checked on every call of their programs in
  recordings of mainnet blocks, each read with its logs and without, each
  side what the trader's accounts moved under the call; the transactions
  kept in the venues' `tests/data/tx` hold them.

- **A face that reads a swap from its two moves alone**
  (`venues/dlmm-pro/src/decode.rs`): the pools of ticks and limit orders
  state each swap in an event they log by calling themselves, whose layout
  no interface of the program states, so a swap (`swap`) is read from the
  two transfers under its call and nothing else: what the trader's account
  sent into one reserve, the input, and what the other reserve sent into
  the trader's account, the output, less what a Token-2022 mint withheld
  there as the balances say. No fee and no reserves. A swap that names a
  referral's account, one that fills in part (`swap_partial_fill`), and
  liquidity are not read: no recorded transaction showed them. Its tests
  hold each side to the transfers of recorded swaps, at the top level and
  in another program's route, and the shapes it does not read to bytes
  changed from them.

- **`crates/decode/tests`**: the tree with and without heights, events, a
  call's lines, every move and its owners, balances, withheld fees, the
  registry's refusals, what a failing call wrote taken back, a decoder not
  handed what it does not have, and the file. The trades (`trades.rs`): an
  aggregator's hops not counted twice, with heights and guessed, nested, and
  a swap beside the route kept; a wallet's swaps that do not chain as trades
  of their own, a split route as one, a fork and a loop a trade a leg with a
  quote side, a round trip's legs marked; a swap between two tokens typed
  by the mint its pool prices, called directly, as an aggregator's hop, and
  over a split's branches in either order, a split whose pools price both
  its mints the sale of the first; a route leg naming its pool given no
  other pool's hop; a position's
  compound booked to the position, not the fee payer; a buy and a sale split
  over a branch no decoder reads booked whole, a tip left out, and gaps off
  the legs' rate or band kept as the legs', the bounds to the atom; the swap
  of a program no decoder reads, its pool paying out first, a Token-2022 fee
  held back, a signer where nothing else tells, a pool's fee in its shares,
  a claim with a lamport fee and a deposit by one owner refused, a receipt
  bought; restatements and dust; a limit order's fill its owner's, an agent
  of its own call only; hand-offs to and from a router's account, less a cut
  on either side and over two swaps, a route's legs all one wallet's with a
  branch or a pool paid by the swap before, none from a signer, between two
  wallets or for two whose orders one account fills,
  to an account no one signed for or from another program's vault; the main trade the payer's; funding and
  holder edges; the accounts emptied into a wallet, each withdrawal and close
  at its own accounts, a wrapped-SOL account filled by a transfer (checked
  or plain) or of another mint none, the funder by the account's lamports
  before, the payer of the most in all, a seeded create's payer, between
  equal payers the top-level one, a candidate only into an account a
  transfer would fund. Each rule is seen red on its own taken away. Generated proofs feed the file reader 20,000 inputs, the walk, the
  transfers, a decoder that asks for everything and decoders that write legs,
  hops and agents of any bytes 4,000 transactions of every shape, and the
  trades 4,000 more of a swap's shapes (routes, venues, programs no decoder
  reads, balances near the most they hold); none panics, and every trade
  stands on legs of its own wallet, none in two trades.
- **`perf/tests/decode.rs`**: what reading a transaction allocates, held to
  0 once warm, and what a scratch takes to warm.
- **`conformance/src/decode.rs`**: a `Tx` of the bench's own run, the
  venue's program executed with its inner calls and heights, logs and
  balances, on a swap of three venues. Held to it: each call's caller is the
  one the runtime's heights say, and the same from the logs' depths with the
  heights taken away; every move under the swap is for the swap's call; each
  token account's amount moved as the transfers say; each payload is the
  bench's own reader's; the swap's events are under its call. These swaps'
  calls are one level deep: a tree deeper than that is held by the crate's
  tests on made-up programs, not on a venue's. And a route through two
  venues in one transaction, SOL to USDC on one and the USDC to a coin on
  the other, read back with no decoder by a build that prices in SOL and
  USDC: each swap is read from its program's transfers as the trader's leg,
  to the atom of each quote (the second venue pays the coin out before it
  takes the USDC in, and is read the right way round), and the two legs are
  one trade, the trader's buy of the coin for the SOL, with no route.
- **The face of a pool program that prices on what its pool tracks**
  (`venues/meteora-damm-v2/src/decode.rs`):
  its tests on transactions mainnet ran, each rule seen red on itself taken
  away: each side what left the trader's account and what reached it, on a
  mint that withholds a Token-2022 transfer fee what the withholding left (a
  route through such a mint, an account that held none before and none
  after), a referrer's share a fee with its recipient, the reserves after a
  swap what the pool tracks once it is applied (a zap's add after its swap
  states them plus the add), liquidity what moved between the owner and the
  pool (a removal of a mint that withholds what reached the owner), and each
  event held to its instruction. Its read-back on the bench
  (`conformance/tests/decode_meteora_damm_v2.rs`): on every recorded pool a
  swap each way with its input pinned and one with its output pinned, the
  mint that withholds among them, each read back by the decoder alone as
  what the quote said, to the atom, its fees the fee the quote states in the
  quote's mint, and its reserves after what the pool's account tracks once
  the program has run it. Not run on the bench: liquidity, creates, and a
  swap that pays a referrer. Its rows in `perf/tests/decode.rs`: nothing
  allocated, read or derived once warm.
