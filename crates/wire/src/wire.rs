//! The wire of `SWAP` (SPEC §4), read in place, and its static checks.
//!
//! Two levels, because the SPEC puts them at two different points of the prelude:
//!
//! - [`SwapView::parse`] is **point 1** (SPEC §5): the SHAPE rules of
//!   §4, which depend only on the bytes and on the number of accounts. After a
//!   successful parse the iterators re-read bytes already validated, so they do
//!   not stop before the counts of the header.
//! - the other checks that depend only on the bytes but that the SPEC puts
//!   AFTER the accounts and the config (points 3, 6, 7, 8, 10): chaining,
//!   `RecipientInvalid`, the signer bit of the metas, the `expect` of the patches,
//!   `PRICE_LIMIT`, the absolute caps of the config, the coverage the claims
//!   can give. They live in separate methods, which the program calls in their
//!   place among the account checks; [`SwapView::check_static`] runs them all
//!   in a row for callers with no accounts and no config (the builder, `describe`).
//!
//! Keeping them out of the parse is not a detail: "the first one that fails gives
//! the error" (§5), and a `HopChainBroken` returned at point 1 would win over
//! a `Paused` of point 3 or over a `LegNotInStep` of the next step.
//!
//! The parser is **total**: no input makes it panic, no access leaves
//! the slice (every read goes through `get`), no `unsafe`. The fuzzer
//! (`crates/wire/fuzz`, a deploy gate) and the proptests of this crate prove it.
//!
//! # Point 1: the order of the parse
//!
//! It is the order of the stream: a field is checked when it is read, and a
//! missing byte is `MalformedWire` at the point where it is missing. The first
//! check that fails gives the error; the tests pin every code. Where the
//! SPEC does not name the error (counts, `A == 0`, `D > 4096`, `owner_lit_ix`,
//! `len == 0`) it is `MalformedWire`.
//!
//! **Header**
//! 1. empty data, or `tag != 0x01` ⇒ `BadTag`;
//! 2. fewer than 2 bytes ⇒ `MalformedWire`; `ops_ver == 0` ⇒ `MalformedWire`;
//!    `ops_ver > OPS_VER_MAX` ⇒ `OpsVersionTooNew` (the 2 bytes are enough: a
//!    client newer than the program gets a readable error, not a
//!    `MalformedWire` on the rest);
//! 3. fewer than 20 bytes ⇒ `MalformedWire`;
//! 4. reserved bits of `flags` (bit3, bit5-7) ⇒ `ReservedNotZero`;
//! 5. `n_claims > 16`, `n_steps` outside `1..=32`, `n_lits > 16` ⇒
//!    `MalformedWire` (in this order);
//! 6. fee: with `FEE_PRESENT` the 4 bytes of the tail are there
//!    (`MalformedWire`), `reserved` (the fourth) `!= 0` ⇒ `ReservedNotZero`,
//!    `fee_bps == 0` ⇒ `MalformedWire`, `fee_acct_ix` out of range ⇒
//!    `AccountIndexOutOfRange`; without `FEE_PRESENT` the tail does not exist and
//!    `FEE_ON_INPUT` set ⇒ `MalformedWire`;
//! 7. `deadline_unix == 0` ⇒ `MissingDeadline`;
//! 8. `amount_in == 0` ⇒ `ZeroAmount`.
//!
//! **Claim**, for each one in order:
//! 1. the 10 fixed bytes are there (`MalformedWire`);
//! 2. `acct_ix` ⇒ `AccountIndexOutOfRange`;
//! 3. `cflags` bit6-7 ⇒ `ReservedNotZero`;
//! 4. with the `EXPLICIT` form (bit4-5 zero): the 8 bytes of `hi` are there
//!    (`MalformedWire`); with the other three, `hi` is `i64::MAX`, `0` or `lo`;
//! 5. the form is not the canonical one of `[lo, hi]` ([`hi_form`]) ⇒
//!    `MalformedWire`;
//! 6. `lo > hi` ⇒ `MalformedWire`;
//! 7. with `ATA_GATE`: the 2 bytes are there (`MalformedWire`), `mint_ix` ⇒
//!    `AccountIndexOutOfRange`;
//! 8. with `RECIPIENT`: the byte is there (`MalformedWire`), `owner_lit_ix ≥ n_lits`
//!    ⇒ `MalformedWire`;
//! 9. `acct_ix` already used by an earlier claim ⇒ `DuplicateClaim`.
//!
//! **Literal**: `32 · n_lits` bytes are there (`MalformedWire`).
//!
//! **Step**, for each one in order:
//! 1. the 16 fixed bytes are there (`MalformedWire`);
//! 2. builtin `kind_slot` of unknown kind ⇒ `UnknownOpcode`;
//! 3. `src_ix`, then `dst_ix` ⇒ `AccountIndexOutOfRange`;
//! 4. `src_ix == dst_ix` ⇒ `HopChainBroken` (§4.4; the chaining between steps
//!    belongs to point 7);
//! 5. `A > 64`, or `A == 0` on a venue step ⇒ `MalformedWire`;
//! 6. `D > 4096` ⇒ `MalformedWire`;
//! 7. builtin, the shape of §4.8: `A` different from the table, `P`, `Q` or `D`
//!    non-zero, rate words that differ, or the payer (index 0) not on the side
//!    of the table (`UNWRAP_WSOL`: `dst_ix == 0`; `WRAP_SOL`: `src_ix == 0`)
//!    ⇒ `BuiltinStepInvalid`;
//! 8. Amt32 exponent of `rate_num`, then of `rate_den` ⇒ `RateExponentOutOfRange`;
//! 9. `rate_num` or `rate_den` that decodes to 0 ⇒ `Coverage(8)`;
//! 10. metas: the bytes are there (`MalformedWire`, for all `A` together); then
//!     one by one: index ⇒ `AccountIndexOutOfRange`; builtin: bit6 or bit7
//!     ⇒ `BuiltinStepInvalid` (the table wants them readonly and non-signer);
//!     venue, meta 0: bit6 or bit7 ⇒ `MalformedWire`;
//! 11. venue: `src_ix` or `dst_ix` absent from the metas `1..A` ⇒ `LegNotInStep`;
//! 12. patches, one by one: the 11 fixed bytes are there (`MalformedWire`);
//!     unknown source ⇒ `UnknownOpcode`; bit5-7 ⇒ `ReservedNotZero`;
//!     mask and value are there (`MalformedWire`); `off + 8 > D` ⇒
//!     `MalformedWire`; overlapping an earlier patch of the step ⇒
//!     `MalformedWire`;
//! 13. predicates, one by one: the opcode is there (`MalformedWire`); `op ≥ 3` ⇒
//!     `UnknownOpcode`; the body is there (`MalformedWire`); generation
//!     `> ops_ver` ⇒ `MalformedWire`; then
//!     - `PRICE_LIMIT`: `off + 16 > D`, `lo_lit ≥ n_lits`, `hi_lit ≥ n_lits`,
//!       a patch of the step that touches `[off, off+16)` ⇒ `MalformedWire`;
//!     - `IMPACT`: `in_ix`, then `out_ix` ⇒ `AccountIndexOutOfRange`;
//!     - `DATA_CHANGED`: `acct_ix` ⇒ `AccountIndexOutOfRange`, `len == 0` ⇒
//!       `MalformedWire`;
//! 14. the `D` bytes of the venue are there (`MalformedWire`).
//!
//! **End**: extra bytes after the last step ⇒ `MalformedWire`.
//!
//! An account index is out of range (`AccountIndexOutOfRange`) if it is
//! `≥ min(n_accounts, MAX_ACCOUNTS)`. It is the `n_accounts` the program
//! sees: the entrypoint (`program_entrypoint!(process, 64)`) skips the accounts
//! past the 64th, and a 6-bit meta names no others.
//!
//! # After point 1: the static checks, and where the program calls them
//!
//! The program calls them in their place, among the account checks; here there
//! is only the part that depends on the bytes.
//!
//! - **Point 3** (config): `fee_bps ≤ max_fee_bps` (`FeeTooHigh`), then
//!   `slack_budget_bps ≤ max_slack_bps` (`SlackTooHigh`). Without a config the
//!   caps that every config respects are checked (`MAX_FEE_BPS_CAP`,
//!   `MAX_SLACK_BPS_CAP`, SPEC §12.1).
//! - **Point 6**, for every claim, after its checks 1-5 of §7:
//!   [`Claim::check_recipient`] (`RecipientInvalid`).
//! - **Point 7**, for every step `i`, after the venue or builtin checks
//!   on the accounts and on the config:
//!   1. [`Step::check_chain`] (`HopChainBroken`); then the legs on the accounts
//!      (`BadLegAccount`);
//!   2. [`Step::check_signer_metas`] (`IllegalSignerMeta`); bit7 against the
//!      writability in the instruction belongs to the accounts, same error;
//!   3. [`Step::check_patch_expects`] (`LegPatch(i)`); then the permission of the
//!      `HOP_MIN_OUT` from the config (`MinOutPatchNotAllowed`,
//!      [`crate::config::min_out_permitted`]);
//!   4. [`SwapView::check_price_limits`] (`LegPriceLimit(i)`); then `IMPACT`,
//!      first the caps, then the accounts ([`Step::check_impacts`] for the bytes alone).
//!
//!   The SPEC puts them in a row: all the `expect` before the permissions, all the
//!   `PRICE_LIMIT` before `IMPACT`, all the caps before the accounts of `IMPACT`.
//! - **Point 8**: an account does not pay the fee to itself; if `fee_acct_ix` is
//!   the index of the debited account, `F == C` is certain (`FeeAccountInvalid`).
//! - **Point 10**: the coverage bits the claims can give if every gate
//!   passes ([`SwapView::static_coverage`]); one of `COV_ALWAYS` is missing ⇒
//!   `Coverage(b)`, the lowest.

use crate::amt32;
use crate::bytes::{array_at, i64_at, ref_at, u128_at, u64_at, u8_at};
use crate::consts::*;
use crate::error::{check_coverage, SwapError, SwapError::*};

// ---------------------------------------------------------------------------
// Meta
// ---------------------------------------------------------------------------

/// An account of a step: the index in the instruction and the two privileges. On
/// the wire it is one byte (bit0-5 index, bit6 signer, bit7 writable), but the
/// value keeps the WHOLE index: a 64 given to the builder reaches `try_build` and
/// becomes `AccountIndexOutOfRange`, instead of being silently truncated into
/// the payer (64 & 0x3F = 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AcctMeta {
    index: u8,
    writable: bool,
    signer: bool,
}

