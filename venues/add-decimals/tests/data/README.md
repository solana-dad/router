# Accounts recorded from mainnet

The bytes of accounts as mainnet held them, copied from the conformance
bench's cases (`conformance/cases/add-decimals-<name>/accounts/`) as its
`record` tool read them, each case in one call at its slot: the wrapper, its
vault of the underlying token, and the wrapped token's mint.

| Name | Wrapper | Slot | What it is |
|---|---|---|---|
| `usdc` | `AnKLLfpMcceM6YXtJ9nGxYekVXqfWy8WNsMZXoQTCVQk` | 484,147,061 | USDC given nine decimals, 67,222 of it held |
| `usdt` | `GiLSv94Wwyd6suH57Fu6HjEKsMxhNGfEwKn9vT22me1p` | 484,147,112 | USDT given eight, 561 held |
| `times-ten` | `EhQqUmkUXXnxmV7yA6PDrQWvLgSd9HkrwdDKk1B5m6Tc` | 484,147,162 | a coin of eight decimals given nine, 7,609 held |
| `times-a-million` | `8zooyPZrq2mth917VrHLtNTk6GvAhc2KgdB4DGBXYyke` | 484,147,212 | a coin of nine given fifteen, 0.08 held |

A file is `<name>-<account>.bin`: `wrapper`, `vault`, `wrapped`. `cases.in`
lists each wrapper with its accounts' addresses and owners and the clock of
its slot.

## What the program answered

`swaps.in` is the trades asked of the program on these accounts in the
conformance bench (`a_trade_pays_what_the_module_quoted_to_the_atom` prints
them), twenty a wrapper: each way, from an atom to a seventh of a `u64`.
