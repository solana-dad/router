//! The count of the wire's bytes and accounts, for the engine that searches for
//! a route within the bytes and the 64 keys of a v1 transaction: it searches
//! against `PRELUDE_KEYS + Σ(hop)`, the count of this module, not against a
//! number hard-wired in the builder. The formulas are the ones the parser walks,
//! and the test `swap_wire_layout_is_pinned` ties them to the encoder.
//!
//! [`CU_MODEL`] is the model of the program's compute, and there is one property
//! to keep: the estimate never sits BELOW the truth, because it becomes the
//! `compute_unit_limit` of the v1. The cost of READING the wire is measured
//! ([`CuModel::parse`], [`CuModel::pass`]): the design sheet put it at a fixed
//! 300 CU, and the parse of a 4-hop route costs 3,600. The rest are still
//! estimates, until the first grid of the bench (`swap_cu_budget.rs`).

use crate::consts::{
    ACCOUNT_TYPE_MINT, ACCOUNT_TYPE_OFF, CF_ATA_GATE, CF_HI_EXPLICIT, CF_HI_MASK, CF_RECIPIENT,
    CLAIM_BASE_LEN, CLAIM_HI_LEN, F_FEE_PRESENT, HEADER_FEE_LEN, JIT_BODY_LEN, OP_DATA_CHANGED,
    OP_IMPACT, OP_JIT, OP_PRICE_LIMIT, PATCH_BASE_LEN, PS_CONST, PS_DIV, PS_SOURCE_MASK, PS_XOR,
    STEP_BASE_LEN, TLV_START, TOKEN_ACCOUNT_LEN,
};
use crate::wire::SwapView;

/// The keys every `SWAP` instruction names besides the hops: the program id
/// and the config. The payer already belongs to the message (it pays the fee).
pub const PRELUDE_KEYS: usize = 2;
pub const HEADER_LEN: usize = crate::consts::HEADER_LEN;
pub const LIT_BYTES: usize = crate::consts::LIT_LEN;
/// One step meta: one byte.
pub const META_BYTES: usize = 1;

/// The header: 20 B, +4 with `FEE_PRESENT`.
pub const fn header_bytes(flags: u8) -> usize {
    if flags & F_FEE_PRESENT != 0 {
        HEADER_LEN + HEADER_FEE_LEN
    } else {
        HEADER_LEN
    }
}

/// 10 B, +8 with an explicit `hi`, +2 with `ATA_GATE`, +1 with `RECIPIENT`.
/// It takes the WIRE `cflags` (`Claim::wire_cflags`), which are the ones that
/// carry the form of `hi`.
pub const fn claim_bytes(cflags: u8) -> usize {
    let mut n = CLAIM_BASE_LEN;
    if cflags & CF_HI_MASK == CF_HI_EXPLICIT {
        n += CLAIM_HI_LEN;
    }
    if cflags & CF_ATA_GATE != 0 {
        n += 2;
    }
    if cflags & CF_RECIPIENT != 0 {
        n += 1;
    }
    n
}

/// 11 B, +8 with XOR, +8 with CONST (from the `src_enc` byte).
pub const fn patch_bytes(src_enc: u8) -> usize {
    let mut n = PATCH_BASE_LEN;
    if src_enc & PS_XOR != 0 {
        n += 8;
    }
    if src_enc & PS_SOURCE_MASK == PS_CONST {
        n += 8;
    }
    if src_enc & PS_DIV != 0 {
        n += 8;
    }
    n
}

/// The bytes of a predicate, opcode included; `None` for an unknown opcode.
pub const fn pred_bytes(op: u8) -> Option<usize> {
    match op {
        OP_PRICE_LIMIT => Some(5),
        OP_IMPACT => Some(5),
        OP_DATA_CHANGED => Some(6),
        OP_JIT => Some(1 + JIT_BODY_LEN),
        _ => None,
    }
}

/// `16 + A + Σpatch + Σpred + D`.
pub const fn step_bytes(
    a: usize,
    patch_bytes_sum: usize,
    pred_bytes_sum: usize,
    d: usize,
) -> usize {
    STEP_BASE_LEN + a * META_BYTES + patch_bytes_sum + pred_bytes_sum + d
}