impl AcctMeta {
    pub const fn new(index: u8, is_writable: bool, is_signer: bool) -> Self {
        AcctMeta {
            index,
            writable: is_writable,
            signer: is_signer,
        }
    }
    /// The meta of a wire byte: the index has 6 bits by construction.
    pub const fn from_byte(b: u8) -> Self {
        AcctMeta {
            index: b & META_INDEX_MASK,
            writable: b & META_WRITABLE != 0,
            signer: b & META_SIGNER != 0,
        }
    }
    /// The wire byte; `None` if the index does not fit in 6 bits.
    pub const fn to_byte(self) -> Option<u8> {
        if self.index as usize >= MAX_ACCOUNTS {
            None
        } else {
            Some(self.to_byte_lossy())
        }
    }
    /// The byte without a check, with the index truncated: only for
    /// `encode_unchecked`, which encodes even wrong builders on purpose.
    pub(crate) const fn to_byte_lossy(self) -> u8 {
        (self.index & META_INDEX_MASK) | self.privileges()
    }
    pub const fn index(self) -> u8 {
        self.index
    }
    pub const fn is_signer(self) -> bool {
        self.signer
    }
    pub const fn is_writable(self) -> bool {
        self.writable
    }
    /// The two privilege bits as they sit in the byte, without the index.
    pub const fn privileges(self) -> u8 {
        let mut b = 0;
        if self.writable {
            b |= META_WRITABLE;
        }
        if self.signer {
            b |= META_SIGNER;
        }
        b
    }
}

// ---------------------------------------------------------------------------
// Claim
// ---------------------------------------------------------------------------

/// The `hi` that the form `f` (bit4-5 of `cflags`) states, applied to `lo`;
/// `None` if the form is [`CF_HI_EXPLICIT`], that is if the 8 bytes follow.
pub const fn hi_implicit(f: u8, lo: i64) -> Option<i64> {
    match f & CF_HI_MASK {
        CF_HI_MAX => Some(i64::MAX),
        CF_HI_ZERO => Some(0),
        CF_HI_EQ_LO => Some(lo),
        _ => None,
    }
}

/// The CANONICAL form of `[lo, hi]`: the first that expresses it, in the order
/// `MAX`, `ZERO`, `EQ_LO`, and [`CF_HI_EXPLICIT`] if none does.
///
/// The order is an arbitrary one, but there must be ONE: re-encoding is the
/// identity on the bytes (`from_view(&v).build()` gives back the same bytes, the
/// fuzzer asserts it), so `[0, 0]` is written only as `ZERO`, never `EQ_LO`. The
/// format does have other redundancies (see `SwapBuilder::from_view`); the bit
/// values are in [`CF_HI_MASK`]. Any other form is `MalformedWire` at parse.
pub const fn hi_form(lo: i64, hi: i64) -> u8 {
    if hi == i64::MAX {
        CF_HI_MAX
    } else if hi == 0 {
        CF_HI_ZERO
    } else if hi == lo {
        CF_HI_EQ_LO
    } else {
        CF_HI_EXPLICIT
    }
}

/// An entry of the delta box (SPEC §4.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Claim {
    pub acct_ix: u8,
    /// The DECLARED flags: `FRESH`, `ATA_GATE`, `BOUNDARY`, `RECIPIENT`. The
    /// derived bits — the form of `hi` — are never here, neither when the
    /// claim comes from the parser nor when the builder builds it: they are
    /// what `[lo, hi]` IS, not a choice, and [`Claim::wire_cflags`]
    /// sets them when the bytes are written.
    pub cflags: u8,
    /// Minimum allowed delta; negative = the user spends.
    pub lo: i64,
    /// Maximum allowed delta.
    pub hi: i64,
    /// With `ATA_GATE`: `(mint_ix, ata_bump)`.
    pub ata: Option<(u8, u8)>,
    /// With `RECIPIENT`: the literal with the recipient's wallet.
    pub owner_lit_ix: Option<u8>,
}

impl Claim {
    /// `cflags` as it goes on the wire: `ATA_GATE` and `RECIPIENT` follow the
    /// optional fields and the form of `hi` follows the box, so flags and bytes
    /// cannot diverge. A claim whose declared flags do not match the
    /// fields is rejected by `try_build`.
    pub const fn wire_cflags(&self) -> u8 {
        let mut f = self.cflags & !(CF_ATA_GATE | CF_RECIPIENT | CF_HI_MASK);
        if self.ata.is_some() {
            f |= CF_ATA_GATE;
        }
        if self.owner_lit_ix.is_some() {
            f |= CF_RECIPIENT;
        }
        f | hi_form(self.lo, self.hi)
    }
}

impl Claim {
    pub const fn is_fresh(&self) -> bool {
        self.cflags & CF_FRESH != 0
    }
    pub const fn has_ata_gate(&self) -> bool {
        self.cflags & CF_ATA_GATE != 0
    }
    pub const fn is_boundary(&self) -> bool {
        self.cflags & CF_BOUNDARY != 0
    }
    pub const fn is_recipient(&self) -> bool {
        self.cflags & CF_RECIPIENT != 0
    }
    /// The bytes of the claim on the wire: 10, +8 with the explicit `hi`, +2 with
    /// the gate, +1 with the recipient.
    pub const fn byte_len(&self) -> usize {
        crate::budget::claim_bytes(self.wire_cflags())
    }
    /// SPEC §7 point 6: `RECIPIENT` requires `BOUNDARY`, `ATA_GATE` and
    /// `lo > 0` (`RecipientInvalid`). The program calls it at point 6 of the
    /// prelude, after checks 1-5 of the same claim.
    pub const fn check_recipient(&self) -> Result<(), SwapError> {
        if self.is_recipient() && (!self.is_boundary() || !self.has_ata_gate() || self.lo <= 0) {
            Err(RecipientInvalid)
        } else {
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------
// Step
// ---------------------------------------------------------------------------

/// The kinds of builtin step (SPEC §4.8): no venue, no config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BuiltinKind {
    /// The payer's wSOL → payer: `UnwrapLamports{Some(running)}` of Token.
    UnwrapWsol,
    /// payer → the payer's wSOL: System `Transfer` and `SyncNative`.
    WrapSol,
}

impl BuiltinKind {
    pub const fn from_u8(t: u8) -> Option<Self> {
        match t {
            BUILTIN_UNWRAP_WSOL => Some(BuiltinKind::UnwrapWsol),
            BUILTIN_WRAP_SOL => Some(BuiltinKind::WrapSol),
            _ => None,
        }
    }
    pub const fn as_u8(self) -> u8 {
        match self {
            BuiltinKind::UnwrapWsol => BUILTIN_UNWRAP_WSOL,
            BuiltinKind::WrapSol => BUILTIN_WRAP_SOL,
        }
    }
    /// The keys of the metas, in order (readonly, non-signer). The parser
    /// checks their number; the keys are checked by the program.
    pub const fn meta_keys(self) -> &'static [[u8; 32]] {
        match self {
            BuiltinKind::UnwrapWsol => &[TOKEN_PROGRAM],
            BuiltinKind::WrapSol => &[SYSTEM_PROGRAM, TOKEN_PROGRAM],
        }
    }
    /// `A` of the table.
    pub const fn n_accounts(self) -> usize {
        self.meta_keys().len()
    }
    /// The payer (index 0) is on this side: `UNWRAP_WSOL` arrives at it,
    /// `WRAP_SOL` starts from it.
    pub const fn payer_side_ok(self, src_ix: u8, dst_ix: u8) -> bool {
        match self {
            BuiltinKind::UnwrapWsol => dst_ix == 0,
            BuiltinKind::WrapSol => src_ix == 0,
        }
    }
    pub const fn name(self) -> &'static str {
        match self {
            BuiltinKind::UnwrapWsol => "UNWRAP_WSOL",
            BuiltinKind::WrapSol => "WRAP_SOL",
        }
    }
}

/// The `kind_slot` byte as read: bit7 = 0 venue (7-bit slot), bit7 = 1 builtin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StepKind {
    Venue { slot: u8 },
    Builtin(BuiltinKind),
}

impl StepKind {
    /// A builtin of unknown kind is `UnknownOpcode`.
    pub const fn from_byte(b: u8) -> Result<Self, SwapError> {
        if b & KIND_BUILTIN == 0 {
            return Ok(StepKind::Venue { slot: b });
        }
        match BuiltinKind::from_u8(b & KIND_VALUE_MASK) {
            Some(k) => Ok(StepKind::Builtin(k)),
            None => Err(UnknownOpcode),
        }
    }
    /// The wire byte; `None` for a slot beyond 7 bits.
    pub const fn to_byte(self) -> Option<u8> {
        match self {
            StepKind::Venue { slot } if slot & KIND_BUILTIN != 0 => None,
            _ => Some(self.to_byte_lossy()),
        }
    }
    /// The byte without a check, with the slot truncated (for `encode_unchecked`).
    pub(crate) const fn to_byte_lossy(self) -> u8 {
        match self {
            StepKind::Venue { slot } => slot & KIND_VALUE_MASK,
            StepKind::Builtin(k) => KIND_BUILTIN | k.as_u8(),
        }
    }
    pub const fn is_builtin(self) -> bool {
        matches!(self, StepKind::Builtin(_))
    }
}

/// The source of a patch's value (bit0-3 of `src_enc`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchSource {
    /// The measured `actual_out` of the previous hop; at hop 0 the seed.
    RunningIn,
    /// The floor of the leg, scaled by the remaining slack budget (SPEC §4.5).
    HopMinOut,
    /// The `value` that travels in the patch.
    Const,
}

impl PatchSource {
    pub const fn from_u8(s: u8) -> Option<Self> {
        match s {
            PS_RUNNING_IN => Some(PatchSource::RunningIn),
            PS_HOP_MIN_OUT => Some(PatchSource::HopMinOut),
            PS_CONST => Some(PatchSource::Const),
            _ => None,
        }
    }
    pub const fn as_u8(self) -> u8 {
        match self {
            PatchSource::RunningIn => PS_RUNNING_IN,
            PatchSource::HopMinOut => PS_HOP_MIN_OUT,
            PatchSource::Const => PS_CONST,
        }
    }
}

/// A compare-and-write in the venue blob: `cur = u64_le(data[off..off+8])`
/// (with XOR `cur ^= mask`) must equal `expect`, then the value is written there
/// (with XOR `v ^ mask`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Patch {
    pub source: PatchSource,
    pub xor_mask: Option<u64>,
    pub off: u16,
    pub expect: u64,
    /// `Some` iff `source == Const`.
    pub value: Option<u64>,
    /// `Some` with [`PS_DIV`]: the divisor of a running amount (rounded
    /// down) or of a per-leg floor (rounded up), at least 1; never on a
    /// `Const`.
    pub div: Option<u64>,
}

impl Patch {
    /// The `src_enc` byte of this patch.
    pub const fn src_enc(&self) -> u8 {
        let x = if self.xor_mask.is_some() { PS_XOR } else { 0 };
        let d = if self.div.is_some() { PS_DIV } else { 0 };
        self.source.as_u8() | x | d
    }

