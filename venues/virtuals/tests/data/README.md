# Recorded curves

Accounts read from mainnet, byte for byte, each at the slot of its case
(`conformance/cases/virtuals-*`): the curve's (`-curve.bin`) and, of the
curves that trade, its coins' vault (`-coins.bin`) and its VIRTUAL's
(`-virtual.bin`).

| Curve | Account | Slot |
|---|---|---|
| `deep` | `BhTapnBj8rvzDacSgnftMooiUydNuzp6BBspsGBkHMYc` | 484,156,443 |
| `searched` | `C8HKCnv9UAvDNq7FNMkkeDg39EncMwbLhCHSUwARcj5G` | 484,156,576 |
| `thin` | `FV5n3q1gbipQAd1KmJ8z5hRYRJXfA9X9nmDYYiCUvUxJ` | 484,156,705 |
| `unlaunched` | `17Ed69QPKCLiVL22C2qzz5ic5xAGGnD4dpnfKcZTKcD` | 484,156,830 |
| `moved` | `Sp7nkQUYx4c2Bcr1eJ7ehdpzszMrPhjGXtRDtYp5X3z` | 484,156,955 |

`deep` holds the most VIRTUAL of any curve; `searched` has vaults whose
addresses the program tries nine bumps for; `thin` holds two VIRTUAL;
`unlaunched` never opened; `moved` is in its pool.

`swaps.in`: trades the program ran on those accounts in the conformance
bench: the curve, whether it is a buy, the coins, the VIRTUAL the trader gave
or kept, and the fee in it. The bench prints them (`cargo test --test virtuals
-- --nocapture`, the lines that begin with `ROW`).

`tx/`: transactions mainnet ran, each a `TxBuf` file named by its hash.
