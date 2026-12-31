# What a provider says

The router reads the chain from a provider through two sources, and knows
nothing else of who serves them:

- a **feed** streams what the chain writes: accounts, transactions, slots,
  block meta, and the holes it knows of. Any Yellowstone gRPC endpoint is
  one;
- a **reader** answers questions: accounts by address, the keys a block
  wrote, a program's accounts by their bytes, a mint's pools, the latest
  blockhash, priority fees. Any JSON-RPC endpoint is one.

The types and traits of both are in `dad-source`; the crates that speak to
an endpoint implement them. This page says what the router needs of a
provider, what it does with more, and what it does without.

## The baseline

A provider says at start what it can do beyond the baseline: a feed asks
its endpoint's version, a reader its endpoint's discovery call, or a
setting says it. Whatever it does not say is off. The router never looks
at a host name to decide what a provider can do.

With every extra off a router quotes, builds and stays ready under the
light profile. The full profile needs one of them, `transactions`: its
vaults reach it through the feed's transactions alone, and it refuses to
start on a feed that did not say it streams them. Every other extra
makes something cheaper, faster or checked, and has a way without it.

**An endpoint that does not say.** A gRPC endpoint says what it streams
in the answer to its version call. One whose call fails, or answers
something that is not a version, said nothing: the router takes the
baseline, which is the safe reading and may be less than the endpoint
does. `feed.transactions = true` states that the feed of record streams
transactions (`false` that it does not, whatever it says), and
`feed.max_keys` the addresses one subscription takes
([the settings](settings.md)). A stated ability is the operator's word:
a full profile on a feed stated to stream transactions that streams
none follows no vault. The start cannot see it; readiness warns
`transactions_unseen` once the feed pushed accounts of the venues'
programs for 60 s and no transaction ([readiness](readiness.md)). Only
what the feed pushed is counted: the node's reads, which come with no
transaction on any feed, are not, and a cluster where nothing trades
pushes no such account.

| Ability | With it | Without it |
|---|---|---|
| `gap_notice` | a hole the stream lost is the range it names | a hole is found from a detach or a slot whose parent was never seen |
| `write_order` | the writes of one slot are ordered by the stream | at one slot the last write to arrive wins, counted |
| `cause` | a write names its transaction | every write is a boundary; the accuracy check abstains |
| `from_slot` | a new session replays from a slot, and a reconnect loses nothing | a reconnect is a hole, repaired |
| `slot_parents`, `dead_slots` | lost and dead slots are known | a dead fork's write stays until written over; a warning says so |
| `block_meta` | the blockhash comes with the stream | it is read every 2 s |
| `blocks` | a hole is repaired by the keys its blocks wrote | what is held is read again, freshest first |
| `retry_after_ms` | a limited answer may use a provider-specific millisecond header | `x-dad-retry-after-ms` if present, then the standard header's seconds, else one second |
| `program_scan`, `market_lookup` | another way to discover pools of a mint | derived pools and the local directory still work |
| `transactions` | vault balances, the lost-write check, the self-check | the light profile follows vaults by address and those checks are off; the full profile cannot follow its vaults and refuses to start ([the profiles](profiles.md)) |
| `trade_feed` | decoded trades for the self-check | the feed's own transactions |

And three numbers: the keys one subscription takes (`max_keys`, 1,000 in
the baseline), the owner filters it takes (`max_owner_filters`, one until
more were accepted), and the largest message the stream sends
(`max_message_bytes`, 64 MiB). Where every feed takes each owner filter
the venues ask and three more, a full profile asks also for every mint
of the two token programs (82 bytes and initialized, or a Token-2022
mint with extensions, each by bytes a provider compares): a supply a
burn the feed does not stream moved comes as the mint's write, and a
mint held long is no longer read again where a transaction moves its
tokens. Merged, the filters would be a token program's every account:
past what a feed takes, no mint is asked. A provider may also list its own error codes
that are worth asking again (`retry_codes`); without them only a transport
error, a timeout and a server error are.

## Discovery and extensions on the wire

