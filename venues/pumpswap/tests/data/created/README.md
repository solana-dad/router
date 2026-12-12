# Migrations recorded from mainnet

Each JSON file is the part of one public mainnet transaction, a Pump.fun
curve's migration, that a reader of it opens the pool from
(`tests/created.rs`): the `create_pool` call Pump.fun's migration made, as
`getTransaction` returned it.

| Field | What it is |
|---|---|
| `signature`, `slot` | the transaction's |
| `pool` | the pool the call made |
| `createPoolAccounts` | the call's accounts, in order |
| `createPoolData` | the call's data, in hex |
| `poolSpace` | the length the System program's `CreateAccount` gave the pool's account |
| `poolLamportsAfter` | the pool's lamports after the transaction |
| `baseVaultAfter`, `quoteVaultAfter` | the pool's two token accounts after the transaction |
| `baseDecimals`, `quoteDecimals` | the two mints', as the token balances state them |

| File | Transaction | Slot |
|---|---|---|
| `pump-boost.json` | `h9xnNiehvmV4FWHiDtXGRFakdgFFbCkY36zPqJXpYELBm5csx7zG4c2MJbXvGqk7DxmF7pxbTTjqm5iy2Zkdz2x`, a curve quoted in SOL, and the boost after it | 452,463,505 |
| `pump-after-upgrade.json` | `3jqUur427Vq6v1Fkyvb9ZNermpude5Gtbf5NZSXTh6BtDSrqQuumgf5xBU8MZDcg6bJEP63eWt6qMAWAC2R9zQtK`, the same after Pump's upgrade of 2 October 2026 | 452,775,073 |
| `pump-mayhem.json` | `4Pwh1rK2KXSM7o7FMM2oK2bZPKKVGbkZ69zYqfNzgbv8raLvxrpdy8LB5585bxtFCDSXacyfdr6cWX3jEqjg7VNs`, a Mayhem coin's, without a boost | 452,462,864 |
| `pump-custom-quote.json` | `5Rkpbonwaq871dJPDy5nj7iDVwrchPctz5TpCdYH4HYLMw6LeJ5XZr9dXacknvYRYprna4vb54YrDxzMkgstuzPq`, a Custom Pairs curve's, quoted in a token, with a creator rate of its own | 452,462,793 |

The first buys the tests price are mainnet's own, each read from the event
of its transaction: `zEKRALL6…` on `pump-boost`'s pool the next slot, 0.1995
SOL for 478,556,260,554; `5mtaSiJU…` on `pump-after-upgrade`'s, 1 SOL for
2,376,720,170,421; `2swS7uRU…` on `pump-boost`'s a few trades later, on its
event's reserves before, 20,000 lamports for 48,581,866.

`fee-config.bin`: `5PHirr8joyTMp9JMm6nW7hNDVyEYdkzDqazxPD7RaTjx`, the fee
program's `FeeConfig` of the pools, at slot 452,467,809.

`pump-boost-coin.bin`: `J9SjRyY24ZNPgbQUQYQSv43i2QgVrNYek4scbFgSpump`,
`pump-boost`'s coin, its mint under Token-2022, at slot 480,720,004.