/// The data of one instruction: header (fee included if present), claims,
/// literals, steps.
pub const fn swap_bytes(flags: u8, claims_sum: usize, n_lits: usize, steps_sum: usize) -> usize {
    header_bytes(flags) + claims_sum + n_lits * LIT_BYTES + steps_sum
}

/// The shape of a wire for the CU count: how many claims, steps, metas,
/// patches and predicates the program reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct WireShape {
    pub claims: u64,
    pub steps: u64,
    /// `ΣA` over all the steps.
    pub metas: u64,
    /// `ΣP`.
    pub patches: u64,
    /// `ΣQ`.
    pub preds: u64,
}

impl WireShape {
    /// The shape of a parsed wire.
    pub fn of(v: &SwapView<'_>) -> WireShape {
        let mut w = WireShape {
            claims: v.n_claims() as u64,
            steps: v.n_steps() as u64,
            ..WireShape::default()
        };
        for s in v.steps() {
            w.metas += s.metas.len() as u64;
            w.patches += s.n_patches as u64;
            w.preds += s.n_preds as u64;
        }
        w
    }
}

/// The model of the program's compute. The runtime constants — invoke 946,
/// 250 B per unit — belong to the runtime; `parse_*` and `pass_*` are
/// MEASURED (see [`CuModel::parse`]); the others are still counts of BPF
/// instructions, that is, estimates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CuModel {
    /// The parse (point 1 of the prelude): the fixed part, header and dispatch.
    pub parse_base: u64,
    /// The parse, per claim (gate and recipient included).
    pub parse_per_claim: u64,
    /// The parse, per step (header, rate, chain of fixed checks).
    pub parse_per_step: u64,
    /// The parse, per meta.
    pub parse_per_meta: u64,
    /// The parse, per patch (form and overlap).
    pub parse_per_patch: u64,
    /// The parse, per predicate.
    pub parse_per_pred: u64,
    /// One read pass over the already parsed wire (the iterators), per
    /// claim.
    pub pass_per_claim: u64,
    /// One pass, per step: building the `Step`.
    pub pass_per_step: u64,
    /// One pass, per meta.
    pub pass_per_meta: u64,
    /// One pass, per patch (decoding and `expect`).
    pub pass_per_patch: u64,
    /// One pass, per predicate.
    pub pass_per_pred: u64,
    /// Fixed prelude outside the parse: config and pause, coverage excluded.
    pub prelude_base: u64,
    /// `Clock::get()` via `sol_get_sysvar` (measured elsewhere: 110).
    pub clock: u64,
    /// Classification of one account of the instruction. It is paid on EVERY
    /// account, the entries of U included.
    pub per_account: u64,
    /// Snapshot of one entry of U, ON TOP OF [`Self::per_account`]: the measurement
    /// to cover is the sum of the two (see [`CU_MODEL`]).
    pub per_user_account: u64,
    /// One ATA gate: the `sol_sha256` of the derivation (85 fixed CU plus the
    /// six slices) and the comparison of the keys.
    pub ata_gate: u64,
    /// The coverage check.
    pub coverage: u64,
    /// Per step meta (read, privileges, `CpiAccount`).
    pub step_per_meta: u64,
    /// Per patch verified and written.
    pub step_per_patch: u64,
    /// The two 128-bit `mulDiv` of the step.
    pub step_muldiv: u64,
    /// The slack budget.
    pub step_slack: u64,
    /// One balance read (three per step: `bal(src)` is the one from before).
    pub balance_read: u64,
    /// The fixed remainder of a step.
    pub step_fixed: u64,
    /// The runtime's `DEFAULT_INVOCATION_COST`.
    pub invoke_base: u64,
    /// The runtime's `cpi_bytes_per_unit`.
    pub cpi_bytes_per_unit: u64,
    /// `size_of::<AccountMeta>() + ACCOUNT_INFO_BYTE_SIZE`: 34 + 80.
    pub cpi_bytes_per_account: u64,
    /// `PRICE_LIMIT`.
    pub pred_price_limit: u64,
    /// `IMPACT`: four reads, two 256-bit products.
    pub pred_impact: u64,
    /// `JIT`, per candidate: its reserve reads, its share of the split and
    /// its quotes (measured in `conformance/tests/route_jit.rs`).
    pub pred_jit: u64,
    /// `JIT` of kernel 3, per candidate: a turn of concentrated liquidity
    /// in 256-bit arithmetic for each quote of it.
    pub pred_jit_cl: u64,
    /// One more quote of a constant product or a curve, where a group that
    /// is not all constant products is shared by sixteenths
    /// ([`crate::jit::split_fine`]).
    pub jit_quote: u64,
    /// One more quote of a walk of concentrated liquidity (up to three
    /// turns) or a position, there.
    pub jit_quote_cl: u64,
    /// `JIT` of kernel 4, per candidate: the pair's reads, its fee's
    /// references at the clock, and its quotes.
    pub pred_jit_bins: u64,
    /// One more quote of kernel 4: a walk across its bins.
    pub jit_quote_bins: u64,
    /// `DATA_CHANGED`, fixed per hash (two hashes: before and after).
    pub pred_data_changed_base: u64,
    /// Epilogue per entry of U: balance, identity, claim.
    pub epilogue_per_user: u64,
    /// The Token-2022 mint gate (§7.1), on top of the ATA gate that carries it.
    pub t22_mint_gate: u64,
    /// Each TLV entry of the mint that the gate walks.
    pub t22_mint_gate_per_ext: u64,
    /// `IX_GUARD` on: finding the sysvar and reading its head.
    pub ix_guard_base: u64,
    /// `IX_GUARD`, per sibling instruction scanned.
    pub ix_guard_per_sibling: u64,
    /// `EMIT_CU`: the three `sol_log_compute_units_`.
    pub emit_cu: u64,
    /// The event of §11.2: `sol_log_data` and the head of the record.
    pub event_base: u64,
    /// The event, per leg (18 B of record).
    pub event_per_step: u64,
}

