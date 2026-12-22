# Recorded curves

Accounts read from mainnet, byte for byte, each at the slot of its case
(`conformance/cases/memefun-*`).

| Curve | Account | Slot |
|---|---|---|
| `tapered-curve.bin` | `2PWyMpiEjv6EBN3gKkpjZhczpG3KGZLFhNzMcPwsXNEo` | 484,141,496 |
| `linear-curve.bin` | `ChGu45jJBhB8qfTWmn7NbnVRGNNsuHJSB2xFU75tz2K7` | 484,141,652 |
| `early-curve.bin` | `BxLariZcxmEVx2VzWH1bkVK3a8APiCW4i5GndLKf6v7A` | 484,141,883 |
| `fresh-curve.bin` | `3npC1V1eCpSGrqga2hMwCxVzXGu2UkqTmgETBNypDnBc` | 484,142,059 |

`tapered` has raised 153 SOL, the most of any curve; `linear` is the deepest
of the linear shape; `early` has raised nine SOL; `fresh` has sold nothing.

`swaps.in`: trades the program ran on those accounts in the conformance
bench: the curve, whether it is a buy, the amount given, what it paid and
its fees. The bench prints them (`cargo test --test memefun -- --nocapture`,
the lines that begin with `ROW`).

`tx/`: transactions mainnet ran, each a `TxBuf` file named by its hash.