    /// The value written for the source's `v`: divided where the patch
    /// carries a divisor, a running amount rounded down and a floor up.
    pub const fn scaled(&self, v: u64) -> u64 {
        match (self.div, self.source) {
            (Some(d), PatchSource::HopMinOut) if d > 0 => v.div_ceil(d),
            (Some(d), _) if d > 0 => v / d,
            _ => v,
        }
    }
    /// 11 B, +8 with XOR, +8 with CONST, +8 with DIV.
    pub const fn byte_len(&self) -> usize {
        crate::budget::patch_bytes(self.src_enc())
    }
    /// True if its 8 bytes `[off, off+8)` touch `[start, start+len)`.
    pub const fn touches(&self, start: usize, len: usize) -> bool {
        spans_overlap(self.off as usize, PATCH_SPAN, start, len)
    }
    /// The value the patch expects to find, as a u64 of the blob
    /// (that is before the mask): what sits in the bytes of the wire.
    pub const fn expected_raw(&self) -> u64 {
        match self.xor_mask {
            Some(m) => self.expect ^ m,
            None => self.expect,
        }
    }
    /// The u64 to write in the blob for the value `v`.
    pub const fn encode_value(&self, v: u64) -> u64 {
        match self.xor_mask {
            Some(m) => v ^ m,
            None => v,
        }
    }
    /// The `expect` on the wire data (SPEC §5 point 7): true if it matches.
    pub fn expect_holds(&self, data: &[u8]) -> bool {
        match u64_at(data, self.off as usize) {
            Some(cur) => cur == self.expected_raw(),
            None => false,
        }
    }
}

/// `[a, a+la)` and `[b, b+lb)` touch. Two empty intervals touch nothing.
pub const fn spans_overlap(a: usize, la: usize, b: usize, lb: usize) -> bool {
    la > 0 && lb > 0 && a < b.saturating_add(lb) && b < a.saturating_add(la)
}

/// A predicate (SPEC §4.6), append-only opcodes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pred {
    /// `MIN + 1 < u128_le(data[off..off+16])` and `v + 1 < MAX`, with the bounds in
    /// the literals ([`price_limit_holds`]).
    PriceLimit { off: u16, lo_lit: u8, hi_lit: u8 },
    /// The realized impact on the two vaults does not exceed `cap_bps`.
    Impact { in_ix: u8, out_ix: u8, cap_bps: u16 },
    /// `sha256(account[off..off+len])` changes across the CPI.
    DataChanged { acct_ix: u8, off: u16, len: u16 },
    /// The step is a candidate of a `JIT` group (SPEC §4.6.1): the program
    /// reads its reserves at execution, prices it with `kernel`, and gives
    /// it its share of the group's input ([`crate::jit`]). `max_legs` is
    /// read on the group's first candidate.
    Jit(JitSpec),
}

/// The body of a `JIT` predicate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JitSpec {
    pub kernel: u8,
    /// How many candidates of the group may take a share (1 = pick the
    /// best only).
    pub max_legs: u8,
    /// The fee on the input, parts per million.
    pub fee_in_ppm: u32,
    /// The fee on what the curve gives, parts per million.
    pub fee_out_ppm: u32,
    /// Four terms of the input reserve, then four of the output reserve,
    /// each `[acct, off_lo, off_hi]` ([`JIT_TERM_BYTES`]).
    pub terms: [u8; JIT_TERMS * JIT_TERM_BYTES],
}

/// A reserve term of a `JIT` predicate: `±u64_le(account[off..off+8])`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JitTerm {
    /// Its place among the terms, 0 to 7.
    pub slot: u8,
    /// `false` for the input reserve, `true` for the output's.
    pub out_side: bool,
    pub acct_ix: u8,
    pub neg: bool,
    /// Kernel 2: the eight bytes are an `i64`.
    pub signed: bool,
    pub off: u16,
}

/// **Kernel 4's reads**, as [`JitSpec::bins`] gives them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct JitBins {
    pub active: JitTerm,
    pub fees: JitTerm,
    pub arrays: [Option<u8>; JIT_BIN_ARRAYS],
    pub swap_for_y: bool,
    pub fee_on_input: bool,
    pub orders: bool,
    pub most_bins: u8,
}

impl JitSpec {
    /// How many candidates of the group may take a share.
    pub const fn legs(&self) -> u8 {
        self.max_legs & !JIT_SPLIT_SHARES
    }

    /// Whether the instruction's last literal holds the split's shares
    /// ([`JIT_SPLIT_SHARES`]).
    pub const fn split_shares(&self) -> bool {
        self.max_legs & JIT_SPLIT_SHARES != 0
    }