/// The model: `parse_*` and `pass_*` are measured, the rest are the estimates
/// of the design.
///
/// **The measurements** (LiteSVM 0.16, platform-tools v1.54, the profile of
/// SPEC §1): the parse is `swap_program.so` itself — the skeleton does point 1
/// and answers `BadTag` — minus the same instruction with an unknown tag; the
/// pass is a bench program with the same profile that walks claims, steps,
/// metas, patches (with `expect_holds`) and predicates. Per term (the "model"
/// column is today's [`CU_MODEL`], not the one in force when they were taken):
///
/// | term | measured | model |
/// |---|--:|--:|
/// | parse, fixed | 87 | 140 |
/// | parse, per claim | 80 (87 with the gate) | 140 |
/// | parse, per step | 169 | 200 |
/// | parse, per meta | 22 | 25 |
/// | parse, per patch | 87 (122 for the first of the step, which clears the bitmap) | 100 |
/// | parse, per predicate | 76 (`IMPACT`) - 106 (`PRICE_LIMIT`) | 125 |
/// | pass, per claim | 31 | 40 |
/// | pass, per step | 165 | 190 |
/// | pass, per meta | 7 | 10 |
/// | pass, per patch | 76 | 90 |
/// | pass, per predicate | 64 | 75 |
///
/// On the reference 4-hop route (4 claims, `ΣA = 64`, 8 patches, 3 predicates)
/// the parse measured 3,596 and the model said 4,435; on the SBPFv3 `.so` the
/// parse measures 3,743, and on the multi-deploy `.so` 3,763, against the
/// model's 4,275 (+14%); on the measured shapes the model sits between +4%
/// and +38%. The shapes and the numbers are pinned in
/// `the_parse_model_covers_what_was_measured`; the proof on the real program
/// is the bench's `swap_cu_budget.rs`.
///
/// **Multi-deploy does not move the model.** The multi-deploy program
/// (SPEC §2.1) verifies the config against the runtime's id — one
/// `sol_sha256`, 149 CU with the instructions around it — and keeps the id
/// alive across the parse (+4 fixed CU and +4 per claim in the parse, which is
/// the same code). On the grid of `swap_cu_budget.rs` every row rises by 162 CU
/// and the model stays above the measurement on all of them (at least +17%, at
/// four steps); the parse sits below the model on every shape (at least +4%,
/// "1 step"). Raising `prelude_base` would change the `compute_unit_limit` the
/// router signs, without the estimate ever having dropped below the truth.
///
/// **The first grid** (`swap_cu_budget.rs`): the model sat BELOW the
/// program on an expressible wire, because it had no term for `IX_GUARD` nor
/// for `EMIT_CU`, and because `prelude_base` was 300 against a measured
/// intercept of ~1,365 (with 2 ATA gates taken out). The new terms —
/// `t22_mint_gate`, `ix_guard_*`, `emit_cu`, `event_*` — and the three moved
/// ones (`parse_base` 100 → 140, `prelude_base` 300 → 1,500,
/// `per_user_account` 105 → 170, `ata_gate` 1,500 → 1,750,
/// `epilogue_per_user` 205 → 240) bring the estimate back above the
/// measurement on every row of the grid.
///
/// **The ATA gate**: `ata_gate` drops from 1,750 to **400**. The program no
/// longer calls `sol_create_program_address` — charged a flat 1,500 CU by the
/// runtime — but does the same sha256 with `sol_sha256`
/// (`program/swap/src/prelude.rs`, point 4 of the claims). On the grid of
/// `swap_cu_budget.rs` the gate measures **293 CU** on SPL; 400 keeps the
/// +37% margin that the rest of the model carries.
///
/// **The conditional wire**: `parse_per_claim` rises from 100 to **140**. A
/// claim no longer costs the read of two fixed `i64`: it costs the form of
/// `hi` (`hi_implicit`), its reconstruction and the check that the form is
/// the canonical one (`hi_form`). On the "16 claims with the gate" row of the
/// grid the parse measures **117.6 CU per claim** against the earlier 87; 140
/// keeps the +15% margin of the neighbouring terms. The `pass_*` terms have
/// not been re-measured: the pass reads a claim with one more `match` on the
/// same bytes, and `pass_per_claim` (40) sits 29% above the 31 of the first
/// measurements.
///
/// **The two account terms** (same grid): `per_account` 34 → **24** and
/// `per_user_account` 170 → **150**, that is, about 10% above the
/// measurement instead of 57% and 27%.
///
/// The measurement is that of the grid's fitted line and of the three probes of
/// `an_extra_protected_account_the_event_and_emit_cu_each_have_a_price`:
///
/// | measurement | CU | the model that covers it |
/// |---|--:|--:|
/// | account of the instruction (fit over the 24 token rows) | 21.6 | `per_account` 24 (+11%) |
/// | entry of U, classification, SYSTEM | 96 | `per_account + per_user_account` |
/// | entry of U, classification, TOKEN | 157 | 174 (+10.1% over the 158) |
/// | entry of U, classification, TOKEN-2022 | 158 | same |
/// | entry of U, epilogue, TOKEN-2022 | 212 | `epilogue_per_user` 240 (+13%) |
///
/// **The term to cover on an entry of U is the SUM of the two**, because the
/// prelude classifies the user's accounts too: the 158 CU measured on a
/// Token-2022 entry already include its share of `per_account`. The fitted
/// line's own slope, "133", is the cost per entry of U NET of `per_account`,
/// and on SYSTEM entries at that (the grid's fillers are system accounts:
/// 96 + 58 − 21.6 ≈ 133). Taking `per_user_account` to 146 on that number
/// would have put it at 170 against 158, that is, +7.6% instead of the 10%
/// asked for; 150 keeps the 174 and the margin that the other terms have.
///
/// `epilogue_per_user` stays 240: 212 is the worst measurement (Token-2022)
/// and 240 is already +13%, there is nothing to tighten.
pub const CU_MODEL: CuModel = CuModel {
    parse_base: 140,
    parse_per_claim: 140,
    parse_per_step: 200,
    parse_per_meta: 25,
    parse_per_patch: 100,
    parse_per_pred: 125,
    pass_per_claim: 40,
    pass_per_step: 190,
    pass_per_meta: 10,
    pass_per_patch: 90,
    pass_per_pred: 75,
    prelude_base: 1_500,
    clock: 110,
    per_account: 24,
    per_user_account: 150,
    ata_gate: 400,
    coverage: 60,
    step_per_meta: 51,
    step_per_patch: 55,
    step_muldiv: 400,
    step_slack: 150,
    balance_read: 45,
    step_fixed: 25,
    invoke_base: 946,
    cpi_bytes_per_unit: 250,
    cpi_bytes_per_account: 114,
    pred_price_limit: 40,
    pred_impact: 250,
    pred_jit: 4_600,
    pred_jit_cl: 20_000,
    jit_quote: 300,
    jit_quote_cl: 6_500,
    pred_jit_bins: 40_000,
    jit_quote_bins: 18_000,
    pred_data_changed_base: 85,
    epilogue_per_user: 240,
    t22_mint_gate: 130,
    t22_mint_gate_per_ext: 50,
    ix_guard_base: 150,
    ix_guard_per_sibling: 100,
    emit_cu: 320,
    event_base: 420,
    event_per_step: 20,
};

