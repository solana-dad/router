# Recorded curves

Accounts read from mainnet, byte for byte, each at the slot of its case
(`conformance/cases/trends-*`).

| Curve | Account | Slot |
|---|---|---|
| `deep-curve.bin` | `24QRmeKvDYwEe8oWvPUxxyb7cM4fQjL6AsZuw6ZuFfkU` | 484,148,790 |
| `older-curve.bin` | `B81LXN2hTLALPhnq5tDWPMS8xeXVWfkXvXvi88DWCVX6` | 484,151,039 |
| `fresh-curve.bin` | `yNaUu2CxYkwJacC8qdzZBEkf6Dujq9QsrV8ufCnpLwc` | 484,151,173 |
| `migrated-curve.bin` | `7bNqUGytvA4NsnHuVDbDJniy2KHTrvem9GCeUAKRbGT2` | 484,153,382 |

`deep` and `older` are the curves that hold the most SOL of the two openings
the program has had; `fresh` has sold nothing; `migrated` moved to its pool.

`swaps.in`: trades the program ran on those accounts in the conformance
bench: the curve, whether it is a buy, the amount given, what it paid and
its fees. The bench prints them (`cargo test --test trends -- --nocapture`,
the lines that begin with `ROW`).

`tx/`: transactions mainnet ran, each a `TxBuf` file named by its hash.
