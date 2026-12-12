# Accounts recorded from mainnet

The bytes of accounts as mainnet held them, copied from the conformance
bench's cases (`conformance/cases/moonit-*`), each read in one call at
the slot of its row: nine curves, each with its coin's mint, and the
program's config, which every curve's case holds the same.

| Name | Curve | Slot | What it is |
|---|---|---|---|
| `product` | `3tmfCM3FzgPB37oB85zAQmoEu5Yj89ZtYxNh1ECZQZLs` | 470,652,839 | a constant product, 40.9 % sold |
| `young` | `H19zesykuo6p6pokM2huZXV85oirTMwsybCp2FNeNtZB` | 470,653,110 | a constant product, 0.8 % sold |
| `unsold` | `DaH12F17nAJxuoMNhhbUWrn7H6Qjj4dbYV3qFR5fexer` | 470,653,255 | a constant product that has sold nothing |
| `near-complete` | `BiZAoicujGyhvWNmriDnGsNHqBtrkd4jRKikdD1Fi1e6` | 470,653,402 | a constant product, 78.2 % sold, a few SOL from its threshold |
| `complete` | `HDPNuvnxfHvGABh25wyLgzkxPsCJcAsFyF5KuCtLvXGt` | 470,655,570 | a constant product past its threshold, not migrated |
| `line` | `4w1j8X5mur4yQsNdkoGmYb761PDz7vujbdDNzau4PhQW` | 470,653,705 | a line, `coef_b` 25, 32.4 % sold |
| `line-short` | `C6d8ccP43RMACZwFk8bKcxoCtfJBU7mUDqD9YNJyHoWu` | 470,653,852 | a line, `coef_b` 10, 3.3 % sold, an account of 337 bytes |
| `flat` | `49MDXqA4ucuiPdmKStzFRLye98arTuoxgHEaMrqKsK5H` | 470,654,001 | a flat curve, 0.6 % sold |
| `anti-snipe` | `C5SoPpgfC7E6tHEsA6Vr8SZT2px4GrYPQLHuxRSdiG9u` | 470,654,149 | a flat curve of the anti-snipe kind |

`<name>-curve.bin` is the curve's account, `<name>-mint.bin` its coin's
mint, `config.bin` the config (`36Eru7v11oU5Pfrojyn5oY3nETA1a1iqsw2WUu6afkM9`).

`swaps.in` is what the program paid in the bench on these states, each
trade sent alone on the state as recorded: the curve, whether it is a
buy, whether the input is pinned, the amount, what the program paid
(the output for a pinned input, the input it took for a pinned output)
and the fee its two wallets received.

`swap-row.bin` is the 96 bytes of this venue's row in the config of the
`swap` program's reference deploy (the thirteenth row of
`6FnGsVD12kgwbjhdcqwVZZ2s53FXiTmj6hmt9nms4bww`, from byte 1,280), read at
slot 470,658,271.