impl CuModel {
    /// The parse of the wire (point 1 of the prelude). To be added to
    /// [`prelude`](Self::prelude), which does not count it.
    pub const fn parse(&self, w: WireShape) -> u64 {
        sum(&[
            self.parse_base,
            w.claims.saturating_mul(self.parse_per_claim),
            w.steps.saturating_mul(self.parse_per_step),
            w.metas.saturating_mul(self.parse_per_meta),
            w.patches.saturating_mul(self.parse_per_patch),
            w.preds.saturating_mul(self.parse_per_pred),
        ])
    }

    /// One read pass over the parsed wire. The program makes at least two
    /// (point 7 of the prelude and the loop of §10), plus one over the claims
    /// at point 6; [`step`](Self::step) does not count them.
    pub const fn pass(&self, w: WireShape) -> u64 {
        sum(&[
            w.claims.saturating_mul(self.pass_per_claim),
            w.steps.saturating_mul(self.pass_per_step),
            w.metas.saturating_mul(self.pass_per_meta),
            w.patches.saturating_mul(self.pass_per_patch),
            w.preds.saturating_mul(self.pass_per_pred),
        ])
    }

    /// `1500 + 110 + R·24 + U·150 + 400·gate + 60`, with `R` the accounts of
    /// the instruction and `U` the user's entries. `U ⊆ R`: an entry of U pays
    /// both terms, and it is their SUM that sits above the 158 CU measured on
    /// a Token-2022 entry. Saturating arithmetic: an estimate does not
    /// panic.
    pub const fn prelude(&self, r: u64, u: u64, n_ata_gates: u64) -> u64 {
        sum(&[
            self.prelude_base,
            self.clock,
            r.saturating_mul(self.per_account),
            u.saturating_mul(self.per_user_account),
            n_ata_gates.saturating_mul(self.ata_gate),
            self.coverage,
        ])
    }

