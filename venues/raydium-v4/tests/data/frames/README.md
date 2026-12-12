# Swaps of a feed's pool frames

`swaps.jsonl` holds one swap a line: a swap mainnet ran on a pool of this
venue, as solana.dad's pool feed (`poolSubscribe`, frames v2) carries it.
The frames are the ones its decoder wrote of the transactions its quote
tests hold (solana.dad `services/tape/pool/tests/quote_raydium_v4.rs`, written
out with `DAD_ROUTER_RECORDS` set), and each line is:

| Field | What |
|---|---|
| `name` | the transaction's file in those tests |
| `frame` | the swap's frame, as the feed writes it, byte for byte |
| `before` | the pool's state before the swap, in the frame's shape of a state: the reserves before, as its `ray_log` states them (`pre`), and no vault |
| `clock` | the transaction's slot, block time and epoch |
| `input`, `amount`, `mode` | the swap: the mint given, and the amount the trader named |
| `program` | what the program paid for an exact input or took for an exact output, as the transaction shows it |
| `dadQuote` | what the feed's earlier quoting code (solana.dad's `dad-quote`) answered on the same state: an `amount`, or the label of its `refusal` |
| `accounts` | the accounts a quote reads besides the frame, each by its id in `accounts.json` |

`accounts.json` holds those accounts by id: the address, the owner and the
bytes in hex, as mainnet held them when the transactions were recorded. The pool's account is the one its terms (fee, status, opening time) are read from.
