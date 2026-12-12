# Accounts recorded from mainnet

The bytes of seven accounts as mainnet held them (`getMultipleAccounts`,
`base64`, commitment `finalized`). The tests in `../chain.rs` hold the crate
to them, and what they expect is what the node's own parser (`jsonParsed`)
reports of the same accounts.

| File | Account | Slot | Owner program |
|---|---|---|---|
| `usdc-mint.bin` | `EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v`, a mint without extensions | 468,994,900 | SPL Token |
| `pyusd-mint.bin` | `2b1kV6DkPAnxd5ixfnxCpjxmKwqjjaYmCZfHsFu24GXo`, a mint with eight extensions, among them a transfer fee of nothing and a hook with no program | 468,994,900 | Token-2022 |
| `pyusd-token-account.bin` | `DXK4yMpigbTSqv33nJk1tJucXB4E3rDmTXn3yZmiFAXt`, a token account of that mint that is its own owner, at an address that is not derived | 468,994,900 | Token-2022 |
| `fee-mint.bin` | `CKfatsPMUf8SkiURsDXs7eK6GWb4Jsd6UDbs7twMCWxo`, a mint with a transfer fee of two schedules | 469,000,279 | Token-2022 |
| `xstock-mint.bin` | `XsCPL9dNWBMvFtTmwcCA5v3xWPSMEBCszbQdiLLq6aN`, a mint with eight extensions, among them a pause that is off | 469,000,279 | Token-2022 |
| `xstock-token-account.bin` | `DTx6gvP1wfMQDK7ybJNgBAnUsJgp8YgCD1Y6RhKrZ1Pc`, the associated token account of that mint for a program-derived owner | 469,000,279 | Token-2022 |
| `rent-sysvar.bin` | `SysvarRent111111111111111111111111111111111` | 468,994,900 | Sysvar |

To record them again:

```
curl -s https://api.mainnet-beta.solana.com -H 'content-type: application/json' -d '{
  "jsonrpc": "2.0", "id": 1, "method": "getMultipleAccounts",
  "params": [["<address>"], {"encoding": "base64", "commitment": "finalized"}]
}'
```

The balances and the supplies move with every transfer: bytes recorded again
are not these bytes, and the amounts the tests pin move with them.