    /// The present terms, input side first.
    /// Kernel 3's are its two reads, both on the input side.
    pub fn terms(&self) -> impl Iterator<Item = JitTerm> + '_ {
        let n = match self.kernel {
            JIT_KERNEL_CL => 2,
            JIT_KERNEL_BINS => 0,
            _ => JIT_TERMS,
        };
        (0..n).filter_map(move |k| {
            let b = &self.terms[k * JIT_TERM_BYTES..(k + 1) * JIT_TERM_BYTES];
            (b[0] != 0).then(|| JitTerm {
                slot: k as u8,
                out_side: k >= JIT_TERMS / 2,
                acct_ix: b[0] & META_INDEX_MASK,
                neg: b[0] & JIT_TERM_NEG != 0,
                signed: self.kernel == JIT_KERNEL_CURVE && b[0] & JIT_TERM_RESERVED != 0,
                off: u16::from_le_bytes([b[1], b[2]]),
            })
        })
    }

    /// Kernel 3's position form: the read of what the pool tracks of the
    /// output, where the group's candidate is one (Meteora DAMM v2's).
    pub fn cl_position(&self) -> Option<JitTerm> {
        if self.kernel != JIT_KERNEL_CL || self.terms[4 * JIT_TERM_BYTES + 2] != 1 {
            return None;
        }
        let k = 2 * JIT_TERM_BYTES;
        Some(JitTerm {
            slot: 2,
            out_side: false,
            acct_ix: self.terms[k] & META_INDEX_MASK,
            neg: false,
            signed: false,
            off: u16::from_le_bytes([self.terms[k + 1], self.terms[k + 2]]),
        })
    }

    /// Writes kernel 3's position form ([`JitSpec::cl_position`]) on top of
    /// [`JitSpec::set_cl`].
    pub fn set_cl_position(&mut self, tracked_out: (u8, u16)) {
        self.set_term(2, tracked_out.0, false, tracked_out.1);
        self.terms[4 * JIT_TERM_BYTES + 2] = 1;
    }

    /// **Kernel 4's reads**: the pair's active bin (its bin step the two
    /// bytes four on), its fee block (the parameters, then the variable
    /// ones, as the pair's account lays them from its eighth byte), the
    /// bin arrays (up to [`JIT_BIN_ARRAYS`]), whether it sells X for Y,
    /// whether the fee is on the input, whether its bins' orders sell, and
    /// the most bins a quote walks. `None` for another kernel.
    pub fn bins(&self) -> Option<JitBins> {
        if self.kernel != JIT_KERNEL_BINS {
            return None;
        }
        let read = |slot: usize| {
            let k = slot * JIT_TERM_BYTES;
            JitTerm {
                slot: slot as u8,
                out_side: false,
                acct_ix: self.terms[k] & META_INDEX_MASK,
                neg: false,
                signed: false,
                off: u16::from_le_bytes([self.terms[k + 1], self.terms[k + 2]]),
            }
        };
        let mut arrays = [None; JIT_BIN_ARRAYS];
        for (n, slot) in [2usize, 3, 5].into_iter().enumerate() {
            let a = self.terms[slot * JIT_TERM_BYTES];
            if a != 0 {
                arrays[n] = Some(a & META_INDEX_MASK);
            }
        }
        let f = self.terms[4 * JIT_TERM_BYTES];
        Some(JitBins {
            active: read(0),
            fees: read(1),
            arrays,
            swap_for_y: f & 1 != 0,
            fee_on_input: f & 2 != 0,
            orders: f & 4 != 0,
            most_bins: self.terms[4 * JIT_TERM_BYTES + 1],
        })
    }

    /// Writes kernel 4's reads ([`JitSpec::bins`]).
    pub fn set_bins(&mut self, b: &JitBins) {
        self.kernel = JIT_KERNEL_BINS;
        self.terms = [0; JIT_TERMS * JIT_TERM_BYTES];
        self.set_term(0, b.active.acct_ix, false, b.active.off);
        self.set_term(1, b.fees.acct_ix, false, b.fees.off);
        for (n, slot) in [2usize, 3, 5].into_iter().enumerate() {
            if let Some(a) = b.arrays[n] {
                self.set_term(slot, a, false, 0);
            }
        }
        let k = 4 * JIT_TERM_BYTES;
        self.terms[k] =
            u8::from(b.swap_for_y) | u8::from(b.fee_on_input) << 1 | u8::from(b.orders) << 2;
        self.terms[k + 1] = b.most_bins;
    }

    /// Kernel 3's walk form: the ticks it may cross, each its net
    /// liquidity's read (an `i128` at the term's offset) and the literal of
    /// the range of the turn after it; up to [`JIT_WALK_TICKS`]. Empty for
    /// another form or kernel.
    pub fn cl_walk(&self) -> impl Iterator<Item = (JitTerm, u8)> + '_ {
        let walk = self.kernel == JIT_KERNEL_CL && self.terms[4 * JIT_TERM_BYTES + 2] == 2;
        let lits = 6 * JIT_TERM_BYTES;
        [5usize, 7]
            .into_iter()
            .enumerate()
            .filter_map(move |(n, slot)| {
                let k = slot * JIT_TERM_BYTES;
                let lit = self.terms[lits + n];
                (walk && self.terms[k] != 0 && lit != JIT_NO_LIT).then(|| {
                    (
                        JitTerm {
                            slot: slot as u8,
                            out_side: false,
                            acct_ix: self.terms[k] & META_INDEX_MASK,
                            neg: false,
                            signed: true,
                            off: u16::from_le_bytes([self.terms[k + 1], self.terms[k + 2]]),
                        },
                        lit,
                    )
                })
            })
    }

    /// Writes kernel 3's walk form ([`JitSpec::cl_walk`]) on top of
    /// [`JitSpec::set_cl`]: for each tick, its net liquidity's read and
    /// the literal of the turn after it.
    pub fn set_cl_walk(&mut self, ticks: &[((u8, u16), u8)]) {
        let cl = 4 * JIT_TERM_BYTES;
        let lits = 6 * JIT_TERM_BYTES;
        self.terms[cl + 2] = 2;
        self.terms[lits] = JIT_NO_LIT;
        self.terms[lits + 1] = JIT_NO_LIT;
        for (n, &((acct, off), lit)) in ticks.iter().take(JIT_WALK_TICKS).enumerate() {
            self.set_term(if n == 0 { 5 } else { 7 }, acct, false, off);
            self.terms[lits + n] = lit;
        }
    }

    /// Kernel 3's fields: `√P`'s read, `L`'s read, the literal of the range
    /// and whether token A goes in. `None` for another kernel.
    pub fn cl(&self) -> Option<(JitTerm, JitTerm, u8, bool)> {
        if self.kernel != JIT_KERNEL_CL {
            return None;
        }
        let read = |k: usize| JitTerm {
            slot: (k / JIT_TERM_BYTES) as u8,
            out_side: false,
            acct_ix: self.terms[k] & META_INDEX_MASK,
            neg: false,
            signed: false,
            off: u16::from_le_bytes([self.terms[k + 1], self.terms[k + 2]]),
        };
        let cl = 4 * JIT_TERM_BYTES;
        Some((
            read(0),
            read(JIT_TERM_BYTES),
            self.terms[cl],
            self.terms[cl + 1] == 1,
        ))
    }

    /// Kernel 2's fee: its mode, three shares in basis points and one rate
    /// in millionths. `None` for another kernel.
    pub fn curve(&self) -> Option<(u8, [u16; 3], u32)> {
        if self.kernel != JIT_KERNEL_CURVE {
            return None;
        }
        let mode = (self.fee_out_ppm >> 16) as u8;
        let rates = [
            self.fee_in_ppm as u16,
            (self.fee_in_ppm >> 16) as u16,
            self.fee_out_ppm as u16,
        ];
        Some((mode, rates, self.fee_in_ppm))
    }

    /// Writes kernel 2's fee ([`JitSpec::curve`]).
    pub fn set_curve(&mut self, mode: u8, rates: [u16; 3], rate_ppm: u32) {
        self.kernel = JIT_KERNEL_CURVE;
        if mode >= 4 {
            self.fee_in_ppm = rate_ppm;
            self.fee_out_ppm = u32::from(mode) << 16;
        } else {
            self.fee_in_ppm = u32::from(rates[0]) | u32::from(rates[1]) << 16;
            self.fee_out_ppm = u32::from(rates[2]) | u32::from(mode) << 16;
        }
    }

    /// Writes a kernel 2 term that reads an `i64`.
    pub fn set_signed_term(&mut self, k: usize, acct_ix: u8, neg: bool, off: u16) {
        self.set_term(k, acct_ix, neg, off);
        self.terms[k * JIT_TERM_BYTES] |= JIT_TERM_RESERVED;
    }

    /// Writes kernel 3's fields ([`JitSpec::cl`]).
    pub fn set_cl(&mut self, sqrt: (u8, u16), liquidity: (u8, u16), lit: u8, a_to_b: bool) {
        self.terms = [0; JIT_TERMS * JIT_TERM_BYTES];
        self.set_term(0, sqrt.0, false, sqrt.1);
        self.set_term(1, liquidity.0, false, liquidity.1);
        let cl = 4 * JIT_TERM_BYTES;
        self.terms[cl] = lit;
        self.terms[cl + 1] = u8::from(a_to_b);
    }

    /// Writes term `k` (0..4 input side, 4..8 output side).
    pub fn set_term(&mut self, k: usize, acct_ix: u8, neg: bool, off: u16) {
        let b = &mut self.terms[k * JIT_TERM_BYTES..(k + 1) * JIT_TERM_BYTES];
        b[0] = (acct_ix & META_INDEX_MASK) | if neg { JIT_TERM_NEG } else { 0 };
        b[1..3].copy_from_slice(&off.to_le_bytes());
    }

    /// The shape rules of the body (point 1): a known kernel, `max_legs`
    /// in `1..=MAX_JIT_MEMBERS`, fees under the whole, reserved bits zero,
    /// every index in range; kernel 1 at least one term on each side,
    /// kernel 3 its two reads, its literal and its direction and nothing
    /// else.
    #[inline(never)]
    fn check(&self, ctx: &Ctx) -> Result<(), SwapError> {
        if !matches!(
            self.kernel,
            JIT_KERNEL_CP | JIT_KERNEL_CURVE | JIT_KERNEL_CL | JIT_KERNEL_BINS
        ) || self.legs() == 0
            || self.legs() as usize > MAX_JIT_MEMBERS
            || (self.split_shares() && ctx.n_lits == 0)
        {
            return Err(MalformedWire);
        }
        if self.kernel == JIT_KERNEL_BINS {
            // The pair's two reads, an array at least, the flags, nothing
            // else, and no fee word: the fees are the pair's.
            let t = &self.terms;
            let read_ok = |slot: usize| {
                let a = t[slot * JIT_TERM_BYTES];
                a != 0
                    && a & (JIT_TERM_NEG | JIT_TERM_RESERVED) == 0
                    && ctx.acct(a & META_INDEX_MASK).is_ok()
            };
            let array_ok = |slot: usize| {
                let k = slot * JIT_TERM_BYTES;
                t[k] == 0 || (read_ok(slot) && t[k + 1] == 0 && t[k + 2] == 0)
            };
            let k = 4 * JIT_TERM_BYTES;
            if self.fee_in_ppm != 0
                || self.fee_out_ppm != 0
                || !read_ok(0)
                || !read_ok(1)
                || !read_ok(2)
                || !array_ok(3)
                || !array_ok(5)
                || t[k] & !7 != 0
                || t[k + 1] == 0
                || t[k + 2] != 0
                || t[6 * JIT_TERM_BYTES..].iter().any(|&b| b != 0)
            {
                return Err(MalformedWire);
            }
            return Ok(());
        }
        let position = self.kernel == JIT_KERNEL_CL && self.terms[4 * JIT_TERM_BYTES + 2] == 1;
        let fees_ok = match self.curve() {
            // Kernel 3's position form: one numerator over 10⁹, on one side.
            None if position => {
                self.fee_in_ppm.min(self.fee_out_ppm) == 0
                    && self.fee_in_ppm.max(self.fee_out_ppm) < JIT_POSITION_FEE_DEN
            }
            None => self.fee_in_ppm < JIT_PPM && self.fee_out_ppm < JIT_PPM,
            Some((mode, rates, ppm)) => match mode {
                1..=3 => {
                    self.fee_out_ppm >> 24 == 0
                        && rates.iter().map(|&r| u32::from(r)).sum::<u32>() < 10_000
                }
                4 | 5 => ppm < JIT_PPM && self.fee_out_ppm & 0xFF00_FFFF == 0,
                _ => false,
            },
        };
        if !fees_ok {
            return Err(MalformedWire);
        }
        if self.kernel == JIT_KERNEL_CL {
            let t = &self.terms;
            for k in [0, JIT_TERM_BYTES] {
                if t[k] & JIT_TERM_RESERVED != 0 {
                    return Err(ReservedNotZero);
                }
                if t[k] == 0 || t[k] & JIT_TERM_NEG != 0 {
                    return Err(MalformedWire);
                }
                ctx.acct(t[k] & META_INDEX_MASK)?;
            }
            let cl = 4 * JIT_TERM_BYTES;
            let (slot2, rest) = (2 * JIT_TERM_BYTES, 3 * JIT_TERM_BYTES);
            // The position form reads what the pool tracks of the output
            // in its third term; the turn form has none.
            let third_ok = if position {
                let a = t[slot2];
                a != 0
                    && a & (JIT_TERM_NEG | JIT_TERM_RESERVED) == 0
                    && ctx.acct(a & META_INDEX_MASK).is_ok()
            } else {
                t[slot2..rest].iter().all(|&b| b == 0)
            };
            let walk = t[cl + 2] == 2;
            // The walk form: a tick's read in terms five and seven, the
            // literals of the turns after them in term six.
            let walk_ok = if walk {
                let lits = 6 * JIT_TERM_BYTES;
                let read_ok = |k: usize| {
                    let a = t[k * JIT_TERM_BYTES];
                    a != 0
                        && a & (JIT_TERM_NEG | JIT_TERM_RESERVED) == 0
                        && ctx.acct(a & META_INDEX_MASK).is_ok()
                };
                let first = read_ok(5) && t[lits] < ctx.n_lits;
                let second = if t[lits + 1] == JIT_NO_LIT {
                    t[7 * JIT_TERM_BYTES..].iter().all(|&b| b == 0)
                } else {
                    t[lits + 1] < ctx.n_lits && read_ok(7)
                };
                first && second && t[lits + 2] == 0
            } else {
                t[cl + JIT_TERM_BYTES..].iter().all(|&b| b == 0)
            };
            if t[cl] >= ctx.n_lits
                || t[cl + 1] > 1
                || t[cl + 2] > 2
                || !third_ok
                || t[rest..cl].iter().any(|&b| b != 0)
                || !walk_ok
            {
                return Err(MalformedWire);
            }
            return Ok(());
        }
        let (mut ins, mut outs) = (0, 0);
        for k in 0..JIT_TERMS {
            let a = self.terms[k * JIT_TERM_BYTES];
            if a & JIT_TERM_RESERVED != 0 && self.kernel != JIT_KERNEL_CURVE {
                return Err(ReservedNotZero);
            }
            if a == 0 {
                continue;
            }
            ctx.acct(a & META_INDEX_MASK)?;
            // Kernel 2's caps are not reserves.
            if self.kernel == JIT_KERNEL_CURVE && (k == 2 || k == 3 || k == 6 || k == 7) {
                continue;
            }
            if k < JIT_TERMS / 2 {
                ins += 1;
            } else {
                outs += 1;
            }
        }
        if ins == 0 || outs == 0 {
            return Err(MalformedWire);
        }
        Ok(())
    }
}

impl Pred {
    pub const fn op(&self) -> u8 {
        match self {
            Pred::PriceLimit { .. } => OP_PRICE_LIMIT,
            Pred::Impact { .. } => OP_IMPACT,
            Pred::DataChanged { .. } => OP_DATA_CHANGED,
            Pred::Jit(_) => OP_JIT,
        }
    }
    /// Opcode included: 5, 5, 6, 35.
    pub const fn byte_len(&self) -> usize {
        match crate::budget::pred_bytes(self.op()) {
            Some(n) => n,
            None => 0,
        }
    }
    pub const fn generation(&self) -> u8 {
        OP_GENERATION[self.op() as usize]
    }
}

/// The `PRICE_LIMIT` check (SPEC §4.6) on `v`, `MIN`, `MAX`:
/// `MIN + 1 < v` and `v + 1 < MAX`, in checked arithmetic (an overflow is a
/// failure). The 0 of Raydium CLMM, the `MIN`/`MAX` of Orca and the
/// `MIN+1`/`MAX−1` of Raydium all fall outside.
pub const fn price_limit_holds(v: u128, min: u128, max: u128) -> bool {
    let above = match min.checked_add(1) {
        Some(m) => m < v,
        None => false,
    };
    let below = match v.checked_add(1) {
        Some(w) => w < max,
        None => false,
    };
    above && below
}

