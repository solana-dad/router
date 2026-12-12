# Accounts recorded from mainnet

The bytes of accounts as mainnet held them (`getMultipleAccounts`, `base64`,
commitment `finalized`): eighteen curves, each with its config, its two
mints and its vault of the coin, read in one call each at the slot of its
row. They are the curves of the conformance bench's cases, copied as that
bench recorded them.

| Name | Curve | Slot | What it is |
|---|---|---|---|
| `dynamic-fee` | `FqLxggcrgbstMa2nMJi5mkQnKSYGZqDmnrG1j3qy7ZG9` | 470,556,710 | a dynamic fee over an exponential schedule, three segments, its accumulator above zero |
| `dynamic-fee-token-quote` | `8HDBG7CX3bnDeh9q6ewYVVpxUmBvCZvg5e2vMKx2iipq` | 470,557,295 | a dynamic fee over a flat 1%, quoted in a token, its last swap seconds before |
| `four-segments` | `GdDHcmy8SgmRWFvWQRvT9Rr7e8kmDxUsG3apvi4cwaL9` | 470,556,964 | quoted in a token of eight decimals, four segments, a linear schedule that has run out |
| `migrated` | `ELQKKJXbyqrmyzSFEiWGFrCFa3TcGXVD15bbiA7pzD6n` | 470,563,083 | migrated to DAMM v2 under the config whose fees the curve's config writes; a coin under Token-2022 |
| `migrated-damm-v1` | `CbnzbNtuGTNgwy4p5SH413RqCMSeVApUtDuJd5ZYphJE` | 470,563,683 | migrated to Meteora's first constant-product program |
| `migrated-fixed-fee` | `2uzdF3MvGRsvG3ARwivs7r61and2W3rxUsUjxU2aw3wC` | 470,563,289 | migrated to DAMM v2 under a config of a fixed fee (option 4) |
| `migrated-token-quote` | `2tcNDfrWx986t6p36BVFxQFg3EwJnaYc6c5wxP93CEAQ` | 470,563,479 | migrated to DAMM v2 under a config of a fixed fee (option 1), quoted in a token |
| `near-threshold` | `34i85uiTq7njT3PMeWCGd6WJyDPGRmJbuoE4mPAxKdLn` | 470,553,985 | the same kind, a hundredth short of its migration |
| `output-token` | `5crxgzUyNKXUghP8KrLwNQ3wUVASnVoyH7XCzUsBT75y` | 470,553,020 | a coin under Token-2022, the fee taken from what a swap pays out, three quarters of the way to its migration |
| `schedule-exponential-slot` | `FwGqTUvjQUN5vNSrK6DHdZktCLiwud3kajJwb3dDvX5D` | 470,556,064 | an exponential schedule counted in slots |
| `schedule-exponential-time` | `FbXqsNU9w3g7BE1PzmQ5bz5CoiWBavrThoiSnuNc6g9f` | 470,556,387 | an exponential schedule counted in seconds, from 97% |
| `schedule-linear-slot` | `35CN6VjG8xin8ZauxMyEFxRoonqfHoyZFVjSKxtJPdwu` | 470,555,435 | quoted in USDC, a linear schedule counted in slots, from 90% |
| `schedule-linear-time` | `zB6e3CUE83ngJCeoka8va797Xc7pmbpRAfx4Uu3zQ56` | 470,555,742 | a linear schedule counted in seconds, from 99% |
| `sixteen-segments` | `BLvL63FnzZc4JQvh469HJQsGnuAcFw7fZwYPkoxvVcBi` | 470,554,018 | sixteen segments, the creator's share 47% |
| `sol` | `HMULoHUFuAdgYvUyaPbKzBFP3ScGfqvwCcKBu961HhmT` | 470,551,491 | quoted in wrapped SOL, a flat 2%, the fee in the quote, one segment |
| `token-2022` | `CYz8ovdVwmpJKE3dKcASB7GCBNuJ1PFWWYxLR3HBpw5w` | 470,554,579 | a coin under Token-2022 with 2.9 kB of metadata, the fee in the quote |
| `usdc` | `2wvUcq9KrGo6AuvKcNQxUHHtFyzk15o4U2TCZhcc7ari` | 470,553,663 | quoted in USDC, a flat 0.5%, all of the trading fee the creator's |
| `vesting` | `23VT8iRDQn6rwraR5Dcz2GX8kw6pbgqHYAdB1hKF3ZU5` | 470,554,915 | a config that locks coins for the creator after the migration |

A curve is `pool-<name>.bin`, its config `config-<name>.bin`, its vault of
the coin `vault-<name>.bin`, and a mint `mint-<its address>.bin`, once for
every curve that has it. `cases.in` lists each curve with its accounts and
says which token program owns each mint.

## What the program paid

`swaps.in` is 1,956 swaps asked of the venue's own program on these
accounts in the conformance bench, at a slippage of zero: 1,292 it ran at
the module's answer, to the atom of what left the trader and of what the
recipient received, and 664 the module has no number for. Each row names
its curve, the bytes written into its accounts before the swap (none for
the curve as recorded), the clock, the direction, the mode (an input
pinned, a partial fill, an output pinned), the amount, and what the
program took and paid with the fee the module stated, which the bench
held to the curve's own counters.

The bytes written are states the recorded curves do not have:

- a schedule's start, the eight bytes at 296 of the curve, set to the
  bench's own point, so that a schedule that has run out starts over, with
  the clock moved through its periods, and to a point before it;
- a rate limiter, written into the config's base fee (its mode at 130, its
  cliff at 104, its three factors at 128, 112 and 120) with the curve's
  start at the bench's point: no curve found on chain has one;
- what the curve tracks of the quote, the eight bytes at 240, set to the
  quote it migrates at and to an atom under;
- the balance of the curve's vault of the coin, the eight bytes at 64 of
  that token account, set to what the buy that completes the curve must
  leave in it and to an atom less.

The rows of a dynamic fee move the clock only.

## What the program left

`after.in` is 121 of those swaps with the curve's account as the program
left it: one each way and in each mode on every curve that trades, the
fourteen partial fills that complete a curve among them, and on the two
curves with a dynamic fee five swaps in a row with the clock moved between
them by none, 9, 10, 119, 120 and 220 seconds, each priced on the account
the swap before left.

`swap-row.bin` is the 96 bytes of this venue's row in the config of the
`swap` program's reference deploy (the tenth row of
`6FnGsVD12kgwbjhdcqwVZZ2s53FXiTmj6hmt9nms4bww`, from byte 992).
