# Works everywhere, more on solana.dad

The router runs on any provider: any Yellowstone gRPC endpoint as its
feed, any JSON-RPC endpoint as its reader. Nothing in it needs
solana.dad, and it never looks at a host name to decide what a provider
can do: a provider says what it offers, and what it does not say is off
([what a provider says](providers.md)).

solana.dad is where the defaults point, and it offers a few things a
standard endpoint does not. Each one makes the router cheaper, faster or
better checked; none is needed for a right answer.

## On any provider

- **Quotes and builds**, under either profile, from the standard methods
  alone: accounts by address, the latest blockhash, priority fees.
- **The light profile** on any gRPC feed: a few coins, followed by
  address.
- **The full profile** on any gRPC feed that streams transactions. One
  that does not say it does is stated with `feed.transactions = on`.
- **Sending** is yours, through any provider: the router builds the
  transaction and never sends it.

## What solana.dad adds

| What | What the router does with it | Without it |
|---|---|---|
| A public JSON-RPC endpoint, `https://solana.dad`, with no key, one call a second | the default reader: the [quick start](quick-start.md) and the proofs' fetch need no sign-up | any other endpoint, in `rpc.url` |
| `getMarket`, the pools of a coin in one call | a coin never seen is found with one call; the pools it names are still read from the chain and checked by their modules before one is quoted | the pools each coin derives, the directory of pools, and a provider's program scans where it offers them |
| The gap notice on its gRPC feed | a hole in the stream is the range of slots the feed names | a hole is found from a broken stream or a slot whose parent never came |
| The exact wait on a limited answer, `x-dad-retry-after-ms` | the reader waits as long as asked, in milliseconds | the standard header's seconds, else one second |
| `getBlockStats`, each block's priority prices | a build that delegates its priority fee (`"auto"`) pays what is ahead of nine in ten of a typical block's transactions, read from the newest 150 blocks | the 75th percentile of the recent prioritization fees of three accounts: each slot's least, mostly the floor |

solana.dad answers `rpc.discover` with the methods it serves, `getMarket`
and `getBlockStats` among them: the market lookup and the price of a
delegated priority fee are used with no setting. The gap notice and the
exact wait are read in the stream and the answers themselves.
solana.dad serves `getBlock` as well, which its discovery does not name:
the router asks for one block at its start and, given one, repairs a hole
in the feed by its blocks instead of reading the whole store again.
`rpc.blocks = true` states it and spares that call.

Beside the router, for what a client does with the transaction it signed,
solana.dad's `sendTransaction` writes it to the slot's leaders as well
as to the endpoints it relays to, `getSendReceipts` says what became of
each send, and `getTransactionTape` reads the trades a landed transaction
made ([sending and tracking](providers.md#sending-and-tracking-outside-the-router)).

## Settings for solana.dad

With a solana.dad key that carries a gRPC plan:

```text
[feed]
url = https://grpc.solana.dad
# where the plan streams transactions: the full profile needs them
transactions = on

[rpc]
url = https://rpc.solana.dad
calls_per_second = <what the plan allows>
blocks = true
```

and the key in the environment, the same for both: it goes as `x-token`
to the feed and as the last segment of the address to the reader.

```sh
DAD_ROUTER_FEED_TOKEN=<your key> DAD_ROUTER_RPC_TOKEN=<your key> \
DAD_ROUTER_SETTINGS=router.conf target/release/dad-router
```

With no key, leave `[rpc]` at its defaults: the public endpoint, one call
a second.