/// The coverage bits that claims can give (SPEC §7 point 5) if every
/// gate passes: `DEADLINE` always (point 4); for every `BOUNDARY` claim,
/// `lo > 0` **on the destination of the route** ⇒ `DST_FLOOR`,
/// `i64::MIN < lo < 0` **on the source of the route** ⇒ `SRC_CAP`, and the
/// `*_ATA` next to it if the claim has `ATA_GATE` or sits on the payer; `PAYER_LAM`
/// if the payer's box has `lo > i64::MIN` (the default `[0, 0]` gives it). A
/// bit missing here is missing for the program too, whatever accounts arrive.
///
/// The two ends are `first_src_ix` (the `src_ix` of step 0) and
/// `last_dst_ix` (the `dst_ix` of the last one): the bits are bound to them.
/// Otherwise a floor on an INTERMEDIATE account would set `DST_FLOOR` while the
/// real destination — an account outside U, which no claim has to
/// declare — would be left with nothing defending it.
///
/// **The cycle** (SPEC §7 point 5): when the two ends are the
/// SAME account there is a single box, and it states the net — "at the end I
/// have at least `lo` more", with `lo` negative when the cycle costs. That claim
/// gives the two bits together if the cycle returns at least one atom of the seed
/// ([`cycle_returns`]): it is the `DST_FLOOR` (the minimum on the output, `lo +
/// amount_in ≥ 1`) and the `SRC_CAP` (the cap on the spend, `lo > i64::MIN`)
/// of the same box.
pub fn claims_coverage<I: IntoIterator<Item = Claim>>(
    claims: I,
    first_src_ix: u8,
    last_dst_ix: u8,
    amount_in: u64,
) -> u16 {
    let cycle = first_src_ix == last_dst_ix;
    let mut cov = COV_DEADLINE;
    let mut payer_lo = 0i64;
    for c in claims {
        if c.acct_ix == 0 {
            payer_lo = c.lo;
        }
        if !c.is_boundary() {
            continue;
        }
        let ata = c.has_ata_gate() || c.acct_ix == 0;
        if cycle {
            if c.acct_ix == last_dst_ix && cycle_returns(c.lo, amount_in) {
                cov |= COV_DST_FLOOR | COV_SRC_CAP;
                if ata {
                    cov |= COV_DST_ATA | COV_SRC_ATA;
                }
            }
        } else if c.lo > 0 && c.acct_ix == last_dst_ix {
            cov |= COV_DST_FLOOR;
            if ata {
                cov |= COV_DST_ATA;
            }
        } else if c.lo < 0 && c.lo > i64::MIN && c.acct_ix == first_src_ix {
            cov |= COV_SRC_CAP;
            if ata {
                cov |= COV_SRC_ATA;
            }
        }
    }
    if payer_lo > i64::MIN {
        cov |= COV_PAYER_LAM;
    }
    cov
}

/// **A cycle that returns at least one atom** (SPEC §7 point 5): the box of the
/// account that is both source and destination, `[lo, hi]`, with the seed
/// `amount_in` of the header. `lo + amount_in ≥ 1` is the minimum on the output —
/// the same `lo > 0` of a destination, written on the net — and
/// `lo > i64::MIN` is the cap on the spend of a source.
///
/// Without `i128`, which is emulated on SBF: with `amount_in ≤ i64::MAX` the
/// positive sum is `lo > −amount_in`, and a seed above `i64::MAX` makes it positive
/// for every `lo > i64::MIN`.
pub fn cycle_returns(lo: i64, amount_in: u64) -> bool {
    if lo == i64::MIN {
        return false;
    }
    match i64::try_from(amount_in) {
        Ok(a) => lo > -a,
        Err(_) => true,
    }
}

/// What a step hands the next one for [`Step::check_link`]: its two legs,
/// whether it is a `JIT` candidate, how many candidates its group has so
/// far, and its rate words.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Link {
    pub src: u8,
    pub dst: u8,
    pub jit: bool,
    pub members: u8,
    pub rate: (u32, u32),
}

/// A parsed step (SPEC §4.4): all the slices point INTO the instruction
/// data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Step<'a> {
    /// The position in the route: the `i` of the error families.
    pub index: u8,
    pub kind: StepKind,
    pub src_ix: u8,
    pub dst_ix: u8,
    /// `A` bytes: meta 0 is the venue program, `1..A` the accounts of the CPI.
    pub metas: &'a [u8],
    pub n_patches: u8,
    pub n_preds: u8,
    pub rate_num_raw: u32,
    pub rate_den_raw: u32,
    /// `rate_num_raw` decoded (Amt32).
    pub rate_num: u64,
    /// `rate_den_raw` decoded (Amt32).
    pub rate_den: u64,
    /// The bytes of the patches, back to back.
    pub patches_raw: &'a [u8],
    /// The bytes of the predicates, back to back.
    pub preds_raw: &'a [u8],
    /// The `D` bytes of the venue, verbatim.
    pub data: &'a [u8],
    /// Where the step starts in the instruction data.
    pub offset: usize,
    /// Where the `D` bytes of the venue start in the instruction data.
    pub data_offset: usize,
}

impl<'a> Step<'a> {
    pub fn patches(&self) -> PatchIter<'a> {
        PatchIter {
            bytes: self.patches_raw,
            pos: 0,
            left: self.n_patches,
        }
    }
    pub fn preds(&self) -> PredIter<'a> {
        PredIter {
            bytes: self.preds_raw,
            pos: 0,
            left: self.n_preds,
        }
    }
    pub fn meta(&self, j: usize) -> Option<AcctMeta> {
        self.metas.get(j).map(|&b| AcctMeta::from_byte(b))
    }
    /// The metas that are accounts of the venue CPI, in order: `1..A`. A
    /// builtin step has none: its metas are the programs of the table of
    /// §4.8, and the accounts of its CPIs are `src`, `dst` and the payer, which
    /// are not in the metas.
    pub fn cpi_metas(&self) -> &'a [u8] {
        match self.kind {
            StepKind::Venue { .. } => self.metas.get(1..).unwrap_or(&[]),
            StepKind::Builtin(_) => &[],
        }
    }
    /// The metas that name a program: meta 0 of a venue, all those
    /// of a builtin (the keys of [`BuiltinKind::meta_keys`], in order).
    pub fn program_metas(&self) -> &'a [u8] {
        match self.kind {
            StepKind::Venue { .. } => self.metas.get(..1).unwrap_or(&[]),
            StepKind::Builtin(_) => self.metas,
        }
    }
    /// Meta 0 of a venue step: the program account.
    pub fn program_meta(&self) -> Option<AcctMeta> {
        match self.kind {
            StepKind::Venue { .. } => self.meta(0),
            StepKind::Builtin(_) => None,
        }
    }
    /// `16 + A + Σpatch + Σpred + D`.
    pub fn byte_len(&self) -> usize {
        crate::budget::step_bytes(
            self.metas.len(),
            self.patches_raw.len(),
            self.preds_raw.len(),
            self.data.len(),
        )
    }
    /// The offsets of the patches, in order: each one writes `[off, off+8)`.
    pub fn patch_offsets(&self) -> impl Iterator<Item = u16> + Clone + 'a {
        PatchOffsets {
            bytes: self.patches_raw,
            pos: 0,
            left: self.n_patches,
        }
    }
    /// True if a patch of the step touches `[start, start+len)`.
    pub fn patched(&self, start: usize, len: usize) -> bool {
        self.patch_offsets()
            .any(|o| spans_overlap(o as usize, PATCH_SPAN, start, len))
    }

    /// SPEC §5 point 7, chaining: step `i > 0` starts from the `dst_ix`
    /// of the previous one, by INDEX. `prev_dst` is `None` at step 0.
    pub const fn check_chain(&self, prev_dst: Option<u8>) -> Result<(), SwapError> {
        match prev_dst {
            Some(p) if p != self.src_ix => Err(HopChainBroken),
            _ => Ok(()),
        }
    }

    /// The `JIT` predicate of the step, if it is a candidate.
    #[inline(never)]
    pub fn jit(&self) -> Option<JitSpec> {
        self.preds().find_map(|p| match p {
            Pred::Jit(j) => Some(j),
            _ => None,
        })
    }

    /// SPEC §4.6.1: the link of this step to the one before it. A
    /// candidate that follows a candidate on the same two legs is another
    /// candidate of its group, with the group's rate: it takes from the
    /// group's source, not from the previous step's destination. A group
    /// holds at most [`MAX_JIT_MEMBERS`]. Any other step chains
    /// ([`Step::check_chain`]). Returns the link to hand the next step.
    #[inline(never)]
    pub fn check_link(&self, prev: Option<Link>) -> Result<Link, SwapError> {
        let jit = self.n_preds > 0 && self.jit().is_some();
        if let Some(p) = prev {
            if jit && p.jit && p.src == self.src_ix && p.dst == self.dst_ix {
                if p.members as usize >= MAX_JIT_MEMBERS
                    || p.rate != (self.rate_num_raw, self.rate_den_raw)
                {
                    return Err(MalformedWire);
                }
                return Ok(Link {
                    members: p.members + 1,
                    ..p
                });
            }
        }
        self.check_chain(prev.map(|p| p.dst))?;
        Ok(Link {
            src: self.src_ix,
            dst: self.dst_ix,
            jit,
            members: 1,
            rate: (self.rate_num_raw, self.rate_den_raw),
        })
    }

    /// The `JIT` terms name accounts the candidate's venue is given (its
    /// metas `1..A`): `LegNotInStep` otherwise.
    #[inline(never)]
    pub fn check_jit_accounts(&self) -> Result<(), SwapError> {
        if let Some(j) = self.jit() {
            for t in j.terms() {
                if !self
                    .cpi_metas()
                    .iter()
                    .any(|m| m & META_INDEX_MASK == t.acct_ix)
                {
                    return Err(LegNotInStep);
                }
            }
        }
        Ok(())
    }

    /// SPEC §5 point 7, metas `1..A` of a venue: bit6 (signer) only on the
    /// payer (`IllegalSignerMeta`). Bit7 against the writability in the
    /// instruction depends on the accounts and belongs to the program; the error
    /// is the same, so the order between the two is not visible. The metas of a
    /// builtin have no privileges: the parse already says so.
    pub fn check_signer_metas(&self) -> Result<(), SwapError> {
        for &b in self.cpi_metas() {
            if b & META_SIGNER != 0 && b & META_INDEX_MASK != 0 {
                return Err(IllegalSignerMeta);
            }
        }
        Ok(())
    }

    /// SPEC §5 point 7, patches: every `expect` on the wire data; the first that
    /// does not match ⇒ `LegPatch(i)`. The patches do not overlap (parse),
    /// so the wire data is what every patch finds.
    pub fn check_patch_expects(&self) -> Result<(), SwapError> {
        for p in self.patches() {
            if !p.expect_holds(self.data) {
                return Err(LegPatch(self.index));
            }
        }
        Ok(())
    }
}

/// The offsets of the patches, without decoding them.
#[derive(Debug, Clone)]
struct PatchOffsets<'a> {
    bytes: &'a [u8],
    pos: usize,
    left: u8,
}

impl Iterator for PatchOffsets<'_> {
    type Item = u16;
    fn next(&mut self) -> Option<u16> {
        if self.left == 0 {
            return None;
        }
        let enc = u8_at(self.bytes, self.pos)?;
        let off: [u8; 2] = array_at(self.bytes, self.pos + 1)?;
        self.pos += crate::budget::patch_bytes(enc);
        self.left -= 1;
        Some(u16::from_le_bytes(off))
    }
}

/// The patches of a step. After a successful parse it does not stop before `P`.
#[derive(Debug, Clone)]
pub struct PatchIter<'a> {
    bytes: &'a [u8],
    pos: usize,
    left: u8,
}

impl Iterator for PatchIter<'_> {
    type Item = Patch;
    fn next(&mut self) -> Option<Patch> {
        if self.left == 0 {
            return None;
        }
        let (p, len) = decode_patch(self.bytes, self.pos).ok()?;
        self.pos += len;
        self.left -= 1;
        Some(p)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.left as usize))
    }
}

