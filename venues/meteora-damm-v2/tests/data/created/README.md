# Pools created on mainnet

Each JSON file is the part of one public mainnet transaction that created
a DAMM v2 pool that a reader opens the pool from (`tests/created.rs`): the
call that created it, as `getTransaction` returned it, and the
`EvtInitializePool` the program logged under it.

| Field | What it is |
|---|---|
| `signature`, `slot`, `blockTime` | the transaction's |
| `pool` | the pool the call made |
| `initializeAccounts` | the call's accounts, in order |
| `initializeData` | the call's data, in hex |
| `event` | the event's data past the event tag, its discriminator first, in hex |
| `decimalsA`, `decimalsB` | the two mints', as the token balances state them |

| File | Transaction | Slot |
|---|---|---|
| `dbc-migration.json` | `5zymYsL38ZshaLXDtPprpiBe5A8YBQr46C4pxaGfpkEH44kpwQCSSJJ1YHcoeRgKK3SnzirooR6pkVDfEyFKsw28`, a bonding curve's migration (`initialize_pool_with_dynamic_config`), its coin under Token-2022 | 452,463,925 |
| `customizable.json` | `22byPS8kMhmqxbbQK9Ze1qicgSwdGu9BryUS6hEDdheQNcbYSQCySSz2r3oteGuZzpCxNaiXZ2MXkxr1EEow3Jse`, an `initialize_customizable_pool` with a dynamic fee | 449,442,391 |

The first buy the tests price is mainnet's own, read from the event of its
transaction: `ALbYh8Sq…`, in the slot after the migration, 50,000 lamports
for 99,899,614 of the coin.

| File | Account | Slot |
|---|---|---|
| `pool-4TJkrmBr.bin` | `4TJkrmBrk3a8hLDcavHPXzJ9Nnn6pMvLf88xyQ17ydKi`, `dbc-migration`'s pool | 453,898,407 |
| `pool-7AJXjLyW.bin` | `7AJXjLyW5VgvNKzt1ZbRqunkWWqwyqn3NFfqKVZPdzHp`, `customizable`'s pool | 453,898,850 |
| `mint-H6wjGmfD.bin` | `H6wjGmfDY8Mt86Dau7DMadZ1XJBHTsTaGw72udoSDxbz`, `dbc-migration`'s coin | 480,672,747 |
