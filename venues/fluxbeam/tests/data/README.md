# Accounts recorded from mainnet

The bytes of accounts as mainnet held them, copied from the conformance
bench's cases (`conformance/cases/fluxbeam-<name>/accounts/`) as its `record`
tool read them, each case in one call at its slot: the pool, its vault of A
and of B, and its two mints.

| Name | Pool | Slot | What it is |
|---|---|---|---|
| `deep` | `EQm1psseU8cLBaDvAY46Twz5JTLU1FQixQqU3U1B9i3A` | 476,521,658 | 92 SOL against a coin of Token-2022 whose transfer fee was 2% and is nothing from its newer epoch on; fees of 20 and 5 in 10,000 |
| `nearly-empty` | `BrN7ofhsXUQxGW5KRGNiyjqU3q2WpQnqRyeovGpnwur8` | 476,522,182 | an atom of SOL and none of its coin, its fee account closed: no swap either way |
| `no-sol` | `3zRQPrrvXPL9rJnKnb3nhGfHowzv12Bk2FCJLCjTMeyD` | 476,522,248 | two coins and no SOL, B of Token-2022 withholding 1% of a transfer |
| `owner-fee` | `2SmyZMHEYk1qsACVVHH7Bjrtn6Yn693RUBPVeM6CE9qY` | 476,522,040 | 0.13 SOL against a coin of Token-2022, the owner taking 99 in 100 of every swap |
| `spl-pool-mint` | `GiCkAkXFcXfJK1u7J1hEiEBRqkKqT9bJxiPoLWvprsnT` | 476,522,510 | two coins of the token program, its pool mint the token program's too, 1,010,000 atoms a side, its fee account closed |
| `spl-token` | `4FfCdhbzV5GyeMXAAbc6se1vCdqxiEbZuSEHfRjBBATa` | 476,521,876 | 8 SOL against a coin of the token program; its pool mint is Token-2022's; fees of 20 and 5 in 1,000 |
| `thin` | `97jV3hWFHqnHzTotFLinXypeF5vBkm7u4dNshLWhceU7` | 476,522,109 | 6,475,220 lamports against 5.7 · 10¹³ atoms of a coin of the token program |
| `token-2022` | `5zYJrjEv6RpwXWD9QHqp3SMFEPsxeo3hj4wShQpPBkbf` | 476,521,955 | 3 SOL against a coin of Token-2022 with no extension that taxes or stops a transfer |
| `transfer-fee` | `arJdx7gTjbmxKaTKxzroueb7HTuepFXYxoA9YuAiTH2` | 476,521,733 | 99 SOL against a coin of Token-2022 that withholds 8% of every transfer; fees of 20 and 5 in 1,000 |
| `transfer-fee-low-cap` | `7BBT61RfYKXuTTXAUyXSfU7dgHjzE7tDWGXSaoXz8Cz1` | 476,521,804 | 31 SOL against a coin of Token-2022 that withholds 3.5% of a transfer, up to 10¹⁴ atoms |
| `constant-price` | `8tRQAxH3ij4zfhFi5WVPs7pYdLJJY4wJty113c4GsDvo` | 476,522,315 | a pool of a constant price (curve type 1), of two coins of the token program: opened, never priced |

A file is `<name>-<account>.bin`: `pool`, `vault-a`, `vault-b`, `mint-a`,
`mint-b`. `cases.in` lists each pool with its accounts' addresses and owners
and the clock of its slot.

## What the program answered

`swaps.in` is 140 swaps asked of FluxBeam's own program on these accounts in the
conformance bench (`a_swap_pays_what_the_module_quoted_to_the_atom` prints them),
at a slippage of zero, fourteen a pool that it prices: each way, from an atom to
500,000,000,000. Each row is what reached the recipient, the fee the module
stated and what left the trader, or `no_depth` where the module has no number
and the program refused the swap.
