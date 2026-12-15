# `swap` v1 — protocol reference

The byte-level definitions are in [`dad-wire`](../crates/wire/src/). All
integer fields are little-endian unless the wire type specifies otherwise.
This reference uses the same section numbers as the wire and program comments.
It describes the source in this repository, whose build is the recorded
deploy's executable (§18); §19 lists the rules of policy in which it differs
from the executable deployed before it.

## 0. Invariants

The payer signs once. Every writable account under the payer's control is
classified and snapshotted. A route must leave each protected balance within
its claimed interval, and leave token identities intact. There is also a
per-leg rate bound with a shared slack budget. The program does not take
custody between calls and knows venues only by config row.

## 1. Source layout

`lib` dispatches, `prelude` validates without CPI, `exec` runs the legs, and
`epilogue` checks the outcome. `admin` handles config instructions. `acct`,
`tlv`, `heap`, `cpi`, `sys` and `math` implement the runtime primitives.

## 2. Identity and constants

[`consts.rs`](../crates/wire/src/consts.rs) defines the reference address,
program IDs, tags, limits and flags. Wire version and config layout version
are separate.

### 2.1 One ELF, multiple deploys

The runtime supplies the executing program address. A config is the canonical
PDA with seed `b"config"` under that address; it records its bump. ProgramData
is the PDA derived by the upgradeable loader from the program address. The
reference address is used by clients, not as the program's on-chain identity.
One deploy cannot authorize a write to another deploy's config.

## 3. Instruction dispatch

Tag `0x01` selects `SWAP`. The seven admin tags (`0xA0` to `0xA6`) and their
argument lengths are in [`admin.rs`](../crates/wire/src/admin.rs). Other tags
are refused.

## 4. `SWAP` instruction data

[`wire.rs`](../crates/wire/src/wire.rs) specifies the byte offsets, validates
lengths and reserved bits, and exposes borrowed views into the data.

| Section | Part | Shape |
|---|---|---|
| 4.1 | Header | 20 bytes, plus 4 with `FEE_PRESENT` |
| 4.2 | Claim | 10 bytes, optionally extended by `HI_EXPLICIT`, `ATA_GATE`, `RECIPIENT` |
| 4.3 | Literal | 32 bytes each |
| 4.4 | Step | Header, indexed account metas, patches, predicates and CPI payload |
| 4.5 | Patch | 11 bytes, optionally extended by XOR, constant and divisor operands |
| 4.6 | Predicate | Opcode-specific arguments; existing opcode numbers are stable |
| 4.7 | `Amt32` | Compact amount with [`amt32`](../crates/wire/src/amt32.rs) rounding rules |
| 4.8 | Builtin | `WRAP_SOL` and `UNWRAP_WSOL`, selected by the top bit of the step kind |
| 4.6.1 | `JIT` | Opcode 3, generation 2: the step is a candidate of a group priced at execution |

The stream orders claims, literals, then steps. Account indices refer to the
top-level instruction accounts; index 0 is the payer and index 1 the config.

### 4.6.1 `JIT` groups

A venue step whose predicates hold a `JIT` predicate (opcode 3, 35 bytes
with the opcode, generation 2: only in a wire of `ops_ver` 2) is a
**candidate**. Consecutive candidates on the same `src_ix` and `dst_ix`,
two to four of them, are one **group**; every candidate of a group has the
group's rate words. A candidate that follows a candidate on the same two
accounts belongs to its group instead of chaining from it (§10); a fifth,
or one at another rate, is `MalformedWire`. A step holds at most one
`JIT` predicate.

