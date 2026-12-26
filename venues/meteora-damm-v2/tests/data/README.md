# Accounts recorded from mainnet

The bytes of accounts as mainnet held them (`getMultipleAccounts`, `base64`,
commitment `finalized`): sixteen pools, each with its two mints, read in
one call each at the slot of its row. They are the pools of the conformance
bench's cases, copied as that bench recorded them.

| File | Pool | Slot | What it is |
|---|---|---|---|
| `pool-both-token.bin` | `6eDCmXHEFWY3p34Bdav25smYDUAeGyBuACJwg2hnSzKt` | 469,231,985 | the fee taken from the output, a flat 0.12% |
| `pool-compounding.bin` | `DCyrA6dumbKmSZk77cWv1wfZfjtBDYQjLjoHwvBxK3U1` | 469,232,733 | a compounding pool, a flat 1.5%, opened by slot |
| `pool-compounding-dynamic.bin` | `HDAJWw525ARjH4yKabjMSLFVAkAyLwxwVxiyY2XjCzJy` | 469,232,792 | a compounding pool with a dynamic fee |
| `pool-compounding-price-schedule.bin` | `9nScc7xkdzyawXA64cnamkFo7asCMDXKGqNQpsX1WPtp` | 469,232,851 | a compounding pool with an exponential schedule in price |
| `pool-dynamic-fee.bin` | `FZNZd36wTi2ckDu15oSnod1462PRnzMZZ37dfYvtp6DY` | 469,232,905 | a flat 50% and a dynamic fee, its accumulator above zero |
| `pool-fee-99.bin` | `AXFpUBYmVd3yxnnUnqwwHHLPfVvo1s67i2qZvabsKxzo` | 469,233,012 | a flat 99%, token a under Token-2022 |
| `pool-high-fee.bin` | `CYjXEVDTBfb21r3DLYAXgziUKc4V13viQBz3atxR5E2d` | 469,231,942 | a flat 50%, and a vault of token b that holds more than three times what the pool tracks |
| `pool-only-b.bin` | `5nHC4FpH6qopR1HVoqTpPwMD6uNjV5XN9y8wtkVYU3Br` | 469,232,667 | the fee taken in token b, a flat 1.01% |
| `pool-price-schedule.bin` | `3ioDsTFU18uxoGgMMjud6TztkVw72uQapDdBJES42PPK` | 469,233,311 | a linear schedule in price, the fee in token b |
| `pool-price-schedule-both-token.bin` | `2owmkibn5fX7Z5GojaP8deFTv37oY5gXJJ5Xy5q4aSe7` | 469,233,367 | a linear schedule in price, the fee from the output, token a under Token-2022 |
| `pool-rate-limiter.bin` | `HVtnQvWv1qWPbZupX7k1ux2vo8TVX8sVsGWz98ck8iSW` | 469,233,431 | the rate limiter, a dynamic fee, and a mint that withholds a transfer fee |
| `pool-schedule-exponential-slot.bin` | `9i6kUh83PnqZH3YyMcYQC6azpR7jHYyDazc6sGN4cQpE` | 469,233,066 | an exponential schedule counted in slots, on a pool capped at 50% |
| `pool-schedule-exponential-time.bin` | `HYwFN737udhYYpWGEraqts7XJPtghv87E3dWoiZzRdiR` | 469,233,129 | an exponential schedule counted in seconds |
| `pool-schedule-linear-slot.bin` | `DJ1CzJKkTxTdue7amStmkNzGJUbCuGVEpuXmmdeLEDhA` | 469,233,196 | a linear schedule counted in slots |
| `pool-schedule-linear-time.bin` | `5HfWRGpS3327gCmNqi5m7babEGuVWfSBkqLZKAB27XWE` | 469,233,256 | a linear schedule counted in seconds, no dynamic fee |
| `pool-transfer-fee.bin` | `EMUTNztd1PoLLGksyS54fJ7K3cLe1pZpQxWTjpnsmidV` | 469,232,956 | token a is a mint that withholds a transfer fee |

`pool-partial-fill.bin` is a pool as one swap found it, not as mainnet held
it when it was read (`BnC3GXLYsRT7K9TKrSQ3kpk1Czq22mAAh4XHdaN5cqwW`, slot
486,296,000, its liquidity taken out by then): its liquidity, its price and
the amounts it tracks (offsets 360, 456, 680 and 688) are those the pool's
own events state before the swap of slot 486,233,525. Its transaction names
other modules, so it is in `conformance/transactions/meteora-damm-v2/`, and
`crates/modules/tests/calls.rs` judges the one on the other.

A mint is `mint-<its address>.bin`, once for every pool that has it.
`cases.in` lists each pool with its mints and says which token program owns
each.

## What the program paid

`swaps.in` is 870 swaps the venue's own program ran on these accounts in the
conformance bench, at a slippage of zero: 791 it paid, and 79 the module
has no number for. Each row names its pool, the bytes written into the
pool's account before the swap (none for the pool as recorded), the clock,
the direction, the mode, the amount, and what the program paid or took with
the fee the module stated, which the bench held to the pool's own accounts.
The program was its build of slot 457,080,014, but for the five swaps that
give token b inside the rate limiter's window, which are of the build of
slot 484,841,442: the one before charged them by their size.

The bytes written are states the recorded pools do not have:

- a schedule's start, the eight bytes at 472, set to the bench's own point,
  so that a schedule that has run out starts over, with the clock moved
  through its periods;
- the price a schedule in price counts from, the sixteen bytes at 152, set
  so that the pool stands at a chosen step.

`swap-row.bin` is the 96 bytes of this venue's row in the config of the
`swap` program's reference deploy (the eighth row of
`6FnGsVD12kgwbjhdcqwVZZ2s53FXiTmj6hmt9nms4bww`, from byte 800).
