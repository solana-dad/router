# Swaps of a feed's pool frames

`swaps.jsonl` holds one swap a line: a swap mainnet ran on a pool of this
venue, as solana.dad's pool feed (`poolSubscribe`, frames v2) carries it.
The frames are the ones its decoder wrote of the transactions its quote
tests hold (solana.dad `services/tape/pool/tests/quote_dbc.rs`, written
out with `DAD_ROUTER_RECORDS` set), and each line is:

| Field | What |
|---|---|
| `name` | the transaction's file in those tests |
| `frame` | the swap's frame, as the feed writes it, byte for byte |
| `before` | the pool's state before the swap, in the frame's shape of a state: its price and the quote it tracks before (`snap/`: the curve's account read before it; `seq/`: the curve's previous frame), and its vault of the coin where the frame states it |
| `clock` | the transaction's slot, block time and epoch |
| `input`, `amount`, `mode` | the swap: the mint given, and the amount the trader named |
| `program` | what the program paid for an exact input or took for an exact output, as the transaction shows it |
| `dadQuote` | what the feed's earlier quoting code (solana.dad's `dad-quote`) answered on the same state: an `amount`, or the label of its `refusal` |
| `accounts` | the accounts a quote reads besides the frame, each by its id in `accounts.json` |

`accounts.json` holds those accounts by id: the address, the owner and the
bytes in hex, as mainnet held them when the transactions were recorded: each curve's config and its account as a holder of it had it before the swap (the dynamic fee's tracker replayed from the curve's creation where the tests follow a curve from it, the base it tracks set out of the way); and the curves' mints, which those tests did not hold, read on 2026-12-12 at slot 480,622,826.