The body: `kernel` (1 byte), `max_legs` (1 byte, 1 to 4, read on the
group's first candidate), two `u32` fee words, then eight 3-byte terms. A
term is an account byte (0 absent; bit0-5 the index, bit6 subtract,
bit7 reserved but in kernel 2) and the `u16` offset of a little-endian
value in that account's data. The account of every term of kernels 1
and 2, and of kernel 3's `√P` and `L` reads, is among the candidate's
metas `1..A` (`LegNotInStep`); kernel 3's position and tick reads and
kernel 4's reads may name any account of the instruction. Three kernels:

- **1, a constant product**: four terms for the input reserve and four for
  the output reserve (`u64` each, at least one a side), `fee_in_ppm` and
  `fee_out_ppm` below 10⁶. `out = ⌊net · y / (x + net)⌋` less
  `⌈out · f_out / 10⁶⌉`, with `net` the input less `⌈in · f_in / 10⁶⌉`.
- **2, a curve** (a launch curve, or a constant product whose fee is a
  tier): two terms each for the
  input reserve, the most the venue takes, the output reserve and the most
  its product pays before fees (an empty cap is none; bit7 reads an `i64`).
  The fee words hold a mode (bits 16-23 of the second) and three fee
  shares in basis points, or one rate in millionths: a buy that spends an
  exact amount with the shares on top, each rounded up on its own and
  priced one atom short (optionally only where the venue takes the spend
  whole); a sale less each share; one rate on the input or on the output.
  A share past a cap is priced at nothing.
- **3, a turn of concentrated liquidity**:
  term 0 reads `√P` and term 1 `L` (`u128` each); the fifth term names a
  literal holding the range the quote held (`lower`, `upper`) and the
  direction. The candidate is priced only while `√P` is in that range and
  the whole share stays in it, where no tick is crossed:
  `dad_num::cl::in_range_exact_in`, the step the modules are proved with.
  The fifth term's third byte 1 is its **position form** (Meteora DAMM
  v2, one position between two fixed prices): `L` in Q64 of `√P`, the fee
  a numerator over 10⁹ in the input's or the output's fee word, the third
  term reading what the pool tracks of the output, which a share cannot
  be paid past (`dad_num::cl::position_exact_in`).

- kernel 3's walk form (byte two of term four is 2): the turn walks across
  up to two ticks. Terms five and seven read each tick's net liquidity
  (an `i128`, the second optional), term six names the literals of the
  turns after them (`0xFF`: none). The first turn's bound toward the move
  is the first tick; past it the tick's liquidity comes or goes (taken
  going down) and the next turn runs to its literal's bound, as
  `dad_num::cl::walk_exact_in` walks it with the fee on the input; an
  input past the last turn is priced at nothing.

- kernel 4, a pair of liquidity bins (`dad_num::bins::exact_in`):
  term zero reads the pair's active bin (its bin step two bytes on), term
  one its fee block (the parameters, then the variable ones, as the pair's
  account lays them from byte eight), terms two, three and five name its
  bin arrays in the swap's order, byte zero of term four is its flags (1
  sells X for Y, 2 the fee is on the input, 4 its bins' orders sell) and
  byte one the most bins a quote walks; no fee word. The fee's references
  are the pair's at the clock's time. From the active bin, in each array
  from the bin the swap enters it at, each bin at its price and rate, its
  liquidity then its orders sold whole while the input lasts.

- the split's shares (bit 7 of `max_legs`, `JIT_SPLIT_SHARES`): the
  instruction's last literal holds them, four `u64` in the candidates'
  order. The program prices them with the kernels too and runs them, each
  candidate held to its own step's minimum as its route alone, wherever its
  own sharing pays no more, or the kernels cannot price them whole, or its
  own sharing finds nothing (`dad_wire::jit::choose`): no `LegRate` then.
  A group so runs what its split would wherever it cannot show it does
  better.

