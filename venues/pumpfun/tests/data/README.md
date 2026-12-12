# Accounts recorded from mainnet

The bytes of accounts as mainnet held them (`getMultipleAccounts`, `base64`,
commitment `finalized`). They were not recorded at one slot: the tests read
each for what it is, and none for a price that needs them all at once.

| File | Account | Slot |
|---|---|---|
| `global.bin` | `4wTV1YmiEkRvAtNtsSGPtUrqRYQMe5SKy2uB4Jjaxnjf`, the program's `Global`, of 1,104 bytes | 474,892,431 |
| `fee-config.bin` | `8Wf5TiAheLUqBrKXeYg2JtAFFMWtKdG2BSFgqUcPVwTt`, the fee program's `FeeConfig` of the curves | 468,996,879 |
| `curve-token-quoted.bin` | `8Vm2r2Z7NCEd9nuR2FN3eQQJLxZ9DgufiKstbwEs9MpN`, a curve quoted in a token, trading | 468,996,879 |
| `curve-complete.bin` | the same curve, complete and migrated | 469,000,279 |
| `curve-mint.bin` | `FiFdmCETsJLurcK55MhdYN7nw6zm7w4hvPg2Y4WLaNHr`, that curve's mint | 469,006,610 |
| `curve-vault.bin` | `EVEHAFgJBMRL5JGngL1DRjnLdKAtxQwogtHoGT8snGsC`, that curve's token account of its mint, after the migration | 469,006,610 |
| `quote-mint.bin` | `XsCPL9dNWBMvFtTmwcCA5v3xWPSMEBCszbQdiLLq6aN`, the mint that curve is quoted in | 469,000,279 |
| `curve-born-206.bin` | `AZd1tzXCi2NCHaSixsQLPn3i6J33xcQxtWDmLiVcfMoo`, a curve quoted in SOL, created at slot 474,886,809, of 206 bytes | 474,892,431 |
| `trade-event-after-the-tax.bin` | the payload past its discriminator of the `TradeEvent` of transaction `M9Hvfz4w6os5ea1bGhkxTxQgAXN6fNxNBUZx75JWFWhQRCVasXVEMnrw7aJjcmbCkA4drNqKsUWndytyVuGP2TR`, a `buy_exact_quote_in` on a curve quoted in SOL, after the creation-slot tax | 474,895,743 |
| `swap-row.bin` | the 96 bytes of this venue's row in the config of the `swap` program's reference deploy (the first row of `6FnGsVD12kgwbjhdcqwVZZ2s53FXiTmj6hmt9nms4bww`, from byte 128) | 468,998,280 |

The quote mint's extensions, by offset: `Pausable` is the 33 bytes from 339
(its paused flag at 371), `TransferHook` the 64 bytes from 445 (its program
at 477).

## A transaction

`tests/module.rs` carries the accounts of one instruction mainnet executed:
the `buy_exact_quote_in_v2` of transaction
`4dumt6VEhkeeTQUS1qHhph65TazMGu8UNi3qEi69Mf5XodyDBs6r1U3euRhd643utmH2hLoT7EwxwqyfPugymRXS`
(slot 469,020,460), 24 bytes of data and 27 accounts, on the coin
`26rPhZmKz5j8RPRGVv5W8Zmx54zvooPjrdgUSCuvpump`, whose curve named
`7XAJNaUaWL6HfovmDTy1qYSMfUrVF1U2UUJet5X4PadC` as its creator.
