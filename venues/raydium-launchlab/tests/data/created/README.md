# Curves made on mainnet

Each JSON file is the part of one public mainnet transaction that made a
curve with `initialize_with_token_2022` and bought on it (`tests/created.rs`):
the call that made it, as `getTransaction` returned it, and the creator's
buy after it, as its `TradeEvent` and the token balances state it.

| Field | What it is |
|---|---|
| `signature`, `slot` | the transaction's |
| `curve` | the curve the call made |
| `initializeAccounts` | the call's accounts, in order |
| `initializeData` | the call's data, in hex |
| `quoteDecimals` | the quote mint's, as the token balances state them |
| `buyAmountIn` | what the creator's `buy_exact_in` gave of the quote |
| `tradeAmountIn`, `tradeAmountOut` | what its event says reached the curve's vault and left it |
| `virtualBase`, `virtualQuote` | the curve's virtual reserves, as its event states them |
| `received` | what of the coin reached the creator's account |

| File | Transaction | Slot |
|---|---|---|
| `sol.json` | `3x1QVWcZczp88pj5Z3v9GKdewm9DRUq2mGHHVzisnUwppAssFNzcbzNSxjYehuYJ3wyQhUWGirxU9NV7itvwTKtc`, quoted in wrapped SOL | 452,015,447 |
| `xstock.json` | `qrXpy5AxpiskMk5nELp3GyzpA8J7CXuVjKXXH1vA2QfuDS3VT3MaES2UBDjXvmLF9heBMjGPcQDG6eMgbWECkUo`, quoted in a stock token of Token-2022 | 452,014,756 |
| `taxed.json` | `2rnCVX6iz9pUneFTxWVpzSgKqJEKKBP6zF7ih7ouVWog8yCdgh68APKnknbUYHUbg2p7nqnu1p9Diy2KRHQk9on7`, quoted in a token of Token-2022 that withholds 3 % of a transfer, its coin made with a fee of 1 % | 452,002,616 |

The accounts its quotes read that `../sol`, `../xstock` and `../taxed-quote`
do not hold, as mainnet held them later:

| File | Account | Slot |
|---|---|---|
| `Crvp3VHo4eqyARzFsnwygu3Y9aWgfy9zupQtcVVuZN2K.bin` | the global config of `xstock.json`'s curve | 480,675,913 |
| `Xsv9hRk1z5ystj9MhnA7Lq4vjSsLwzL2nxrwmwtD3re.bin` | its quote's mint | 480,675,914 |
| `Hx7MSbbtqKhyXwXRK8bvpFgQ8v9vdDsAwSQGMLJywQ3p.bin` | the coin of `taxed.json`'s curve | 480,675,914 |
| `C4amisWU26jrn4fNCj4t4EQnEjBJYCDTTFrkqgxX5LDy.bin` | the coin of `sol.json`'s curve | 480,736,026 |
