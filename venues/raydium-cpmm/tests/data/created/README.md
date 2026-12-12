# Migrations recorded from mainnet

Each JSON file is the part of one public mainnet transaction, a launchpad
curve's migration into CPMM, that a reader of it opens the pool from
(`tests/created.rs`): the `initialize_with_permission` the migration
called, as `getTransaction` returned it.

| Field | What it is |
|---|---|
| `signature`, `slot`, `blockTime` | the transaction's |
| `pool` | the pool the call made |
| `initializeAccounts` | the call's accounts, in order |
| `initializeData` | the call's data, in hex |
| `vault0After`, `vault1After` | the pool's two token accounts after the transaction |
| `decimals0`, `decimals1` | the two mints', as the token balances state them |

| File | Transaction | Slot |
|---|---|---|
| `launchlab-cpmm-sol.json` | `2Ce1NVAmSnDu3fK51mpvr7TC9s9gGktjiBL74tt3wV2YtPRXaMK3u24NGdMxbkTbKe2VwcvaJcfkzpUVzkjzfcN`, a curve quoted in SOL | 452,390,959 |
| `launchlab-cpmm.json` | `2VVB7hKydMHttrpGKfrFQ4e9DHvmhhvV8XphGQev9YMRgbJiJwtSn86TC88cCqEWR4xEv33tmv34NK7rDK9MbPSw`, a curve whose coin takes 1 % of every transfer | 452,448,880 |

The first buys the tests price are mainnet's own, each read from the event
of its transaction: `4y1yJSTd…` on `launchlab-cpmm-sol`'s pool, 0.08991 SOL
for 265,215,296,845; `2Xv2aEno…` on `launchlab-cpmm`'s, 48,329,860 of the
quote for 117,738,393,764 out of the vault.

| File | Account | Slot |
|---|---|---|
| `amm-config.bin` | `CRRS5ieQmBrZjWhcj99JuGrT5tyuWDaGAXLXLFjbAtjQ`, the config of `launchlab-cpmm`'s pool | 452,467,810 |
| `amm-config-sol.bin` | `627Jx6eN61TrdgMFSQt1QxvAmYWHXmzVA8M9FsKFtdkX`, the config of `launchlab-cpmm-sol`'s pool | 452,470,133 |
