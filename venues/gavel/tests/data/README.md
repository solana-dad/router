# Accounts recorded from mainnet

The bytes of each pool's account as mainnet held it, copied from the
conformance bench's cases (`conformance/cases/gavel-<name>/accounts/`) as its
`record` tool read them, each case in one call at its slot. A quote reads the
pool's account alone.

| File | Pool | Slot | What it is |
|---|---|---|---|
| `pool-deep.bin` | `CcWf5D6BhUTv2tD4ebFFcmCdTUgBWMc8CqqoJvFHGGXi` | 483,932,572 | the deepest pool: 616 SOL against a coin of six places, 30 basis points all of them the protocol's |
| `pool-thin.bin` | `DKz5Xas68tUsSeFjvVEMqjRzX7Rdajbwrv7UYWs1hMTp` | 483,932,630 | 0.57 SOL against a coin of six places, at the same fee |
| `pool-no-fee.bin` | `5QMr9VQBwJgw3szyYoFm1EZeCFaQvPDULAxjaUNseYwp` | 483,932,689 | a pool of no fee; its snapshot, of a window long past, apart from its reserves |
| `pool-lp-share.bin` | `WkvtoW3tqGUGxeW7bs5eHZtXFKvxEDcBp8LNAaUTHFB` | 483,932,748 | 1.6 SOL against 8 · 10¹⁷ atoms of a coin of nine places, 25 basis points, the protocol's part 10% |
| `pool-other-quote.bin` | `FbC13hkMbmUQYcfH9mWzvYWQrapnABoEbcyYoLGm3hxs` | 483,932,807 | a pool quoted in another token than SOL, of no fee |
| `pool-empty.bin` | `NLVoHSyoayHb9FtFft1ukXjpXxL1G9CBgJwjbKYzXp6` | 483,932,872 | no LP shares and no reserves: opened, stopped by its bytes, not priced |

`swaps.in` lists what the program paid on the same accounts in the bench,
at each case's slot, which the module's tests hold every quote to.