    /// One step: `A·51 + P·55 + 400 + 150 + 3·45 + 25 + preds + 946 +
    /// ⌊D/250⌋ + ⌊114·A/250⌋ + Σ⌊len/250⌋`, with `acct_len_units` the sum
    /// of `⌊len(account)/250⌋` over the accounts of the CPI (executable
    /// programs included: they are charged for being named).
    pub const fn step(&self, a: u64, p: u64, preds_cu: u64, d: u64, acct_len_units: u64) -> u64 {
        sum(&[
            a.saturating_mul(self.step_per_meta),
            p.saturating_mul(self.step_per_patch),
            self.step_muldiv,
            self.step_slack,
            self.balance_read.saturating_mul(3),
            self.step_fixed,
            preds_cu,
            self.invoke_base,
            per_unit(d, self.cpi_bytes_per_unit),
            per_unit(
                self.cpi_bytes_per_account.saturating_mul(a),
                self.cpi_bytes_per_unit,
            ),
            acct_len_units,
        ])
    }

    /// `DATA_CHANGED` over `len` bytes: two `sol_sha256`, ~85 + len/2 each.
    pub const fn pred_data_changed(&self, len: u64) -> u64 {
        self.pred_data_changed_base
            .saturating_add(len / 2)
            .saturating_mul(2)
    }

    /// `U·epilogue_per_user`.
    pub const fn epilogue(&self, u: u64) -> u64 {
        u.saturating_mul(self.epilogue_per_user)
    }

    /// The Token-2022 mint gate on a mint of `n_exts` TLV entries, on top of
    /// the ATA gate that carries it.
    pub const fn t22_gate(&self, n_exts: u64) -> u64 {
        self.t22_mint_gate
            .saturating_add(n_exts.saturating_mul(self.t22_mint_gate_per_ext))
    }