/// The predicates of a step.
#[derive(Debug, Clone)]
pub struct PredIter<'a> {
    bytes: &'a [u8],
    pos: usize,
    left: u8,
}

impl Iterator for PredIter<'_> {
    type Item = Pred;
    fn next(&mut self) -> Option<Pred> {
        if self.left == 0 {
            return None;
        }
        let (p, len) = decode_pred(self.bytes, self.pos).ok()?;
        self.pos += len;
        self.left -= 1;
        Some(p)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.left as usize))
    }
}

/// A patch at `at`, with the shape checks only: bytes present, source,
/// reserved bits. Returns the patch and its length.
fn decode_patch(d: &[u8], at: usize) -> Result<(Patch, usize), SwapError> {
    let fixed: &[u8; PATCH_BASE_LEN] = ref_at(d, at).ok_or(MalformedWire)?;
    let enc = fixed[0];
    let source = PatchSource::from_u8(enc & PS_SOURCE_MASK).ok_or(UnknownOpcode)?;
    if enc & PS_RESERVED != 0 {
        return Err(ReservedNotZero);
    }
    let off = u16::from_le_bytes([fixed[1], fixed[2]]);
    let expect = u64::from_le_bytes([
        fixed[3], fixed[4], fixed[5], fixed[6], fixed[7], fixed[8], fixed[9], fixed[10],
    ]);
    let mut pos = at + PATCH_BASE_LEN;
    let xor_mask = if enc & PS_XOR != 0 {
        let m = u64_at(d, pos).ok_or(MalformedWire)?;
        pos += 8;
        Some(m)
    } else {
        None
    };
    let value = if source == PatchSource::Const {
        let v = u64_at(d, pos).ok_or(MalformedWire)?;
        pos += 8;
        Some(v)
    } else {
        None
    };
    let div = if enc & PS_DIV != 0 {
        let v = u64_at(d, pos).ok_or(MalformedWire)?;
        pos += 8;
        Some(v)
    } else {
        None
    };
    let patch = Patch {
        source,
        xor_mask,
        off,
        expect,
        value,
        div,
    };
    Ok((patch, pos - at))
}

/// The shape of a patch at `at`, without building it (the parse does not use
/// its values): the 11 fixed bytes, the source, the reserved bits, mask and
/// value present; in the order of [`decode_patch`]. Returns `(off, len)`.
#[inline(always)]
fn check_patch(d: &[u8], at: usize) -> Result<(usize, usize), SwapError> {
    let fixed: &[u8; PATCH_BASE_LEN] = ref_at(d, at).ok_or(MalformedWire)?;
    let enc = fixed[0];
    if PatchSource::from_u8(enc & PS_SOURCE_MASK).is_none() {
        return Err(UnknownOpcode);
    }
    if enc & PS_RESERVED != 0 {
        return Err(ReservedNotZero);
    }
    let len = crate::budget::patch_bytes(enc);
    if d.len() - at < len {
        return Err(MalformedWire);
    }
    // A divisor: on a running amount or a floor, never zero.
    if enc & PS_DIV != 0 {
        let divisor = u64_at(d, at + len - 8).ok_or(MalformedWire)?;
        if enc & PS_SOURCE_MASK == PS_CONST || divisor == 0 {
            return Err(MalformedWire);
        }
    }
    Ok((u16::from_le_bytes([fixed[1], fixed[2]]) as usize, len))
}

/// A predicate at `at`: opcode present and known, body present. The
/// generation is checked by the parse, which knows `ops_ver`.
fn decode_pred(d: &[u8], at: usize) -> Result<(Pred, usize), SwapError> {
    let op = u8_at(d, at).ok_or(MalformedWire)?;
    let len = crate::budget::pred_bytes(op).ok_or(UnknownOpcode)?;
    let body = at + 1;
    let pred = match op {
        OP_PRICE_LIMIT => {
            let b: [u8; 4] = array_at(d, body).ok_or(MalformedWire)?;
            Pred::PriceLimit {
                off: u16::from_le_bytes([b[0], b[1]]),
                lo_lit: b[2],
                hi_lit: b[3],
            }
        }
        OP_IMPACT => {
            let b: [u8; 4] = array_at(d, body).ok_or(MalformedWire)?;
            Pred::Impact {
                in_ix: b[0],
                out_ix: b[1],
                cap_bps: u16::from_le_bytes([b[2], b[3]]),
            }
        }
        OP_DATA_CHANGED => {
            let b: [u8; 5] = array_at(d, body).ok_or(MalformedWire)?;
            Pred::DataChanged {
                acct_ix: b[0],
                off: u16::from_le_bytes([b[1], b[2]]),
                len: u16::from_le_bytes([b[3], b[4]]),
            }
        }
        _ => {
            let b: [u8; JIT_BODY_LEN] = array_at(d, body).ok_or(MalformedWire)?;
            let mut terms = [0u8; JIT_TERMS * JIT_TERM_BYTES];
            terms.copy_from_slice(&b[10..]);
            Pred::Jit(JitSpec {
                kernel: b[0],
                max_legs: b[1],
                fee_in_ppm: u32::from_le_bytes([b[2], b[3], b[4], b[5]]),
                fee_out_ppm: u32::from_le_bytes([b[6], b[7], b[8], b[9]]),
                terms,
            })
        }
    };
    Ok((pred, len))
}

/// A claim at `at`, without checks (validation belongs to the parse).
fn read_claim(d: &[u8], at: usize) -> Option<(Claim, usize)> {
    let fixed: &[u8; CLAIM_BASE_LEN] = ref_at(d, at)?;
    let cflags = fixed[1];
    let lo = i64_at(fixed, 2)?;
    let mut pos = at + CLAIM_BASE_LEN;
    let hi = match hi_implicit(cflags, lo) {
        Some(h) => h,
        None => {
            let h = i64_at(d, pos)?;
            pos += CLAIM_HI_LEN;
            h
        }
    };
    let ata = if cflags & CF_ATA_GATE != 0 {
        let b: [u8; 2] = array_at(d, pos)?;
        pos += 2;
        Some((b[0], b[1]))
    } else {
        None
    };
    let owner_lit_ix = if cflags & CF_RECIPIENT != 0 {
        let b = u8_at(d, pos)?;
        pos += 1;
        Some(b)
    } else {
        None
    };
    let c = Claim {
        acct_ix: fixed[0],
        // The form of `hi` is already inside `hi`: it does not go back into the
        // declared flags, or the builder read back would not be the starting one.
        cflags: cflags & !CF_HI_MASK,
        lo,
        hi,
        ata,
        owner_lit_ix,
    };
    Some((c, pos - at))
}

/// Where the parts of a step at `at` (header `h`) end: metas, patches,
/// predicates, data. The lengths of patches and predicates are read from their
/// bytes; no check beyond the shape (validation belongs to the parse).
#[inline(always)]
fn step_parts(d: &[u8], at: usize, h: &[u8; STEP_BASE_LEN]) -> Option<[usize; 4]> {
    let patches_at = at + STEP_BASE_LEN + h[3] as usize;
    let mut pos = patches_at;
    for _ in 0..h[4] {
        pos += crate::budget::patch_bytes(*d.get(pos)?);
    }
    let preds_at = pos;
    for _ in 0..h[5] {
        pos += crate::budget::pred_bytes(*d.get(pos)?)?;
    }
    let end = pos + u16::from_le_bytes([h[6], h[7]]) as usize;
    if end > d.len() {
        return None;
    }
    Some([patches_at, preds_at, pos, end])
}

/// The end of the step at `at`, to skip it without building it.
fn step_end(d: &[u8], at: usize) -> Option<usize> {
    let h: &[u8; STEP_BASE_LEN] = ref_at(d, at)?;
    step_parts(d, at, h).map(|p| p[3])
}

/// A step at `at`, without checks beyond the shape (validation belongs to the
/// parse).
fn read_step(d: &[u8], at: usize, index: u8) -> Option<(Step<'_>, usize)> {
    let h: &[u8; STEP_BASE_LEN] = ref_at(d, at)?;
    let kind = StepKind::from_byte(h[0]).ok()?;
    let [patches_at, preds_at, data_at, end] = step_parts(d, at, h)?;
    let rate_num_raw = u32::from_le_bytes([h[8], h[9], h[10], h[11]]);
    let rate_den_raw = u32::from_le_bytes([h[12], h[13], h[14], h[15]]);
    // `end ≤ d.len()` and the parts are in order: the slices do not fail.
    let step = Step {
        index,
        kind,
        src_ix: h[1],
        dst_ix: h[2],
        metas: d.get(at + STEP_BASE_LEN..patches_at)?,
        n_patches: h[4],
        n_preds: h[5],
        rate_num_raw,
        rate_den_raw,
        rate_num: amt32::decode(rate_num_raw).unwrap_or_default(),
        rate_den: amt32::decode(rate_den_raw).unwrap_or_default(),
        patches_raw: d.get(patches_at..preds_at)?,
        preds_raw: d.get(preds_at..data_at)?,
        data: d.get(data_at..end)?,
        offset: at,
        data_offset: data_at,
    };
    Some((step, end - at))
}

// ---------------------------------------------------------------------------
// The view
// ---------------------------------------------------------------------------

/// The data of a `SWAP` instruction validated at point 1. It is built only
/// with [`SwapView::parse`], so every view in existence is well formed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SwapView<'a> {
    data: &'a [u8],
    /// `HEADER_LEN`, plus the fee tail if present.
    claims_at: usize,
    lits_at: usize,
    steps_at: usize,
    ops_ver: u8,
    n_claims: u8,
    n_steps: u8,
    n_lits: u8,
    flags: u8,
    fee_bps: u16,
    fee_acct_ix: u8,
    slack_budget_bps: u16,
    deadline_unix: u32,
    amount_in: u64,
    first_src_ix: u8,
    last_dst_ix: u8,
}

/// What the parse knows while it walks: the limits of an index.
struct Ctx {
    limit: usize,
    n_lits: u8,
    ops_ver: u8,
}

impl Ctx {
    #[inline(always)]
    fn acct(&self, ix: u8) -> Result<(), SwapError> {
        if (ix as usize) < self.limit {
            Ok(())
        } else {
            Err(AccountIndexOutOfRange)
        }
    }
}

/// The bytes of a step's data that its patches write: one bit per byte,
/// `D ≤ 4096`. It makes the two overlap checks linear (patch
/// against patch, `PRICE_LIMIT` against patch); done pairwise they are quadratic
/// in `P`: 255 patches would cost more than the 200k CU of an instruction.
struct Covered {
    w: [u64; MAX_STEP_DATA / 64],
}

