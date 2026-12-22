# Accounts recorded from mainnet

The bytes of accounts as mainnet held them, copied from the conformance
bench's cases (`conformance/cases/saber-<name>/accounts/`) as its `record`
tool read them, each case in one call at its slot: the pool, its vault of A
and of B, and its admin-fee accounts of A and of B.

| Name | Pool | Slot | What it is |
|---|---|---|---|
| `usdc-usdt` | `YAkoNb6HKmSxQN9L8hiBE5tPJRsniSSMzND1boHmZxe` | 483,925,711 | USDC against USDT, 198,013 and 828,488, the amplification ramped down from 8,000 to 5,000 and over; a fee of 1 in 10,000, none of it the admin's |
| `imbalanced` | `NorjjEePhxfwLF4vZjUHCrVVKLzQjEEGQFd3wgjEJmh` | 483,925,830 | 992,300,016 of a coin against 0.67 USDC, an amplification of 50: from the coin side Newton's method takes all 256 turns for the invariant |
| `sol` | `BERTH9caDT1mFBvne1h5hHdE58vxuAVuvh5rs43AYn9r` | 483,925,887 | 946,440,980 of a coin against 0.000338 wrapped SOL, nine decimals each |
| `paused` | `CASNrsSdASV1eyEca4mnEwhMqjANkyRLnF5kEGoorBX2` | 483,925,940 | a paused pool of a coin against USDC |
| `nine-decimals` | `DouVMTbFTjafGAvXjUUZ2hZZbcGFsYXhH5x7GejyQmjT` | 483,925,995 | 151,352 against 132,127 of two coins of nine decimals, an amplification of 1,000 |
| `amp-one-high-fee` | `8uBqLjfRrwKxDG92nxDVGbkhbsZfaBqJ8Y2wJoXuHmHU` | 483,926,049 | a billion a side at an amplification of one, a fee of 6 in 100 and half of it the admin's |
| `eight-decimals` | `RajgMbScQbqqrdJfR2rxfHJiTiY5b6bJ2tTXiF4aPxy` | 483,926,110 | 100,531 against 72,770 of two coins of eight decimals, an amplification of 750 |

A file is `<name>-<account>.bin`: `pool`, `vault-a`, `vault-b`, `admin-a`,
`admin-b`. `cases.in` lists each pool with its accounts' addresses and owners
and the clock of its slot.

## What the program answered

`swaps.in` is the swaps asked of Saber's own program on these accounts in the
conformance bench (`a_swap_pays_what_the_module_quoted_to_the_atom` prints
them), at a slippage of zero, sixteen a pool that trades: each way, from an
atom to 5 · 10¹³. Each row is what reached the recipient and the fee the
module stated; `no_depth` where the module has no number and the program
refused the swap; `unsupported` where the swap would burn more compute than a
transaction gives it.