When execution reaches a group's first candidate, the program reads every
candidate's state (a term outside its account's data prices that
candidate at nothing) and shares the running amount among them
([`jit.rs`](../crates/wire/src/jit.rs)): where every candidate is of
kernel 1, at equal marginal price of their fee-adjusted curves, at most
`max_legs` of them, none under 1/64 of the input, served only where their
quotes together pay more than the best candidate alone; otherwise by
sixteenths (`split_fine`): each sixteenth of the input to the candidate it
pays most on top of what that candidate holds, among those that still serve
their share with it (a concentrated pool within its turn, a curve within its
cap), then a half, a quarter, an eighth and a sixteenth of one moved
between two candidates wherever that pays more; with `max_legs` under the
candidates, among the `max_legs` that pay most for the first sixteenth.
The best candidate alone, or the best two at a quarter, a half or three
quarters, is kept where it pays more. A group whose sixteenths find no
candidate to serve them is priced at nothing. Each candidate
with a share runs as a step whose running amount is its share; its venue's
minimum is the kernel's quote of the share less the slack ceiling; a
candidate with no share is not called and its event record is zero. The
group's rate (the floor's, or a route's own where lower) and slack are
held once, on what its candidates took and paid together (§10), at the
lowest slack ceiling among the rows called. A group no
candidate of which pays anything is `LegRate` of its first step. Each
candidate with a share runs as a step whose running amount is its share
(its patches see the share); a candidate with no share is not called and
its event record is zero. The group's rate and slack are held once, on
what its candidates took and paid together (§10), at the lowest slack
ceiling among the rows called. The claims are unchanged: the minimum the
route delivers is enforced in the epilogue as for any route.

## 5. Prelude

In order: parse the wire; check accounts; check this deploy's config and pause
flag; check the deadline; classify and snapshot; check claims and gates;
validate steps; check the fee; run `IX_GUARD` unless the config turns it off
and the instruction does not ask for it; require boundary coverage. None of this invokes another program.

## 6. Account classification

Classify payer-controlled writable token and System accounts. Initialized token
accounts must have the token account shape: an extended mint is not an account,
nor is a 355-byte multisig, whose signer addresses anyone chooses and can make
read as a token account of any owner. Track the amount for non-native tokens,
and lamports above reserve for wrapped SOL: synchronizing an already funded
account must not create measured output. An eligible third-party recipient is
protected by its own positive claim.

The classification is by owner: a token account belongs to the payer when its
owner field is the payer. A writable token account of another wallet that
names the payer its delegate or close authority is not classified, and a
venue holding the payer's signature can spend or close it. That takes a
builder that names the account writable and a venue that misuses the
signature; the same transfer out of an account the payer owns is
`UndeclaredUserDelta`. `describe` tells the signer so, beside the accounts of
other programs the wallet has an authority over.

## 7. Claims and coverage

Claims bind signed balance changes. Freshness, ATA and recipient flags add
constraints rather than replacing the balance check. Boundary coverage requires
the appropriate source ceiling, output floor and account gates. The wallet and
mint claimed by an ATA must agree with the account and its derived address.

### 7.1 Token-2022 mint gate

Read the mint extension TLVs in place, rejecting malformed data and extension
types excluded by the deploy's mask. The gate applies to the mint, separately
from token-account checks in §11.1.

## 8. Optional integrator fee

A fee requires `FEE_PRESENT` and a nonzero rate at or below `max_fee_bps`.
A fee account cannot be the debited account. Token fees use a writable token
account for the same mint and token program; a recipient's account cannot be
debited. A pinned fee destination must be the configured authority for a
native fee, or its token account for a token fee. There is no automatic fee.

The fee is `floor(base × fee_bps / 10,000)`. Use the header amount (including
any exact-out margin) for input fees and the last leg's measured output for
output fees. Input fees leave before the first leg; output fees leave after
the last leg, before the destination claim is checked. A fee rounded to zero
makes no transfer.

## 9. `IX_GUARD`

Read the Instructions sysvar and disallow later writes to protected accounts
except another swap of this deploy, or an eligible token account close
returning its lamports to the payer. The guard is on for every `SWAP` of a
deploy whose config does not set `IX_GUARD_OFF`. Where the config sets it,
the guard runs only for an instruction whose header asks for it
(`F_IX_GUARD`). A guarded instruction must name the Instructions sysvar
among its accounts, or it is refused `Coverage(6)`; a later write to a
protected account is `SiblingTouchesUserAccount`. Anything else a
transaction does to the payer's accounts, a tip among them, goes before a
guarded swap.

## 10. Executing steps

For each step: apply the allowed patches, snapshot predicates and balances,
invoke the venue or builtin, then check measured changes and predicates. Carry
the output as the next running amount. A `JIT` group (§4.6.1) is one hop:
its candidates are priced when it is reached, each runs on its share, and
the rate is held on the group's totals, whose output is the next running
amount. Each leg has its own rate, and any
permitted shortfall debits the remaining route slack. A venue is called only
through a live row; an intra-CPI custody row is not eligible.