    /// `IX_GUARD` on, with `n_siblings` sibling instructions scanned.
    /// **The quotes a candidate of a group of `n` is priced with**, where
    /// the group is shared by sixteenths ([`crate::jit::split_fine`]): the
    /// coarse sharing (`2n + 6`), the ranking of the first sixteenth (`n`),
    /// the sixteenths (`16n`) and the passes of moves between every two
    /// candidates (`2n(n − 1)` a pass), a candidate's share of them rounded
    /// up.
    pub const fn jit_quotes(n: u64) -> u64 {
        if n == 0 {
            return 0;
        }
        let refine = 2 * n * n.saturating_sub(1) * crate::jit::JIT_REFINE_PASSES as u64;
        // The split's own shares, one quote each ([`crate::jit::choose`]).
        (2 * n + 6 + n + 16 * n + refine + n).div_ceil(n)
    }

    pub const fn ix_guard(&self, n_siblings: u64) -> u64 {
        self.ix_guard_base
            .saturating_add(n_siblings.saturating_mul(self.ix_guard_per_sibling))
    }

    /// The event of §11.2 on a route of `steps` legs.
    pub const fn event(&self, steps: u64) -> u64 {
        self.event_base
            .saturating_add(steps.saturating_mul(self.event_per_step))
    }
}

/// **How many TLV entries the mint gate walks** (SPEC §7.1), that is, the input
/// of [`CuModel::t22_gate`], counted the way the program walks them
/// (`program/swap/src/tlv.rs::walk`): from byte [`TLV_START`], `[type u16][len u16]
/// [value]`, and the list ends at type 0, at a header that does not fit or
/// at a value that runs past the data. An SPL mint, or a Token-2022 one with
/// no TLV, counts 0.
///
/// It lives here and not in the program because it is the input of the MODEL:
/// whoever declares the CU must count the same entries the gate then walks,
/// and two separate walks would become two truths.
pub fn tlv_entries(d: &[u8]) -> u64 {
    if d.len() <= TOKEN_ACCOUNT_LEN || d[ACCOUNT_TYPE_OFF] != ACCOUNT_TYPE_MINT {
        return 0;
    }
    let mut n = 0;
    let mut pos = TLV_START;
    while pos < d.len() {
        let Some(t) = d.get(pos..pos + 2) else { break };
        if u16::from_le_bytes([t[0], t[1]]) == 0 {
            break;
        }
        let Some(l) = d.get(pos + 2..pos + 4) else {
            break;
        };
        let value = u16::from_le_bytes([l[0], l[1]]) as usize;
        let start = pos + 4;
        if d.get(start..start + value).is_none() {
            break;
        }
        n += 1;
        pos = start + value;
    }
    n
}

const fn sum(xs: &[u64]) -> u64 {
    let mut acc = 0u64;
    let mut i = 0;
    while i < xs.len() {
        acc = acc.saturating_add(xs[i]);
        i += 1;
    }
    acc
}