impl Covered {
    /// Zeroes the words that a step of `dlen` bytes can touch.
    #[inline(always)]
    fn clear(&mut self, dlen: usize) {
        for x in self.w.iter_mut().take(dlen.div_ceil(64)) {
            *x = 0;
        }
    }
    /// `[off, off+len)`, `len ≤ 16`, as two masks over two words.
    #[inline(always)]
    fn span(off: usize, len: usize) -> (usize, u64, u64) {
        let (w, b) = (off / 64, off % 64);
        let m = (1u64 << len) - 1;
        let hi = if b + len > 64 { m >> (64 - b) } else { 0 };
        (w, m << b, hi)
    }
    #[inline(always)]
    fn hits(&self, off: usize, len: usize) -> bool {
        let (w, lo, hi) = Self::span(off, len);
        let a = self.w.get(w).copied().unwrap_or(0);
        let b = self.w.get(w + 1).copied().unwrap_or(0);
        a & lo != 0 || b & hi != 0
    }
    #[inline(always)]
    fn mark(&mut self, off: usize, len: usize) {
        let (w, lo, hi) = Self::span(off, len);
        if let Some(x) = self.w.get_mut(w) {
            *x |= lo;
        }
        if let Some(x) = self.w.get_mut(w + 1) {
            *x |= hi;
        }
    }
}

impl<'a> SwapView<'a> {
    /// Point 1 of the prelude: validates `data` (the instruction data, tag
    /// included) against `n_accounts` accounts. The order of the checks is that
    /// of the module doc.
    pub fn parse(data: &'a [u8], n_accounts: usize) -> Result<Self, SwapError> {
        // --- header -----------------------------------------------------
        if data.first() != Some(&TAG_SWAP) {
            return Err(BadTag);
        }
        let ops_ver = u8_at(data, 1).ok_or(MalformedWire)?;
        if ops_ver == 0 {
            return Err(MalformedWire);
        }
        if ops_ver > OPS_VER_MAX {
            return Err(OpsVersionTooNew);
        }
        let h: &[u8; HEADER_LEN] = ref_at(data, 0).ok_or(MalformedWire)?;
        let flags = h[5];
        if flags & F_RESERVED != 0 {
            return Err(ReservedNotZero);
        }
        let (n_claims, n_steps, n_lits) = (h[2], h[3], h[4]);
        if n_claims as usize > MAX_CLAIMS {
            return Err(MalformedWire);
        }
        if n_steps == 0 || n_steps as usize > MAX_STEPS {
            return Err(MalformedWire);
        }
        if n_lits as usize > MAX_LITS {
            return Err(MalformedWire);
        }
        let ctx = Ctx {
            limit: n_accounts.min(MAX_ACCOUNTS),
            n_lits,
            ops_ver,
        };
        // The fee tail is there only with its flag: without it, its four
        // bytes do not exist and `F_FEE_ON_INPUT` has nothing to qualify.
        let (fee_bps, fee_acct_ix) = if flags & F_FEE_PRESENT != 0 {
            let f: [u8; HEADER_FEE_LEN] = array_at(data, HEADER_LEN).ok_or(MalformedWire)?;
            if f[3] != 0 {
                return Err(ReservedNotZero);
            }
            let bps = u16::from_le_bytes([f[0], f[1]]);
            if bps == 0 {
                return Err(MalformedWire);
            }
            ctx.acct(f[2])?;
            (bps, f[2])
        } else {
            if flags & F_FEE_ON_INPUT != 0 {
                return Err(MalformedWire);
            }
            (0, 0)
        };
        let slack_budget_bps = u16::from_le_bytes([h[6], h[7]]);
        let deadline_unix = u32::from_le_bytes([h[8], h[9], h[10], h[11]]);
        if deadline_unix == 0 {
            return Err(MissingDeadline);
        }
        let amount_in =
            u64::from_le_bytes([h[12], h[13], h[14], h[15], h[16], h[17], h[18], h[19]]);
        if amount_in == 0 {
            return Err(ZeroAmount);
        }

        // --- claim ------------------------------------------------------
        let claims_at = HEADER_LEN
            + if flags & F_FEE_PRESENT != 0 {
                HEADER_FEE_LEN
            } else {
                0
            };
        let mut pos = claims_at;
        let mut seen: u64 = 0;
        for _ in 0..n_claims {
            pos += check_claim(data, pos, &ctx, &mut seen)?;
        }

        // --- literal ----------------------------------------------------
        let lits_at = pos;
        let lits_len = n_lits as usize * LIT_LEN;
        if data.len() - pos < lits_len {
            return Err(MalformedWire);
        }
        pos += lits_len;

        // --- step -------------------------------------------------------
        let steps_at = pos;
        let mut covered = Covered {
            w: [0; MAX_STEP_DATA / 64],
        };
        let mut first_src_ix = 0;
        let mut last_dst_ix = 0;
        for i in 0..n_steps {
            let (src, dst, len) = check_step(data, pos, &ctx, &mut covered)?;
            if i == 0 {
                first_src_ix = src;
            }
            last_dst_ix = dst;
            pos += len;
        }
        if pos != data.len() {
            return Err(MalformedWire);
        }
        Ok(SwapView {
            data,
            claims_at,
            lits_at,
            steps_at,
            ops_ver,
            n_claims,
            n_steps,
            n_lits,
            flags,
            fee_bps,
            fee_acct_ix,
            slack_budget_bps,
            deadline_unix,
            amount_in,
            first_src_ix,
            last_dst_ix,
        })
    }

    /// The instruction data, whole.
    pub fn bytes(&self) -> &'a [u8] {
        self.data
    }
    pub fn ops_ver(&self) -> u8 {
        self.ops_ver
    }
    pub fn n_claims(&self) -> u8 {
        self.n_claims
    }
    pub fn n_steps(&self) -> u8 {
        self.n_steps
    }
    pub fn n_lits(&self) -> u8 {
        self.n_lits
    }
    pub fn flags(&self) -> u8 {
        self.flags
    }
    pub fn fee_present(&self) -> bool {
        self.flags & F_FEE_PRESENT != 0
    }
    pub fn fee_on_input(&self) -> bool {
        self.flags & F_FEE_ON_INPUT != 0
    }
    pub fn ix_guard(&self) -> bool {
        self.flags & F_IX_GUARD != 0
    }
    pub fn emit_cu(&self) -> bool {
        self.flags & F_EMIT_CU != 0
    }
    pub fn fee_bps(&self) -> u16 {
        self.fee_bps
    }
    pub fn fee_acct_ix(&self) -> u8 {
        self.fee_acct_ix
    }
    pub fn slack_budget_bps(&self) -> u16 {
        self.slack_budget_bps
    }
    pub fn deadline_unix(&self) -> u32 {
        self.deadline_unix
    }
    pub fn amount_in(&self) -> u64 {
        self.amount_in
    }
    /// `src_ix` of step 0: the account debited by a fee on the input.
    pub fn first_src_ix(&self) -> u8 {
        self.first_src_ix
    }
    /// `dst_ix` of the last step: the account debited by a fee on the output.
    pub fn last_dst_ix(&self) -> u8 {
        self.last_dst_ix
    }
    /// The account debited for the fee (SPEC §8), if there is a fee.
    pub fn fee_charged_ix(&self) -> Option<u8> {
        if !self.fee_present() {
            None
        } else if self.fee_on_input() {
            Some(self.first_src_ix)
        } else {
            Some(self.last_dst_ix)
        }
    }
    /// The fee on an amount, as the program computes it (SPEC §8):
    /// `⌊base · fee_bps / 10⁴⌋` in u128. With `fee_bps ≤ 10⁴` it fits in a u64.
    pub fn fee_of(&self, base: u64) -> u64 {
        let f = base as u128 * self.fee_bps as u128 / BPS_DENOM as u128;
        f.min(u64::MAX as u128) as u64
    }

    pub fn claims(&self) -> ClaimIter<'a> {
        ClaimIter {
            data: self.data,
            pos: self.claims_at,
            left: self.n_claims,
        }
    }

    /// Literal `i`; `None` beyond `n_lits`.
    pub fn lit(&self, i: u8) -> Option<&'a [u8; 32]> {
        if i >= self.n_lits {
            return None;
        }
        ref_at(self.data, self.lits_at + i as usize * LIT_LEN)
    }

    pub fn lits(&self) -> impl Iterator<Item = &'a [u8; 32]> + 'a {
        let data = self.data;
        let at = self.lits_at;
        (0..self.n_lits as usize).filter_map(move |i| ref_at(data, at + i * LIT_LEN))
    }

    /// The LE `u128` of the first 16 bytes of literal `i` (the bounds of `PRICE_LIMIT`).
    pub fn lit_u128(&self, i: u8) -> Option<u128> {
        let l = self.lit(i)?;
        u128_at(l, 0)
    }

    pub fn steps(&self) -> StepIter<'a> {
        StepIter {
            data: self.data,
            pos: self.steps_at,
            index: 0,
            left: self.n_steps,
        }
    }

    /// Step `i`. It skips the previous ones without building them (O(i) header
    /// reads); the program walks the steps in order with [`steps`](Self::steps).
    pub fn step(&self, i: u8) -> Option<Step<'a>> {
        self.steps().nth(i as usize)
    }

    /// Where the claims, the literals and the steps start in the data.
    pub fn claims_offset(&self) -> usize {
        self.claims_at
    }
    pub fn lits_offset(&self) -> usize {
        self.lits_at
    }
    pub fn steps_offset(&self) -> usize {
        self.steps_at
    }

    /// SPEC §4.6, §5 point 7: the `PRICE_LIMIT` at `off` of step `s`, with the
    /// bounds in the literals `lo_lit` and `hi_lit`. False also if an index is
    /// out of range (the parse would have rejected it).
    pub fn price_limit_ok(&self, s: &Step<'_>, off: u16, lo_lit: u8, hi_lit: u8) -> bool {
        match (
            u128_at(s.data, off as usize),
            self.lit_u128(lo_lit),
            self.lit_u128(hi_lit),
        ) {
            (Some(v), Some(min), Some(max)) => price_limit_holds(v, min, max),
            _ => false,
        }
    }

    /// SPEC §5 point 7, static predicates: every `PRICE_LIMIT` of step
    /// `s`, in order; the first degenerate one ⇒ `LegPriceLimit(i)`.
    pub fn check_price_limits(&self, s: &Step<'_>) -> Result<(), SwapError> {
        for p in s.preds() {
            if let Pred::PriceLimit {
                off,
                lo_lit,
                hi_lit,
            } = p
            {
                if !self.price_limit_ok(s, off, lo_lit, hi_lit) {
                    return Err(LegPriceLimit(s.index));
                }
            }
        }
        Ok(())
    }

    /// The coverage bits the claims can give: [`claims_coverage`], with the
    /// two ends of the route.
    pub fn static_coverage(&self) -> u16 {
        claims_coverage(
            self.claims(),
            self.first_src_ix,
            self.last_dst_ix,
            self.amount_in,
        )
    }

    /// All the checks of the prelude after point 1 that depend only on the
    /// bytes, in the order of the SPEC (see the module doc): the first
    /// error the program would give if every check on the accounts and on the
    /// config passed. Of the config, the caps that every config respects apply
    /// (`max_fee_bps ≤ 1000`, `max_slack_bps ≤ 10000`, `cap_bps < 10⁴`): beyond
    /// those the wire passes under no config. It is for callers with no accounts
    /// (`SwapBuilder::try_build`, `describe`); the program calls the parts
    /// in their place, and redoes the `IMPACT` part itself (`prelude.rs`).
    pub fn check_static(&self) -> Result<(), SwapError> {
        // Point 3.
        if self.fee_bps > MAX_FEE_BPS_CAP {
            return Err(FeeTooHigh);
        }
        if self.slack_budget_bps > MAX_SLACK_BPS_CAP {
            return Err(SlackTooHigh);
        }
        // Point 6.
        for c in self.claims() {
            c.check_recipient()?;
        }
        // Point 7.
        let mut prev = None;
        for s in self.steps() {
            prev = Some(s.check_link(prev)?);
            s.check_signer_metas()?;
            s.check_patch_expects()?;
            self.check_price_limits(&s)?;
            s.check_impacts()?;
            s.check_jit_accounts()?;
        }
        // Point 8.
        if self.fee_charged_ix() == Some(self.fee_acct_ix) {
            return Err(FeeAccountInvalid);
        }
        // Point 10.
        check_coverage(COV_ALWAYS, self.static_coverage())
    }
}

