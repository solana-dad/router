# Accounts recorded from mainnet

The bytes of accounts as mainnet held them (`getMultipleAccounts`, `base64`,
commitment `finalized`), all in one call at slot 469,176,470: the two pools
are read with their vaults and their mints as they stood together.

| File | Account |
|---|---|
| `global-config.bin` | `ADyA8hdefvWN2dbGGWFotbzWxrAvLW83WG6QCVXvJKqw`, the program's `GlobalConfig` |
| `fee-config.bin` | `5PHirr8joyTMp9JMm6nW7hNDVyEYdkzDqazxPD7RaTjx`, the fee program's `FeeConfig` of the pools |
| `pool-token-quoted.bin` | `Cb7ZRgPLhji3Th7htXyKEqbXvNjPpeTvckXuWakBUhXu`, the pool a curve's migration made for a coin quoted in a token, with a creator rate of its own; 5,752,474 lamports |
| `pool-token-quoted-base-mint.bin` | `Hg5Ja55T5wESq4vyFoiVCMeHXtGyVA69X2UHq8hgpump`, that pool's coin |
| `pool-token-quoted-quote-mint.bin` | `pumpCmXqMfrsAkQ5r49WcJnRayYRqmXz6ae8H7H9Dfn`, the mint it is quoted in |
| `pool-token-quoted-base-vault.bin` | `65w5qCPq6nPMLSzn4ZCK3UYfgtVsXNdZAfUXaD6bT4ci`, its vault of the coin |
| `pool-token-quoted-quote-vault.bin` | `7BzRkishU6Y7tRDM8Fk1upRDghD6nuZLAQ7JdKLGnCnv`, its vault of the quote |
| `pool-sol-quoted.bin` | `2eSL31JZrUWq6wrtjbWd5ySeaTCMzb3myNy9keLEeCiL`, the pool a curve's migration made for a coin quoted in SOL; 2,985,840 lamports |
| `pool-sol-quoted-base-mint.bin` | `2xgsMbqnsGRcHNpabViQa5GMKFzbAVX5zvDh6MTVpump`, that pool's coin |
| `pool-sol-quoted-base-vault.bin` | `D6wysm4HJQsne7BELKtM5MJsWqc1KBctEHgRYd7vst77`, its vault of the coin |
| `pool-sol-quoted-quote-vault.bin` | `EX3wNLmToK51KPGuwkp57ppnUe175a2Vse3Xrsowz424`, its vault of wrapped SOL |
| `swap-row.bin` | the 96 bytes of this venue's row in the config of the `swap` program's reference deploy (the second row of `6FnGsVD12kgwbjhdcqwVZZ2s53FXiTmj6hmt9nms4bww`, from byte 224) |

Every mint and vault but the wrapped SOL vault is the Token-2022 program's.
The wrapped SOL mint is not recorded: the tests write one, a mint of the
token program with no extension to read.

## What the recorded accounts say

The numbers the tests hold the module to, each counted apart from the module
from the bytes above.

| | Quoted in a token | Quoted in SOL |
|---|---|---|
| Base vault | 48,273,569,104,274 | 944,798,424,583,531 |
| Quote vault | 45,402,134,780,711 | 1,053,334,876 |
| Virtual quote reserve | 585,198,130,556 | 17,584,505,428 |
| Protocol and creator fees held | 2,453,790 and 23,201,759 | none |
| The pool's own creator rate | 100 basis points | none |
| The coin's supply | not read | 945,083,810,587,926 |
| Fees charged, in basis points | 20 to the pool, 5 to the protocol, 100 to the creator | 2, 93 and 30 |

The pool quoted in SOL is charged the row of its market cap, 18,643,470,053
lamports: the first of the 25 the fee config holds, whose second starts at
420 SOL. The pool quoted in a token is charged the config's row for such a
quote, at the creator rate its own account carries, which stands while the
byte at 940 of `GlobalConfig` is set.

The quote mint's `TransferHook` extension is the 64 bytes from 170 of its
account, with no program in it.
