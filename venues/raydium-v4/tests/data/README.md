# Accounts recorded from mainnet

The bytes of accounts as mainnet held them (`getMultipleAccounts`, `base64`,
commitment `finalized`): nine pools, each with its two vaults, read in one
call each at the slot of its row. They are the pools of the conformance
bench's cases, copied as that bench recorded them.

| File | Pool | Slot | What it is |
|---|---|---|---|
| `pool-sol-usdc.bin` | `58oQChx4yWmvKdwLLZzBi4ChoCc2fqCUWBkwMihLYQo2` | 469,289,436 | a deep pool, SOL its coin and USDC its pc |
| `pool-ray-sol.bin` | `AVs9TA4nWDzfPJE9gGVNJMVhcQy3V9PGazuz33BfG2RA` | 469,290,700 | SOL its pc, made beside a market of the first order-book program |
| `pool-coin-sol.bin` | `EP2ib6dYdEeqD8MfE2ezHCxX3kP3K2eLKkirfPm5eyMx` | 469,290,765 | a coin of six decimals against SOL |
| `pool-fees-owed.bin` | `HVNwzt7Pxfu76KHCMQPTLuTCLTm6WnQ1esLv4eizseSv` | 469,290,624 | a pool that owes fees out of both its vaults |
| `pool-waiting.bin` | `G25rSy17LAMCKbJhovPrKfSjKFbYoG5GaabTLRoBAbg8` | 469,291,831 | a pool that opened and still waits for its first trade |
| `pool-huge-coin.bin` | `XYByr3ixhVBgvBdy5WG6UAKrLWsSuzMNwhL498nxApJ` | 469,290,997 | another, whose coin vault holds nine hundred quadrillion atoms |
| `pool-not-open.bin` | `2gXeFuh4gBbBnFdnq99Lxt1jeULveb7oNjysr8gga4K2` | 469,290,878 | a pool that opens a year after its slot |
| `pool-frozen-vault.bin` | `2Ukcbvgw2CsP1CcqbyfjZZcdqpowQCxnkft8AqfFHdUz` | 469,290,823 | a pool whose coin vault its coin's issuer froze |
| `pool-one-atom.bin` | `cz6MXAapYosW9uM5LaJZxe7pTmz1vNuT1BhgVFNLt9W` | 469,290,940 | a pool of one atom a side |

A pool's vaults are `vault-<name>-coin.bin` and `vault-<name>-pc.bin`.
`cases.in` lists each pool with its vaults' addresses and the clock of its
slot.

## What the program answered

`swaps.in` is 1,350 swaps asked of the venue's own program on these
accounts in the conformance bench, at a slippage of zero: 804 it ran, and
546 the module has no number for. Each row names its pool, the bytes
written into its accounts before the swap (none for the pool as recorded),
the seconds of the clock, the direction, the mode, the amount, and what
the program paid or took with the fee the module stated. The bench held
each number to the program, and the fee to what the program's own two
reserves and its payment leave.

The bytes written are states the recorded pools do not have:

- the fees a pool owes out of its vaults, the eight bytes at 192 and at
  200: up to all a vault holds, and past it;
- the fee, the two numbers at 176 and 184: none, the same fee over another
  denominator, three sevenths, all but a ten-thousandth, the whole swap,
  over nothing;
- the status, the eight bytes at 0, at each of the program's seven, and
  the time a pool opens at, the eight at 224, around the clock;
- a vault's state, its byte 108: frozen, and thawed on the pool whose
  vault is frozen on chain.

`swap-row.bin` is the 96 bytes of this venue's row in the config of the
`swap` program's reference deploy (the third row of
`6FnGsVD12kgwbjhdcqwVZZ2s53FXiTmj6hmt9nms4bww`, from byte 320).
