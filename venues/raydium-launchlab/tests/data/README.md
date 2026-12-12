# Accounts recorded from mainnet

The bytes of accounts as mainnet held them, copied from four cases of the
conformance bench as that bench recorded them
(`conformance/cases/raydium-launchlab-<name>`): each folder holds every
account its case holds, as `<address>.bin`, and `accounts.tsv` says each
one's owner, which addresses were asked for and found absent, and the
case's clock (its slot, its time and its epoch).

| Name | Curve | Slot | What it is |
|---|---|---|---|
| `sol` | `EQjrnHjjGoXJAfwBSDNdVeVjeZYn7wLwkk9Gswxrmrb2` | 470,627,794 | quoted in wrapped SOL, both fee vaults at addresses of a low bump |
| `xstock` | `RZ8kMbiHMMpD39pgy3kZ1eZk36mDCWaq7Kgv6LuhZAL` | 470,629,163 | quoted in a stock token of Token-2022 that can be paused |
| `taxed-quote` | `8BerADhyZxdt4XBuKzcdKHsnu46kkfKpFFtjatGc2SMi` | 470,629,369 | quoted in a token of Token-2022 that withholds on every transfer, a coin that withholds too |
| `migrated` | `HapKoD865srKjycLkBZ6DVep6cVLMQ45LFMghKmphp3w` | 470,635,399 | migrated into CPMM, with the pool it migrated into |

The `Rent` sysvar, which the cases do not keep, is written by the tests
at the rate the cases were recorded at.
