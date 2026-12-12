# Accounts recorded from mainnet

The template has none: its pool is made up and written by hand in
`tests/module.rs`. A module's folder keeps here the bytes of the accounts
its tests open, as mainnet held them, and says for each where it is from:

| File | Account | Slot | What it is |
|---|---|---|---|
| `pool-<name>.bin` | `<address>` | `<slot>` | the shape this pool brings: a deep pool, a pool of one atom a side, a paused pool, a mint under Token-2022 |

The same pools are the conformance bench's cases
(`conformance/cases/<module>-<name>/`), recorded with its `record` tool:
see [adding a protocol](../../../../docs/add-a-protocol.md#4-record-the-cases).
`swaps.in` then lists what the venue's program paid on them, which the
module's tests hold every quote to.
