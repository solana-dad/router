# Accounts recorded from mainnet, and the program's answers

Five pools, each with what a swap on it reads, as mainnet held them
(`getMultipleAccounts`, `base64`, commitment `finalized`), and
`swaps.tsv`: a list of swaps and what the venue's program did with each
one on those accounts. They are the accounts of the bench's cases of the
same names (`conformance/cases/orca-whirlpool-*`).

The program is the build mainnet runs, deployed at slot 457,152,296: an
ELF of 1,495,896 bytes, SHA-256
`94da79f11a6c57646c7483cbee37dbb135d91dbe4c2a6200e3ef24f4ca776273`. Every
swap was executed alone, from the recorded state, with the chain's clock
as it was read with the accounts.

| Folder | Pool | Recorded at slot | What it is for |
|---|---|---|---|
| `stable/` | `4fuUiYxTQ6QCrdSq9ouBYcTM7bqSwYTSyLueGZLTy4T4` | 470,554,215 | USDC against USDT, a tick spacing of 1, five arrays of the fixed layout |
| `adaptive/` | `2jZ6KxhLVMVVhTXBGTBJkq7bSbYGwsZBvnXDmnh7FtfS` | 470,554,530 | SOL against USDC under an adaptive fee, priced under zero on the tick scale, three of its five arrays of the dynamic layout |
| `transfer-fee/` | `GVJ3uPdWMQto2NeC3KPcxGGZAUDGgxTWYQ519b7YKAyy` | 470,555,076 | an adaptive fee over zero on the tick scale, five arrays of the dynamic layout, and a second mint under Token-2022 with a transfer fee |
| `splash/` | `BSddxwYW73as8852ZTHRH13pbZEmZ96NBjayc5mSVtkZ` | 470,554,380 | SOL against USDC with a tick spacing of 32,896: two arrays span the whole scale |
| `absent-arrays/` | `CS4Dqxz4T8sSv32SJ8rb9TH6BDLumjgYbdSRJVJtEzYy` | 470,555,455 | a price in an array the chain does not have, and two more absent under it |

| File | Account |
|---|---|
| `pool.bin` | the pool |
| `oracle.bin` | its oracle, where the pool has an adaptive fee |
| `tick-array_<first tick>.bin` | a tick array of the pool, by its first tick |
| `mint-a.bin`, `mint-b.bin` | the pool's two mints, in its order |

The arrays and the oracles that were asked for at the same slot and were
not on chain are held as absent by the tests. The addresses, and the
clock of each pool, are in `tests/recorded.rs`; the tests hold the
crate's derivation of each address to them.

A line of `swaps.tsv`, tab-separated:

| Column | |
|---|---|
| `input` | `a` or `b`: the token the swap gives |
| `mode` | `in`: the amount is the input; `out`: the amount is the output |
| `amount` | in atoms |
| `in`, `out` | what the swap took from the trader and what reached the trader |
| `fee` | the fee the program's event stated, in the input's token |
| `turns` | the turns of the module's quote when the list was recorded |
| `units` | the compute units the swap's instruction burnt |

A swap the program refused has `fails` and the program's error code in
place of `in` and `out`.

`swap-row.bin` is the 96 bytes of this venue's row in the config of the
`swap` program's reference deploy (the eleventh row of
`6FnGsVD12kgwbjhdcqwVZZ2s53FXiTmj6hmt9nms4bww`, from byte 1,088), at slot
470,560,135.