## 11. Epilogue

Re-read balances, check the signed intervals and verify protected account
identity. For token accounts this includes the program, mint, authorities and
state; check lamports as well as the measured token balance. Emit the event
only after all checks pass.

### 11.1 Token account extensions

Check extended account layout and state separately from the mint extension
mask, using `tlv` and `epilogue` in the program.

### 11.2 Event

[`event.rs`](../crates/wire/src/event.rs) defines the binary event. It includes
the route input, leg results, fee and slack used. The instruction can request
a separate runtime compute-units log.

## 12. Config and admin

### 12.1 Config layout

Length 10,208 bytes, version 2. The header is 128 bytes, followed by 105 rows.
See [`config.rs`](../crates/wire/src/config.rs) for offsets, flags, row validation
and tombstone semantics. The flags are `PAUSED` (swaps refused `Paused`),
`FEE_PINNED` (§8) and `IX_GUARD_OFF` (§9); another bit is refused.

### 12.2 Venue row

Each 96-byte row has the callee program address, registry ID (the venue
number), slack and impact bounds, capability bits and up to three 18-byte
floor rules. A zero program address below the high-water mark is a tombstone,
not a free slot. Among the live rows both the program address and the venue
number are unique; a tombstone holds neither. A venue number is below `0xFF00`:
from there up the numbers are the builtins' tags in the event (§11.2).

### 12.3 Floor rule

A rule matches an instruction discriminator and optionally length, a mode byte
and a zero range. An output-minimum patch at the rule's offset is permitted only
when those identifying fields still match and no patch rewrites them.

### 12.4 Admin instructions

`INIT_CONFIG` checks the loader's upgrade authority and initializes the
canonical config PDA, paused or not. `SET_VENUE` writes a row, appending at the
high-water mark or updating a live row subject to the wire's validation: an
update keeps the row's program address and may change its venue number; a
venue number another live row holds is refused (`BadAdminArgs`), in a new slot
as in an update. `TOMBSTONE_VENUE` removes a live row without freeing the slot.
`SET_PARAMS` sets the fee authority, the two ceilings, the flags and the
Token-2022 denylist without rewriting rows; it keeps the pause it finds, and
parameters that name `PAUSED` are refused (`BadAdminArgs`). `SET_PAUSE` (one
byte, 1 or 0) sets or clears the pause and writes no other byte of the config.
`PROPOSE_ADMIN` and `ACCEPT_ADMIN` implement an admin handoff. Pausing swaps
does not pause admin.

## 13. Errors

[`error.rs`](../crates/wire/src/error.rs) defines stable custom codes in the
program's own range. The validation stages above explain which checks precede
execution.

## 14. Arithmetic

Rates, floors, fees and price impact use integer arithmetic. Floors round up,
fees round down and slack consumed by a shortfall rounds up. The arithmetic
implementation has host tests for wide products and division.

## 15. Memory

There is no dynamic allocator on chain. The fixed arena takes CPI arrays,
snapshots and scratch buffers out of 4 KiB stack frames. See
[`heap.rs`](swap/src/heap.rs) for field layouts and size assertions.

## 16. Router encoder

See [Building a route](../docs/build.md) for how the router chooses direct or
program execution, sets claim bounds and orders the surrounding instructions.

## 17. Proofs

The host tests check wire decoding and arithmetic. The in-process Solana VM
checks actual ELF execution with recorded venue accounts, as described in the
[conformance guide](../conformance/README.md). The config proof also rebuilds
a module's row and registers it on a separate offline deploy, and holds the
rules of §19 on the executable: the pause, the venue numbers. The frozen corpus
(`conformance/swap-corpus`) replays 107 `SWAP` instructions on a fixed scene
with a test-only venue, each to its verdict, exact error and balance changes,
and every one that lands again with the guard on and off.

## 18. Reproducing the executable

