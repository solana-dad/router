# Creates recorded from mainnet

Each JSON file is the part of one public mainnet transaction that a reader
of it opens the curve from (`tests/created.rs`): a `create_v2` and the
creator's buy of the same transaction, as `getTransaction` returned them.

| Field | What it is |
|---|---|
| `signature`, `slot`, `blockTime` | the transaction's |
| `curve` | the curve the create made |
| `createAccounts` | the accounts of the `create_v2` call, in order |
| `createEvent` | the payload of its `CreateEvent`, past the event's discriminator, in hex |
| `curveSpace` | the length the System program's `CreateAccount` gave the curve's account |
| `curveLamportsAfter` | the curve's lamports after the transaction |
| `curveVaultAfter` | the curve's token account of its coin after the transaction |
| `buyData` | the data of the creator's buy, in hex |
| `tradeEvent` | the payload of the buy's `TradeEvent`, past its discriminator, in hex |

| File | Transaction | Slot |
|---|---|---|
| `custom-pair.json` | `4GbjA1e3Bvrfce1tfudHoba7DzsEtcDQFXiwvG7i3eniHs5rh273CALc7vLcfYK61N1gVc9NXNJPjKaxjE8S6KLy`, a Custom Pairs curve quoted in PUMP, its creator's `buy_exact_quote_in_v2` | 452,703,590 |
| `mayhem.json` | `NRnFbwzowMwPJTHotFp9B1uDw1kDBey485TUCZ1sLyguMhECQKX2cLQ8FhTKnroNHVqQTrnxNHynQZrfRBJHWhF`, a Mayhem coin quoted in SOL, its creator's `buy_v2` | 452,046,551 |

The accounts the quotes read besides, as mainnet held them
(`getAccountInfo`, `base64`):

| File | Account | Slot |
|---|---|---|
| `global.bin` | `4wTV1YmiEkRvAtNtsSGPtUrqRYQMe5SKy2uB4Jjaxnjf`, the program's `Global`, of 1,088 bytes | 455,299,374 |
| `fee-config.bin` | `8Wf5TiAheLUqBrKXeYg2JtAFFMWtKdG2BSFgqUcPVwTt`, the fee program's `FeeConfig` of the curves | 453,742,751 |
| `pump-mint.bin` | `pumpCmXqMfrsAkQ5r49WcJnRayYRqmXz6ae8H7H9Dfn`, PUMP's mint, under Token-2022 | 453,892,043 |
| `mayhem-coin.bin` | `6xJVo1pfELky4eWCSVRFf8DtavsuDJjNcDYfc3hBpump`, `mayhem.json`'s coin | 480,719,057 |
| `custom-pair-coin.bin` | `FTLrVj1QycvyedRaHBzHVZTruWTNNv6sc8SiAWvNiWsE`, `custom-pair.json`'s coin | 480,719,058 |
