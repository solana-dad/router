# Curves made on mainnet

Each JSON file is the part of one public mainnet transaction that made a
curve and bought on it (`tests/created.rs`): the call that made it, as
`getTransaction` returned it, the `EvtInitializePool` the program logged
under it, what the program minted into the curve's vault of the coin, and
the creator's buy after it. Where the same transaction made the curve's
config (`t22.json`, `usdt.json`), the file holds that call too, and the
first buy on the curve where one was made.

| Field | What it is |
|---|---|
| `signature`, `slot` | the transaction's |
| `curve` | the curve the call made |
| `initializeAccounts` | the call's accounts, in order |
| `initializeData` | the call's data, in hex |
| `event` | the event's data past the event tag, its discriminator first, in hex |
| `minted` | what the call minted into the coin's vault |
| `baseDecimals`, `quoteDecimals` | the two mints', as the token balances state them |
| `buyAmountIn` | what the creator's swap gave of the quote |
| `received` | what of the coin reached the creator's account |
| `config`, `configSlot` | the curve's config, and the slot `config-<name>.bin` was read at |
| `createConfigAccounts`, `createConfigData` | the call that made the config: its accounts in order, its data in hex |
| `firstBuy` | the first swap on the curve, in a later transaction: its signature, slot and clock, what it gave of the quote, and the coin the program paid out (its `EvtSwap2`) |

| File | Transaction | Slot |
|---|---|---|
| `sol.json` | `dE8enVRQiEjWxwAfPFmXW9N3E2onTvy7M1TtotUb5S1H7mTDRW71qiuEQiW4GN4wR7PLYgXij57FeoJkcAXZb7e`, a coin of SPL Token | 452,024,769 |
| `complete.json` | `39bhppMbu6FdqMzUeSJCzSr13RZ7J7MbqntSvwpLuTUixXABs3r9wzuv1vHFG49gcxx7d1exmPfv1ocHLo7aTzmm`, a coin of Token-2022, the creator's buy completing the curve | 451,998,636 |
| `t22.json` | `5jfzXcrzwXAcaGTnXZ8oRWgN83cJYaaMhGZnXKmK9Fx5RvAa4i55B7c47wf89TyY48sLYJ7B6JhQPFcpxz4ab71m`, `create_config` and a coin of Token-2022; its first buy `3b8CnajqEfrBxRHhUuLzwUai9MTGZsTenYnuxn7QENDjYu915FzPiJ8tP2TMM2TnkmQw7ahGmwtVyvihUrrdReLb` at 452,003,168 | 452,003,162 |
| `usdt.json` | `86jUp3ynY7QEUCW12j8qCNeZktMuQC8DBxzeqwF45NATGLV2gyJhGMo4ZqEvaYFNfpSyR947J8ioLGjxpHgB8pk`, `create_config` and a coin of SPL Token quoted in USDT; no swap followed | 452,027,420 |

| File | Account | Slot |
|---|---|---|
| `config-sol.bin` | `BXM1f7vtoSr2YsHtPKaTHAYm4FttPAuhQ9BMP55FwHEq`, `sol.json`'s config | 452,080,994 |
| `config-complete.bin` | `HBbWrhXNE7Tvqdqc4JsipjvdM5VWUmY2aMJfSKvLJJTD`, `complete.json`'s config | 452,080,995 |
| `config-t22.bin` | `CSViaQkdML4LK2TzAFYS9UeiXdzYxRFfAyxEWe5VkdX5`, `t22.json`'s config | 453,900,089 |
| `coin-t22.bin` | `DCy8mjja7F71PHpq5Vyx6SfPHLxZZ4JY9Hd1xJc6tMET`, `t22.json`'s coin, under Token-2022 | 480,735,872 |
| `config-usdt.bin` | `4NkErZ2FtZCuo125ViNRreMyGmvtGwATMe3iCpm1WSJL`, `usdt.json`'s config | 453,900,089 |
