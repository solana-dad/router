# Swaps of a feed's pool frames

`swaps.jsonl` holds one swap a line: a swap mainnet ran on a pool of this
venue, as solana.dad's pool feed (`poolSubscribe`, frames v2) carries it.
The frames are the ones its decoder wrote of the transactions its quote
tests hold (solana.dad `services/tape/pool/tests/quote_pumpswap.rs`, written
out with `DAD_ROUTER_RECORDS` set), and each line is:

| Field | What |
|---|---|
| `name` | the transaction's file in those tests |
| `frame` | the swap's frame, as the feed writes it, byte for byte |
| `before` | the pool's state before the swap, in the frame's shape of a state: the vaults before as its event states them (`pre`), the quote less the coin creator's fees, and the virtual reserve that makes their sum the event's price reserve |
| `clock` | the transaction's slot, block time and epoch |
| `input`, `amount`, `mode` | the swap: the mint given, and the amount the trader named |
| `program` | what the program paid for an exact input or took for an exact output, as the transaction shows it |
| `dadQuote` | what the feed's earlier quoting code (solana.dad's `dad-quote`) answered on the same state: an `amount`, or the label of its `refusal` |
| `accounts` | the accounts a quote reads besides the frame, each by its id in `accounts.json` |

`accounts.json` holds those accounts by id: the address, the owner and the
bytes in hex, as mainnet held them when the transactions were recorded, the mints with the supply the swap's event states (the mint of `JCcPanFZ2kxJ2BRwcgr1mMS5kmTCMsTof1au4DJapump`, which those tests did not hold, read on 2026-12-12 at slot 480,619,250 and given the supply its swap's event states). The pool's account carries the creator rate the swap was charged (`creator_fee_bps`), and its mayhem flag where a frame leaves it out.
