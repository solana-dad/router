# Accounts recorded from mainnet

The bytes of accounts as mainnet held them, copied from four cases of the
conformance bench as that bench recorded them
(`conformance/cases/raydium-launchlab-<name>`): each folder holds every
account its case holds, as `<address>.bin`, and `accounts.tsv` says each
one's owner, which addresses were asked for and found absent, and the
case's clock (its slot, its time and its epoch).

| Name | Curve | Slot | What it is |
|---|---|---|---|
| `sol` | `EQjrnHjjGoXJAfwBSDNdVeVjeZYn7wLwkk9Gswxrmrb2` | 481,830,113 | quoted in wrapped SOL, the fee vaults at addresses of a low bump at their bare seeds, the creator's not on chain yet |
| `xstock` | `RZ8kMbiHMMpD39pgy3kZ1eZk36mDCWaq7Kgv6LuhZAL` | 481,830,694 | quoted in a stock token of Token-2022 that can be paused |
| `taxed-quote` | `8BerADhyZxdt4XBuKzcdKHsnu46kkfKpFFtjatGc2SMi` | 481,830,471 | quoted in a token of Token-2022 that withholds on every transfer, a coin that withholds too |
| `migrated` | `HapKoD865srKjycLkBZ6DVep6cVLMQ45LFMghKmphp3w` | 481,830,317 | migrated into CPMM, with the pool it migrated into |

The `Rent` sysvar, which the cases do not keep, is written by the tests
at the rate the cases were recorded at. Each curve holds one of its two
fee vaults at their prefixed addresses; the tests take the other as one
the swap creates.