See [the build instructions](README.md). The source's identity is
[`build.txt`](build.txt), which the recorded deploy runs since slot 480,401,259
([its case](../conformance/cases/swap-deploy/case.txt)). Each hash is over the stripped SBPFv3 ELF. A source
location change can change the ELF even if program behavior is unchanged. The
loader's ProgramData allocation is a separate limit.

### 18.6 Comparing to the recorded deploy

The fixture records the deployment slot, ProgramData size, executable size
and executable hash separately. Neither the loader metadata nor zero padding
after the ELF is part of the executable hash.

## 19. Compatibility changes are separate

Changing config policy, wire validation or how the router uses instruction
flags is not part of reproducing the executable. Document each such change and
run the same proofs against the resulting artifact before an upgrade.

This source differs from the executable deployed at the reference address
until slot 477,730,301 (`e6f22276…`) by five rules of policy, each
held by a proof on the executable:

1. **A pause touches only what it pauses.** `SET_PAUSE` writes the pause flag
   and no other byte; `SET_PARAMS` cannot write it (§12.4). The previous
   executable paused through `SET_PARAMS`, which rewrote every parameter with
   it, the Token-2022 denylist among them.
2. **A venue number is unique among the live rows, and the admin may change
   it** (§12.2, §12.4). The previous executable did not check it: one config
   could hold the same number in all 105 slots.
3. **`IX_GUARD` is on unless the config turns it off** (§9). The previous
   executable ran it only where an instruction asked for it.
4. **A multisig is not a token account** (§6). The previous executable
   classified a 355-byte Token or Token-2022 multisig laid out as a token
   account of the payer's, with the account type at 165, as one.
5. **A venue number is below `0xFF00`** (§12.2). The previous executable let
   the admin give a row a builtin's tag, which the event then gave that
   venue's legs.

The `JIT` build (`f0f88aed…`, deployed at slot 479,858,028; `c084aa34…`
ran from slot 477,730,301 until then) adds two rules of wire, held by the frozen
corpus and `conformance/tests/route_jit.rs`:

6. **Generation 2 and opcode 3 are known** (§4.6.1). An executable before
   it refuses a wire of `ops_ver` 2 with `OpsVersionTooNew` and a predicate
   of opcode 3 with `UnknownOpcode`; this one reads them as a `JIT` group.
   A route without `JIT` is still written in generation 1
   (`OPS_VER_BASE`), which every executable reads, so a router that
   writes groups only where the deploy runs this build is compatible
   both ways. The corpus's two blobs that pinned the old refusals now pin
   the next ones (`ops_ver` 3, opcode 4).
7. **A patch may divide** (§4.5). Bit 5 of a patch's source byte, reserved
   before (`ReservedNotZero`), is `DIV`: an 8-byte divisor follows the
   patch's other operands, and the value written is the running amount
   over it rounded down, or the per-leg floor over it rounded up; never on
   a constant, never zero (`MalformedWire`). It is for a venue that counts
   in lots (an order book's): a route writes its input and its minimum in the
   venue's units, and the source claim keeps what is under a lot.
   Bits 6-7 stay reserved; the corpus blob that pinned bit 5 pins bit 6.

The build after it (this source, `e88f9e2f…`, deployed at slot
480,401,259) changes no rule of wire, only how a group is shared:

8. **A group not all of kernel 1 is shared by sixteenths** (§4.6.1). The
   build before it shared it as the best candidate alone or the best two at
   quarters, which priced at nothing an input that each concentrated pool
   crosses a tick for alone though two of them serve it within their turns.
   A router prices a group as the build the deploy runs shares it
   (`dad_assembler::jit::priced`, its `Sharing`), and folds only where
   that pays the split's quote.
9. **Kernel 3 walks across ticks** (§4.6.1). Byte two of term four may be
   2, with the reads and literals of its walk form; the build before it
   refuses that byte past 1 (`MalformedWire`), and a router sends the walk
   only to a deploy that runs this build.
10. **Kernel 4 prices a pair of liquidity bins** (§4.6.1); the build
    before it refuses kernel 4 (`MalformedWire`).
11. **A group weighs the split's own shares** (§4.6.1): bit 7 of
    `max_legs` names them in the last literal; the build before it refuses
    a `max_legs` past four (`MalformedWire`).
