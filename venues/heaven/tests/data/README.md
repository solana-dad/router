# Accounts recorded from mainnet

The bytes of accounts as mainnet held them, copied from three of the
conformance bench's cases as that bench recorded them, each read in one
call at the slot of its case: a pool, its config, its coin's mint, the
feed of SOL's price, and the pool's two vaults.

| Name | Pool | Slot | What it is |
|---|---|---|---|
| `sol` | `G4geKjk9D17ZT14LH6sgRFm1BbUwQnxmfc5RcHjaqH25` | 470,658,978 | a standard pool of the first config, its coin under Token-2022 with a transfer fee of nothing, a market cap of some three thousand dollars: 100 and 10 bps |
| `deep` | `EkU9zGSkUnVVK6nhmPSqnxqcKPzt1PicrCjdxSbWo9uA` | 470,658,573 | a standard pool of the second config, 1,165 SOL deep, its coin under Token-2022 with a transfer fee whose newer schedule is nothing, past the first tier: 50 and 100 bps |
| `pro` | `2ax7ZmXKd7kpfL2xMuRvaGzSjDZuVX4ZkSyw2NfRkZ3t` | 470,659,381 | a Pro pool, its fees its own (30 bps), its coin a mint of Token-2022 with no extension, a few thousand lamports deep |

A file is `<name>-<account>.bin`: `pool`, `config`, `mint`, `feed`,
`vault-base` (the coin's) and `vault-quote` (SOL's, shared by every pool
of the config).

`PAID` in `module.rs` is what the program paid on these accounts on the
bench, at a slippage of zero, with the fee its event logged: four buys
and four sales a pool, but for a sale the program ran and paid nothing.
