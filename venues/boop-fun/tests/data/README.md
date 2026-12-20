# Accounts recorded from mainnet

The bytes of accounts as mainnet held them, copied from the conformance
bench's cases (`conformance/cases/boop-fun-*`), each read in one call at
the slot of its row: five curves, each with its coin's mint, and the program's config, which every
case holds the same.

| Name | Curve | Slot | What it is |
|---|---|---|---|
| `deep` | `58rUTtqSHM7UXV7xsLWR13WkvAjfJBbc5Lnyfnp3gAKQ` | 483,932,059 | `damping_term` 31, a fee of 100 basis points, deep into its curve |
| `first-formula` | `2Daf5A28Hy8xu1Puvw6DaZLajpqzreuCHaCj435rgix9` | 483,932,136 | `damping_term` 30, the program's first formula |
| `fee-200` | `HbHqXf4sdhEDgTReeqTKaaz6irDdb9TaRLEHPcR1JuuZ` | 483,932,213 | a fee of 200 basis points |
| `fresh` | `117pAGKngQjaXogSXNzhNPMucMGammcUZNrFGiG8Jxf` | 483,932,290 | a curve that has sold nothing |
| `graduated` | `1ju9A7QC4s4NrtZVavFdnCZ8cGMso4ZvFrFq5iy6ZP7` | 483,932,361 | a curve past its target: it no longer trades |

`<name>-curve.bin` is the curve's account, `<name>-mint.bin` its coin's
mint; `config.bin` the program's
config (`AbgFqRWjGWgUaVrZrLLWU5HDY5dktmAL6zT9aacQW7y1`).

`swaps.in` holds what the program paid on the conformance bench, on the
same accounts, for each trade `conformance/tests/boop_fun.rs` ran: the
curve, whether it is a buy, the amount given, what the trade paid, its fee
in lamports, and what the program took of the amount (less where a buy
filled its curve). The rows are the lines that test prints as `ROW`.