The JSON-RPC reader calls `rpc.discover` once at startup. It reads the
OpenRPC document's `methods[].name`: `getBlock`, `getProgramAccounts`,
`getMarket` and `getBlockStats` enable their corresponding abilities. If the endpoint
answers that discovery is unavailable, the standard reader still starts.
solana.dad answers it on mainnet, keyed or keyless, with the DAD methods
the origin serves and the caller's plan allows, `getMarket` among them:
the market lookup is on with no setting. Its document does not list the
standard Solana methods, so `program_scan` stays off there, as on an
endpoint without discovery; blocks are asked for, there and on an
endpoint without discovery, with one `getBlock` of the first slot at the
start (`rpc.blocks = none`). A plan without DAD methods gets an
empty list, and devnet and testnet do not serve discovery.
`rpc.market_lookup = true` enables only the market lookup on an endpoint
that serves `getMarket` but not `rpc.discover`, `rpc.blocks = true`
the repair by blocks with no block asked at the start, and
`rpc.block_stats = true` the chain's price
from each block's prices on one that serves `getBlockStats` without
naming it, and `rpc.program_scan = true` the scans (a coin never seen,
the census of a quiet venue's pools at the start) on one that serves
`getProgramAccounts` without naming it.
`false` disables the lookup even if advertised, and `none` (the default)
uses discovery. No setting is needed for ordinary account, blockhash and
priority fee reads.

For a mint the router does not know, the reader asks for just the `pools`
section, with `market` set to the mint, `kind` to `"spot"`, `include` to
`["pools"]`, and `poolsLimit` to `32`. The reply is `result.pools`,
with `settled`, `truncated` and `pools`. Each usable row names `pool`,
`venue` (one of the installed module's spellings: its machine-readable
name, its label or one of its aliases), `baseMint`, `quoteMint`, and at
least one of `pos` and `closurePos`. Known vault and
config addresses in `closure` can save a round of reads. No decoded state,
config bytes, prices or build instructions from this response are used.
The normal chain reads and local checks still decide whether to quote and
build. Partial replies can supply hints, but a partial result with no
usable pool is not an empty market to remember. The lookup uses one
immediate-lane attempt within the cold request's budget. A provider need
not offer it: derived pools, the directory and supported scans are still
available.

The Yellowstone reader calls `GetVersion`. The response text is JSON
with `version`; providers may advertise `extra.abilities.gap_notice`.
An in-band notice works even on versions that do not advertise it: a
`SubscribeUpdate` Ping with exactly one filter label
`dad-gap:processed:<first>:<resume>` announces the inclusive range of
slots that may be missing. `dad-tx-gap:processed:<first>:<resume>`, sent
to a stream that asks for transactions, announces the same of its
transactions: the router reads it as a hole too, since the balances of
the vaults it follows come with them. The router follows `processed`;
other labels, other commitments and malformed ranges remain ordinary
pings. The notice uses the same repair path as a detach. On JSON-RPC, a 429 carrying
`x-dad-retry-after-ms` likewise says its ability in-band: the exact header
is honored without discovery and within the usual wait cap.

The service does not silently forward `getQuote` or `buildSwap` when it
cannot answer locally. Those methods do not establish this router's
program and pool checks or apply all its request options, and the reply
would not be a local quote or build. Self-check uses the Yellowstone
transactions by default. An embedding can give it a decoded fill through
`Router::provided` when it has exact amounts and a transaction identity;
the service does not start a separate decoded-trade subscription.

## Sending and tracking, outside the router

The router never signs and never sends: a client signs the transaction a
build answers (`swapTransaction`, or its own from the instructions) and
sends it through a provider. On any JSON-RPC endpoint that is
`sendTransaction`, and the landing is followed with
`getSignatureStatuses`. A provider may do more, and solana.dad does,
with methods it documents:

- `sendTransaction` takes the transaction as it is signed (no tip added,
  no re-signing, no bundle unless `sendBundle` is asked) and writes it to
  the slot's leaders as well as to the endpoints it relays to;
- `getSendReceipts`, by the signatures a client sent (up to 64), answers
  each send's receipt: when it was received and accepted, the slot and
  leader it aimed at, and, once seen, the slot it landed in;
- `getTransactionTape`, by a signature, answers the trades its decoder
  reads in the transaction (each swap's pool, amounts and wallet), the
  check of what a cycle paid against what was quoted.

## What the router asks a feed for

One subscription, from what the registered modules declare:

- accounts by owner, each owner with the leading bytes of the accounts its
  module reads, or with their length where they have no leading bytes of
  their own;
- accounts by address: the clock and rent sysvars, the `swap` program's
  config and program data, each program and its data, guarded mints, and
  the pools of a light profile;
- the successful transactions that name a registered program.

The subscription changes while the feed runs; the feed follows it. A feed
pushes into the router in the stream's own order, on its own thread, and
waits where the router takes nothing for now.

## How a reader is paced

One pacer for each endpoint, shared by every caller of it, holds a budget
of calls a second (120 unless a setting says otherwise): a bucket that
fills at that rate and holds one second of calls. A call goes on one of
two lanes:

- **immediate**, for a request somebody waits on: it never waits and is
  never asked again. It takes a call at once, into debt if the bucket is
  empty, as far as one second of calls and four calls at least (a
  request for a coin not held reads, asks the lookup, then reads what it
  found: one call a second alone would lend one); past that, or while
  the provider asked to wait, the request is told the provider is busy.
  A request's read of pools the router does not hold is the exception:
  refused so, it goes on on the background lane, the request waits for
  it within `request.cold_ms`, and past that it runs to its end, so
  that the next request finds the pools read;
- **background**, for work nobody waits on: it waits for a whole call in
  the bucket, for the end of a wait the provider asked for, and for 100 ms
  after an immediate call found the bucket short. A block that fails is
  asked again up to six times in all, 250 ms after the first failure,
  doubling to 4 s.

A rate-limited answer closes the pacer for both lanes, for as many
milliseconds as `x-dad-retry-after-ms` (or a provider-specific header
when configured) says, else the standard header's seconds, else one second,
and never longer than 4 s, the longest wait between two attempts of a
background block, whatever number the header carries. Then calls ask
again, while the blockhash and the repairs keep moving, where a long wait
asked by a provider, or by anything between it and the router, would
stop them. The bucket does not fill while the pacer is closed: it reopens
with one call and goes at the rate, so the calls that waited do not go a
second of them at once. A provider that answers every call so, 50 ms
later, gets six calls each time the pacer reopens at 120 a second (the
first, and those that go at the rate before its answer comes): 84 in a
minute after the first second's. A shorter wait asked later never
shortens one already asked. A call taken and never sent, its reading
dropped, is given back.

## What a reader answers

Each account comes with the slot of its own read. Only an account the
provider says is not there is absent: an answer that lacks one is an
error, never an absence. A reader's error says whether asking again may
help: the pacer refused (`busy`), the provider is limited and for how
long, no answer in time, a failure worth asking again, an answer that is
no answer, or a call the provider does not offer.
