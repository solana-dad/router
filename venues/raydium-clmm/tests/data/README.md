# Accounts recorded from mainnet

The bytes of accounts as mainnet held them, all at slot 469,034,178
(`getMultipleAccounts`, `base64`, commitment `finalized`): one pool, SOL
against USDC with a tick spacing of 1, and what a swap on it reads.

| File | Account |
|---|---|
| `pool.bin` | `3ucNos4NbumPLZNWztqGHNFFgkHeRMBQAVemeeomsUxv`, the pool |
| `amm-config.bin` | `3h2e43PunVA5K34vwKCLHWhZF4aZpyaC9RmxvshGAQpL`, the fee config it names |
| `bitmap-extension.bin` | `4NFvUKqknMpoe6CWTzK758B8ojVLzURL5pC6MtiaJ8TQ`, its bitmap extension |
| `tick-array_-25140.bin` | `5UGyour8ZxNgNA2JCGcH7L8hbhASnqqSDZ1oWQy6LncA`, the tick array whose first tick is −25,140 |
| `tick-array_-25200.bin` | `GsMHDaqRmofaSy41RJ8yhW2QUdFc4LJA2DYNBASfkjJd`, first tick −25,200 |
| `tick-array_-25260.bin` | `4QRViyU7AGqHmSQr3fAcSKQKu9gGiWJbunrW4xd5SoLt`, first tick −25,260: the pool's price is in it |
| `tick-array_-25320.bin` | `GjBttmasvmeF7rdRQDjgLSYkxkSGmUYgD7hrtQrCrKKz`, first tick −25,320 |
| `tick-array_-25380.bin` | `Dx7u93Y7Zo5hGSa9fXCTMWSwAi9PiBi2hkSgq9Le3x2A`, first tick −25,380 |
| `mint-0.bin` | `So11111111111111111111111111111111111111112`, wrapped SOL |
| `mint-1.bin` | `EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v`, USDC |

The addresses of the tick arrays and of the bitmap extension were derived
with the Solana CLI (`solana find-program-derived-address`), not with this
crate: the tests hold the crate's derivation to them.

`swap-row.bin` is the 96 bytes of this venue's row in the config of the
`swap` program's reference deploy (the fifth row of
`6FnGsVD12kgwbjhdcqwVZZ2s53FXiTmj6hmt9nms4bww`), at slot 468,998,280.

## Two pools with the program's own answers

`dynamic-fee/` and `fee-on-token-0/` each hold one pool with what a swap
on it reads, and `swaps.tsv`: a list of swaps and what the venue's program
did with each one on those accounts. The program is the build mainnet
runs, deployed at slot 459,932,378: an ELF of 1,498,416 bytes, SHA-256
`5409ba8fb81f957149f1a3d203140ce65d62acf45695ffe0ac9bfaf7f6d95cc2`. Every
swap was executed alone, from the recorded state, with the chain's clock
as it was read with the accounts.

| Folder | Pool | Recorded at slot | What it is for |
|---|---|---|---|
| `dynamic-fee/` | `CZPArpHeaydywtv6kBtHcPCiq5MnKsTjZQ3h92tN94d5` | 460,516,599 | a dynamic fee, limit orders on six ticks, the fee taken from token 1 |
| `fee-on-token-0/` | `HPrJgyZmzW11cptK8aJiHy3xTLqJBEwCLFBMxdmYC55j` | 460,516,600 | the fee taken from token 0 |

Both have a tick spacing of 120 and name the fee config
`6tBc3ABLaYTTWu94DiRD5PWi92HML34UpAQ8pPTYgudw`.

| File | Account |
|---|---|
| `pool.bin`, `amm-config.bin`, `bitmap-extension.bin` | the pool, its fee config, its bitmap extension |
| `tick-array_<first tick>.bin` | the one tick array the pool has around its price |
| `mint-0.bin`, `mint-1.bin` | the pool's two mints, in its order |

The tick array before and the one after were asked for at the same slot
and were not on chain; the tests hold them as absent. The addresses are
in `tests/recorded.rs`.

A line of `swaps.tsv`, tab-separated:

| Column | |
|---|---|
| `input` | `0` or `1`: the token the swap gives |
| `mode` | `in`: the amount is the input; `out`: the amount is the output |
| `amount` | in atoms |
| `in`, `out`, `units` | what the swap took and paid, and the compute units it burnt; or `fails` and the program's error code |