/// The checks of a claim, in the order of the doc; returns the length.
fn check_claim(d: &[u8], at: usize, ctx: &Ctx, seen: &mut u64) -> Result<usize, SwapError> {
    let fixed: &[u8; CLAIM_BASE_LEN] = ref_at(d, at).ok_or(MalformedWire)?;
    let acct_ix = fixed[0];
    ctx.acct(acct_ix)?;
    let cflags = fixed[1];
    if cflags & CF_RESERVED != 0 {
        return Err(ReservedNotZero);
    }
    let lo = i64::from_le_bytes([
        fixed[2], fixed[3], fixed[4], fixed[5], fixed[6], fixed[7], fixed[8], fixed[9],
    ]);
    let mut pos = at + CLAIM_BASE_LEN;
    let hi = match hi_implicit(cflags, lo) {
        Some(h) => h,
        None => {
            let h: [u8; 8] = array_at(d, pos).ok_or(MalformedWire)?;
            pos += CLAIM_HI_LEN;
            i64::from_le_bytes(h)
        }
    };
    // The form must be THE canonical one: a `hi` written out in full that
    // an implicit form would state, or an `EQ_LO` on a `lo` that is 0 or
    // `i64::MAX`, are two ways of writing the same claim, and the wire
    // admits only one.
    if cflags & CF_HI_MASK != hi_form(lo, hi) {
        return Err(MalformedWire);
    }
    if lo > hi {
        return Err(MalformedWire);
    }
    if cflags & CF_ATA_GATE != 0 {
        let b: [u8; 2] = array_at(d, pos).ok_or(MalformedWire)?;
        ctx.acct(b[0])?;
        pos += 2;
    }
    if cflags & CF_RECIPIENT != 0 {
        let owner = u8_at(d, pos).ok_or(MalformedWire)?;
        if owner >= ctx.n_lits {
            return Err(MalformedWire);
        }
        pos += 1;
    }
    // acct_ix < 64 (ctx.acct): the mask has one bit per account.
    let bit = 1u64 << (acct_ix & 63);
    if *seen & bit != 0 {
        return Err(DuplicateClaim);
    }
    *seen |= bit;
    Ok(pos - at)
}

/// The checks of a step, in the order of the doc; returns
/// `(src_ix, dst_ix, length)`.
fn check_step(
    d: &[u8],
    at: usize,
    ctx: &Ctx,
    covered: &mut Covered,
) -> Result<(u8, u8, usize), SwapError> {
    let h: &[u8; STEP_BASE_LEN] = ref_at(d, at).ok_or(MalformedWire)?;
    let kind = StepKind::from_byte(h[0])?;
    let (src, dst) = (h[1], h[2]);
    ctx.acct(src)?;
    ctx.acct(dst)?;
    if src == dst {
        return Err(HopChainBroken);
    }
    let a = h[3] as usize;
    let (n_patches, n_preds) = (h[4], h[5]);
    let dlen = u16::from_le_bytes([h[6], h[7]]) as usize;
    let num_raw = u32::from_le_bytes([h[8], h[9], h[10], h[11]]);
    let den_raw = u32::from_le_bytes([h[12], h[13], h[14], h[15]]);
    if a > MAX_STEP_ACCOUNTS || (a == 0 && !kind.is_builtin()) {
        return Err(MalformedWire);
    }
    if dlen > MAX_STEP_DATA {
        return Err(MalformedWire);
    }
    if let StepKind::Builtin(b) = kind {
        if a != b.n_accounts()
            || n_patches != 0
            || n_preds != 0
            || dlen != 0
            || num_raw != den_raw
            || !b.payer_side_ok(src, dst)
        {
            return Err(BuiltinStepInvalid);
        }
    }
    let num = amt32::decode(num_raw)?;
    let den = amt32::decode(den_raw)?;
    if num == 0 || den == 0 {
        return Err(Coverage(COV_BIT_ZERO_RATE));
    }

    // --- meta -----------------------------------------------------------
    let metas_at = at + STEP_BASE_LEN;
    let metas = d.get(metas_at..metas_at + a).ok_or(MalformedWire)?;
    let mut src_seen = false;
    let mut dst_seen = false;
    for (j, &b) in metas.iter().enumerate() {
        let ix = b & META_INDEX_MASK;
        ctx.acct(ix)?;
        let privileges = b & !META_INDEX_MASK;
        if kind.is_builtin() {
            if privileges != 0 {
                return Err(BuiltinStepInvalid);
            }
        } else if j == 0 {
            if privileges != 0 {
                return Err(MalformedWire);
            }
        } else {
            src_seen |= ix == src;
            dst_seen |= ix == dst;
        }
    }
    if !kind.is_builtin() && !(src_seen && dst_seen) {
        return Err(LegNotInStep);
    }

    // --- patch ----------------------------------------------------------
    let mut pos = metas_at + a;
    if n_patches > 0 {
        covered.clear(dlen);
    }
    for _ in 0..n_patches {
        let (off, len) = check_patch(d, pos)?;
        if off + PATCH_SPAN > dlen {
            return Err(MalformedWire);
        }
        if covered.hits(off, PATCH_SPAN) {
            return Err(MalformedWire);
        }
        covered.mark(off, PATCH_SPAN);
        pos += len;
    }

    // --- predicates -----------------------------------------------------
    let mut jits = 0u8;
    for _ in 0..n_preds {
        let (p, len) = decode_pred(d, pos)?;
        if p.generation() > ctx.ops_ver {
            return Err(MalformedWire);
        }
        match p {
            Pred::PriceLimit {
                off,
                lo_lit,
                hi_lit,
            } => {
                let off = off as usize;
                if off + PRICE_LIMIT_SPAN > dlen || lo_lit >= ctx.n_lits || hi_lit >= ctx.n_lits {
                    return Err(MalformedWire);
                }
                if n_patches > 0 && covered.hits(off, PRICE_LIMIT_SPAN) {
                    return Err(MalformedWire);
                }
            }
            Pred::Impact { in_ix, out_ix, .. } => {
                ctx.acct(in_ix)?;
                ctx.acct(out_ix)?;
            }
            Pred::DataChanged { acct_ix, len, .. } => {
                ctx.acct(acct_ix)?;
                if len == 0 {
                    return Err(MalformedWire);
                }
            }
            Pred::Jit(j) => {
                // One per step, on a venue step.
                if jits > 0 {
                    return Err(MalformedWire);
                }
                jits += 1;
                j.check(ctx)?;
            }
        }
        pos += len;
    }

    // --- venue data -----------------------------------------------------
    if d.len() - pos < dlen {
        return Err(MalformedWire);
    }
    Ok((src, dst, pos + dlen - at))
}

/// The claims, in wire order.
#[derive(Debug, Clone)]
pub struct ClaimIter<'a> {
    data: &'a [u8],
    pos: usize,
    left: u8,
}

impl Iterator for ClaimIter<'_> {
    type Item = Claim;
    fn next(&mut self) -> Option<Claim> {
        if self.left == 0 {
            return None;
        }
        let (c, len) = read_claim(self.data, self.pos)?;
        self.pos += len;
        self.left -= 1;
        Some(c)
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.left as usize))
    }
}

/// The steps, in wire order.
#[derive(Debug, Clone)]
pub struct StepIter<'a> {
    data: &'a [u8],
    pos: usize,
    index: u8,
    left: u8,
}

impl<'a> Iterator for StepIter<'a> {
    type Item = Step<'a>;
    fn next(&mut self) -> Option<Step<'a>> {
        if self.left == 0 {
            return None;
        }
        let (s, len) = read_step(self.data, self.pos, self.index)?;
        self.pos += len;
        self.index = self.index.wrapping_add(1);
        self.left -= 1;
        Some(s)
    }
    /// Skips `n` steps reading only their lengths.
    fn nth(&mut self, n: usize) -> Option<Step<'a>> {
        for _ in 0..n {
            if self.left == 0 {
                return None;
            }
            self.pos = step_end(self.data, self.pos)?;
            self.index = self.index.wrapping_add(1);
            self.left -= 1;
        }
        self.next()
    }
    fn size_hint(&self) -> (usize, Option<usize>) {
        (0, Some(self.left as usize))
    }
}

/// [`SwapView::parse`], as a free function.
pub fn parse(data: &[u8], n_accounts: usize) -> Result<SwapView<'_>, SwapError> {
    SwapView::parse(data, n_accounts)
}

// Below the last code the program compiles: one more line above
// would shift the line numbers of the panics of this file, which are
// in the ELF of `swap`, and would change the `.so` without changing its code.
impl Step<'_> {
    /// SPEC §5 point 7, the part of `IMPACT` that depends only on the bytes, in
    /// the order of the program (`program/swap/src/prelude.rs`, after the `PRICE_LIMIT`),
    /// in two passes over the predicates of the step:
    ///
    /// 1. the permission: `cap_bps ≥ 10⁴` ⇒ `ImpactNotAllowed`. A cap of
    ///    100 % is not a cap (the impact saturates and the predicate constrains
    ///    nothing), and the program rejects it under every config; the rest of the
    ///    permission (`max_impact_bps` 0, or below the cap) belongs to the config;
    /// 2. the accounts, for every predicate `in_ix` then `out_ix`: outside the metas
    ///    `1..A` of the step ⇒ `LegNotInStep`, like `src_ix` and `dst_ix`. Before
    ///    this the program checks that the account is a token account
    ///    (`BadLegAccount`): that belongs to the accounts, and here it is assumed to pass.
    ///
    /// All the caps before all the accounts: a cap of 100 % on the second
    /// predicate wins over an account outside the metas of the first. The program
    /// does not call this method: it runs the same two checks inline, among
    /// those on the accounts and on the config.
    pub fn check_impacts(&self) -> Result<(), SwapError> {
        for p in self.preds() {
            if let Pred::Impact { cap_bps, .. } = p {
                if cap_bps as u64 >= BPS_DENOM {
                    return Err(ImpactNotAllowed);
                }
            }
        }
        for p in self.preds() {
            if let Pred::Impact { in_ix, out_ix, .. } = p {
                for ix in [in_ix, out_ix] {
                    if !self.cpi_metas().iter().any(|m| m & META_INDEX_MASK == ix) {
                        return Err(LegNotInStep);
                    }
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