/// `⌊x / unit⌋`, 0 with `unit == 0`.
const fn per_unit(x: u64, unit: u64) -> u64 {
    match x.checked_div(unit) {
        Some(q) => q,
        None => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::consts::{CF_HI_EQ_LO, CF_HI_MAX};
    // The crate is `no_std` in the run without features: `vec!` and `Vec` come
    // from an explicit `std`, as in the other test modules.
    use std::vec;
    use std::vec::Vec;

    #[test]
    fn the_cu_model_is_as_designed() {
        let m = CU_MODEL;
        // Prelude, the reference 4-hop route: R = 40, U = 6, 2 ATA gates.
        // The two account terms are the ones tightened on the grid of
        // the bench's `swap_cu_budget.rs` (24 and 150; they were 34 and 170).
        assert_eq!(
            m.prelude(40, 6, 2),
            1_500 + 110 + 40 * 24 + 6 * 150 + 800 + 60
        );
        // An entry of U pays both terms, and it is the sum that must sit
        // above the 158 CU measured on a Token-2022 entry.
        assert!(m.per_account + m.per_user_account >= 158);
        assert!(m.epilogue_per_user >= 212);
        // A step of 13 accounts, 2 patches, no predicate, 300 B of data.
        let s = m.step(13, 2, 0, 300, 0);
        assert_eq!(
            s,
            13 * 51 + 2 * 55 + 400 + 150 + 135 + 25 + 946 + 300 / 250 + (114 * 13) / 250
        );
        assert_eq!(m.epilogue(6), 6 * 240);
        assert_eq!(m.pred_data_changed(64), 2 * (85 + 32));
        // The first grid's terms: flags and gates the model did not see.
        assert_eq!(m.t22_gate(0), 130);
        assert_eq!(m.t22_gate(6), 130 + 6 * 50);
        assert_eq!(m.ix_guard(0), 150);
        assert_eq!(m.ix_guard(12), 150 + 1_200);
        assert_eq!(m.event(4), 420 + 80);
        assert_eq!(m.emit_cu, 320);
        assert_eq!(m.t22_gate(u64::MAX), u64::MAX);
        assert_eq!(m.ix_guard(u64::MAX), u64::MAX);
        assert_eq!(m.event(u64::MAX), u64::MAX);
        assert_eq!(m.prelude(u64::MAX, u64::MAX, u64::MAX), u64::MAX);
        let zero = CuModel {
            cpi_bytes_per_unit: 0,
            ..CU_MODEL
        };
        assert!(zero.step(1, 1, 1, 1, 1) > 0);
    }

    /// The shapes measured on SBF (see [`CU_MODEL`]): `(shape, CU of the parse,
    /// CU of one pass)`, and the model never sits below. If a change to the
    /// parser moves them, re-measure them here and in the bench's `swap_cu_budget.rs`.
    #[test]
    fn the_parse_model_covers_what_was_measured() {
        let shape = |claims, steps, metas, patches, preds| WireShape {
            claims,
            steps,
            metas,
            patches,
            preds,
        };
        // The 255-patch shape of the live grid is not here: its parse
        // measures 22,622 CU (the multi-deploy run, see below), and no
        // measurement exists of a PASS over 255 patches — a computed number
        // in a table that says "measured" would be a lie.
        //
        // The PARSE column is re-measured on the multi-deploy `.so`
        // (SPEC §2.1): +4 CU on every shape, plus 4 more per claim
        // (4-hop: 3,743 → 3,763; 16 claims: 2,190 → 2,258). The parse is the
        // same code, inlined in `swap()`, which now keeps the deploy's id
        // alive for the prelude: one register fewer in the claim loop
        // (proved with a build that re-reads the id after the parse: the
        // numbers go back to the earlier ones, to the CU). The shape
        // `(0, 32, 96, 0, 96)` is now in the live grid ("32 steps, Q = 3").
        //
        // Before that, the column was re-measured on the SBPFv3 `.so`
        // of the time (cargo-build-sbf 4.2.0, platform-tools v1.56,
        // `--arch v3`; sha256 34989e7b…), with
        // `cargo test --release --test swap_cu_budget
        // the_parse_model_never_sits_below_the_program -- --nocapture`
        // in the bench: the real program in LiteSVM. Until then the
        // column came from the v0 ELF (platform-tools v1.54), and on one
        // row (A = 23: 22,599 against 22,920) it sat 321 CU BELOW the v3
        // `.so`. The live grid of that run did not have the shape
        // `(0, 32, 96, 0, 96)`: it is `steps(32, 0, 0, 3)` of the same bench,
        // measured separately in the same run (15,144; it was 14,903 in the first run).
        //
        // The PASS column is still the first run on the host bench, which
        // no live grid re-measures. A pass that cost more would be absorbed
        // by the margin anyway: 40 against 31 per claim.
        let measured = [
            // The reference 4-hop route.
            (shape(4, 4, 64, 8, 3), 3_763, 1_990),
            (shape(0, 1, 3, 0, 0), 400, 195),
            (shape(0, 32, 96, 0, 0), 7_468, 5_465),
            (shape(0, 32, 768, 0, 0), 22_924, 9_945),
            (shape(0, 32, 96, 32, 0), 11_436, 7_865),
            (shape(0, 32, 96, 64, 0), 14_220, 10_201),
            (shape(0, 1, 3, 100, 0), 9_137, 7_497),
            (shape(0, 32, 96, 0, 96), 15_148, 11_577),
            (shape(0, 32, 96, 32, 96), 21_516, 13_977),
            (shape(16, 1, 3, 0, 0), 2_258, 771),
        ];
        let m = CU_MODEL;
        for (w, parse, pass) in measured {
            let (p, q) = (m.parse(w), m.pass(w));
            assert!(p >= parse, "{w:?}: parse {p} < measured {parse}");
            assert!(q >= pass, "{w:?}: one pass {q} < measured {pass}");
            // Tight enough to remain a number, not an arbitrary ceiling.
            assert!(
                p * 10 <= parse * 16,
                "{w:?}: parse {p} over +60% of {parse}"
            );
            assert!(
                q * 10 <= pass * 16,
                "{w:?}: one pass {q} over +60% of {pass}"
            );
        }
        assert_eq!(m.parse(WireShape::default()), m.parse_base);
        let max = shape(u64::MAX, u64::MAX, u64::MAX, u64::MAX, u64::MAX);
        assert_eq!(m.parse(max), u64::MAX);
        assert_eq!(m.pass(max), u64::MAX);
    }

    /// The TLV entries are counted the way the gate walks them: an SPL mint has
    /// none, type 0 closes the list, and a truncated entry is not counted (there
    /// the gate gives `MintExtensionDenied` and goes no further).
    #[test]
    fn the_tlv_entries_are_the_ones_the_gate_walks() {
        assert_eq!(tlv_entries(&[]), 0);
        assert_eq!(tlv_entries(&[0u8; TOKEN_ACCOUNT_LEN]), 0);
        // Byte 165 says "mint"; without it, there is no TLV to walk.
        let mut d = vec![0u8; TLV_START];
        d[ACCOUNT_TYPE_OFF] = ACCOUNT_TYPE_MINT;
        assert_eq!(tlv_entries(&d), 0);
        let push = |d: &mut Vec<u8>, t: u16, value: &[u8]| {
            d.extend_from_slice(&t.to_le_bytes());
            d.extend_from_slice(&(value.len() as u16).to_le_bytes());
            d.extend_from_slice(value);
        };
        push(&mut d, 14, &[7u8; 64]); // TransferHook
        assert_eq!(tlv_entries(&d), 1);
        push(&mut d, 26, &[3u8; 33]); // Pausable
        push(&mut d, 18, &[1u8; 68]); // MetadataPointer & co.
        assert_eq!(tlv_entries(&d), 3);
        // Type 0 closes: what follows is not an entry.
        let mut closed = d.clone();
        push(&mut closed, 0, &[9u8; 16]);
        push(&mut closed, 7, &[9u8; 8]);
        assert_eq!(tlv_entries(&closed), 3);
        // An entry that declares more value than is left is not counted.
        let mut cutoff = d.clone();
        cutoff.extend_from_slice(&19u16.to_le_bytes());
        cutoff.extend_from_slice(&600u16.to_le_bytes());
        cutoff.extend_from_slice(&[4u8; 8]);
        assert_eq!(tlv_entries(&cutoff), 3);
        // And neither is a header cut in half.
        let mut short = d.clone();
        short.extend_from_slice(&[5u8; 3]);
        assert_eq!(tlv_entries(&short), 3);
        assert_eq!(CU_MODEL.t22_gate(tlv_entries(&d)), 130 + 3 * 50);
    }

    #[test]
    fn the_byte_budget_sums_its_parts() {
        assert_eq!(PRELUDE_KEYS, 2);
        assert_eq!(swap_bytes(0, 0, 0, step_bytes(1, 0, 0, 0)), 20 + 17);
        // With the fee the header is 24: the four bytes come back only there.
        assert_eq!(
            swap_bytes(F_FEE_PRESENT, 0, 0, step_bytes(1, 0, 0, 0)),
            24 + 17
        );
        // The router's claims, in the forms it actually writes:
        // exact-in source with the gate, destination with the gate, payer.
        assert_eq!(claim_bytes(CF_HI_EQ_LO | CF_ATA_GATE), 12);
        assert_eq!(claim_bytes(CF_HI_MAX | CF_ATA_GATE), 12);
        assert_eq!(claim_bytes(CF_HI_MAX), 10);
        // And the hybrid claim, which pays its eight bytes.
        assert_eq!(claim_bytes(CF_HI_EXPLICIT), 18);
        // A mixed 4-hop route, with the new claims.
        let steps = step_bytes(13, 22, 0, 24)
            + step_bytes(11, 22, 4, 42)
            + step_bytes(17, 22, 4, 41)
            + step_bytes(23, 22, 5, 25);
        assert_eq!(steps, 75 + 95 + 100 + 91);
    }
}
