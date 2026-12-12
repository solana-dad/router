//! The pinned wire, a negative test for every error the parser can return,
//! and the proptests: total parse on noise and on mutations of good wires,
//! round trip encoder → parser → encoder, total `describe`.

use std::collections::BTreeSet;
use std::vec;
use std::vec::Vec;

use proptest::prelude::*;

use super::*;
use crate::budget::{claim_bytes, patch_bytes, pred_bytes, step_bytes, swap_bytes};
use crate::describe::describe;
use crate::encode::{StepSpec, SwapBuilder};

const W: bool = true;

/// The accounts of the base wire: 0 payer, 1 config, 2 source, 3 wSOL, 4 ATA of
/// the recipient, 5 vault, 6 venue state, 7 mint A, 8 mint B, 9 fee,
/// 10 venue program, 11 Token, 12 System, 13 free.
const N: usize = 14;

fn meta(ix: u8, w: bool, s: bool) -> AcctMeta {
    AcctMeta::new(ix, w, s)
}

/// The bounds of Orca (`MIN_SQRT_PRICE`, `MAX_SQRT_PRICE`) and the value of
/// the PRICE_LIMIT of the base wire.
const PL_MIN: u128 = 4_295_048_016;
const PL_MAX: u128 = 79_226_673_515_401_279_992_447_579_055;
const PL_V: u128 = 1 << 64;

/// The base wire: three claims (payer, source with gate, third-party
/// recipient), three literals, four steps (venue with three patches and three
/// predicates, UNWRAP, WRAP, venue).
fn base() -> SwapBuilder {
    let mut b = SwapBuilder::new(1_000, 1_800_000_000);
    b.slack_budget_bps(50).fee(30, 9, false);
    b.lit([0xAB; 32]);
    let mut lo = [0u8; 32];
    lo[..16].copy_from_slice(&PL_MIN.to_le_bytes());
    b.lit(lo);
    let mut hi = [0u8; 32];
    hi[..16].copy_from_slice(&PL_MAX.to_le_bytes());
    b.lit(hi);
    b.claim(Claim::new(0, -5_000, 0).boundary());
    b.claim(Claim::new(2, -1_000, -1_000).boundary().ata_gate(7, 254));
    b.claim(
        Claim::new(4, 900, i64::MAX)
            .boundary()
            .ata_gate(8, 255)
            .recipient(0),
    );
    // The PRICE_LIMIT at 48 reads 2⁶⁴ (price 1 in Q64.64), between the two bounds.
    let mut data: Vec<u8> = (0..64u8).collect();
    data[48..64].copy_from_slice(&PL_V.to_le_bytes());
    let at = |o: usize| u64::from_le_bytes(data[o..o + 8].try_into().unwrap());
    let (e8, e16, e32) = (at(8), at(16), at(32));
    b.venue_step(
        3,
        2,
        3,
        10,
        &[
            meta(2, W, false),
            meta(3, W, false),
            meta(5, W, false),
            meta(0, W, true),
        ],
        &data,
    )
    .rate(amt32::encode_floor(900), amt32::encode_ceil(1_000).unwrap())
    .patch(Patch::running_in(8, e8))
    .patch(Patch::hop_min_out(16, e16 ^ 0x5555).xor(0x5555))
    .patch(Patch::constant(32, e32, 77))
    .pred(Pred::PriceLimit {
        off: 48,
        lo_lit: 1,
        hi_lit: 2,
    })
    // IMPACT on the vault (5) and on the wSOL (3): two accounts among the
    // metas `1..A` of the step, as the program requires (it used to be 5 and
    // 6, and 6 is not a meta of the step; `check_static` did not see it, the
    // program returns `LegNotInStep`).
    .pred(Pred::Impact {
        in_ix: 5,
        out_ix: 3,
        cap_bps: 100,
    })
    .pred(Pred::DataChanged {
        acct_ix: 6,
        off: 0,
        len: 32,
    });
    b.step(StepSpec::unwrap_wsol(3, 11));
    b.step(StepSpec::wrap_sol(3, 12, 11));
    b.venue_step(
        1,
        3,
        4,
        10,
        &[meta(3, W, false), meta(4, W, false)],
        &[9; 8],
    )
    .rate(amt32::encode_floor(5), amt32::encode_ceil(7).unwrap());
    b
}

// The offsets of the base wire (pinned by `base_offsets_are_what_the_tests_assume`).
// The base wire has the fee, so the header is 24; the three claims are 10, 12 and
// 13 B because their `hi` are `0`, `lo` and `i64::MAX`, that is three implicit
// forms (they were 18, 20 and 21 when `hi` was always written out in full).
const C0: usize = 24;
const C1: usize = 34;
const C2: usize = 46;
const LITS: usize = 59;
const S0: usize = 155;
const S0_METAS: usize = S0 + 16;
const S0_P0: usize = S0_METAS + 5;
const S0_P1: usize = S0_P0 + 11;
const S0_P2: usize = S0_P1 + 19;
const S0_Q0: usize = S0_P2 + 19;
const S0_Q1: usize = S0_Q0 + 5;
const S0_Q2: usize = S0_Q1 + 5;
const S0_DATA: usize = S0_Q2 + 6;
const S1: usize = S0_DATA + 64;
const S2: usize = S1 + 17;
const S3: usize = S2 + 18;
const END: usize = S3 + 16 + 3 + 8;

fn wire() -> Vec<u8> {
    base().build()
}

fn parse_n(w: &[u8], n: usize) -> Result<SwapView<'_>, SwapError> {
    SwapView::parse(w, n)
}

fn with(f: impl FnOnce(&mut Vec<u8>)) -> Vec<u8> {
    let mut w = wire();
    f(&mut w);
    w
}

fn put16(w: &mut [u8], at: usize, v: u16) {
    w[at..at + 2].copy_from_slice(&v.to_le_bytes());
}
fn put32(w: &mut [u8], at: usize, v: u32) {
    w[at..at + 4].copy_from_slice(&v.to_le_bytes());
}
fn put64(w: &mut [u8], at: usize, v: u64) {
    w[at..at + 8].copy_from_slice(&v.to_le_bytes());
}

/// Touches everything a view exposes and checks that the iterators
/// yield exactly the counts of the header and cover all the bytes.
fn walk(v: &SwapView<'_>) {
    let claims: Vec<Claim> = v.claims().collect();
    assert_eq!(claims.len(), v.n_claims() as usize);
    let lits: Vec<&[u8; 32]> = v.lits().collect();
    assert_eq!(lits.len(), v.n_lits() as usize);
    for i in 0..v.n_lits() {
        assert!(v.lit(i).is_some());
        assert!(v.lit_u128(i).is_some());
    }
    assert!(v.lit(v.n_lits()).is_none());
    let mut steps_len = 0;
    let mut n_steps = 0;
    for (i, s) in v.steps().enumerate() {
        assert_eq!(s.index as usize, i);
        assert_eq!(s.patches().count(), s.n_patches as usize);
        assert_eq!(s.preds().count(), s.n_preds as usize);
        let p: usize = s.patches().map(|p| p.byte_len()).sum();
        let q: usize = s.preds().map(|p| p.byte_len()).sum();
        assert_eq!(p, s.patches_raw.len());
        assert_eq!(q, s.preds_raw.len());
        assert_eq!(s.byte_len(), step_bytes(s.metas.len(), p, q, s.data.len()));
        assert!(s.rate_num > 0 && s.rate_den > 0);
        for p in s.patches() {
            assert!(p.off as usize + 8 <= s.data.len());
            let _ = p.expect_holds(s.data);
        }
        assert_eq!(
            s.patch_offsets().collect::<Vec<_>>(),
            s.patches().map(|p| p.off).collect::<Vec<_>>()
        );
        assert_eq!(s.cpi_metas().len() + s.program_metas().len(), s.metas.len());
        let _ = s.program_meta();
        // The static pieces are as total as the parse.
        let _ = s.check_chain(Some(0));
        let _ = s.check_signer_metas();
        let _ = s.check_patch_expects();
        let _ = v.check_price_limits(&s);
        steps_len += s.byte_len();
        n_steps += 1;
    }
    assert_eq!(n_steps, v.n_steps() as usize);
    let claims_len: usize = claims.iter().map(Claim::byte_len).sum();
    assert_eq!(
        swap_bytes(v.flags(), claims_len, v.n_lits() as usize, steps_len),
        v.bytes().len()
    );
    assert_eq!(v.claims_offset(), crate::budget::header_bytes(v.flags()));
    assert_eq!(
        v.step(v.n_steps() - 1).map(|s| s.dst_ix),
        Some(v.last_dst_ix())
    );
    let _ = v.check_static();
    let _ = v.static_coverage();
}

// ---------------------------------------------------------------------------
// The pinned wire
// ---------------------------------------------------------------------------

#[test]
fn swap_wire_layout_is_pinned() {
    // Header: 20 B fixed, +4 with the fee.
    assert_eq!((HEADER_LEN, HEADER_FEE_LEN), (20, 4));
    let mut b = SwapBuilder::new(0x1122_3344_5566_7788, 0xA1B2_C3D4);
    b.slack_budget_bps(0x0102)
        .fee(0x0304, 5, true)
        .ix_guard(true)
        .emit_cu(true);
    b.step(StepSpec::wrap_sol(1, 2, 3));
    // Without claims the wire has no coverage: what matters here is the form, point 1.
    let w = b.encode_unchecked();
    assert!(SwapView::parse(&w, 64).is_ok());
    assert_eq!(w[0], 0x01, "tag");
    assert_eq!(w[1], 1, "ops_ver");
    assert_eq!((w[2], w[3], w[4]), (0, 1, 0), "n_claims, n_steps, n_lits");
    assert_eq!(
        w[5],
        F_FEE_ON_INPUT | F_FEE_PRESENT | F_IX_GUARD | F_EMIT_CU
    );
    assert_eq!(w[5], 0b0001_0111);
    assert_eq!(w[6..8], [0x02, 0x01], "slack_budget_bps");
    assert_eq!(w[8..12], [0xD4, 0xC3, 0xB2, 0xA1], "deadline_unix");
    assert_eq!(
        w[12..20],
        0x1122_3344_5566_7788u64.to_le_bytes(),
        "amount_in"
    );
    // The fee tail, at the end of the header and only with its flag.
    assert_eq!(w[20..22], [0x04, 0x03], "fee_bps");
    assert_eq!(w[22], 5, "fee_acct_ix");
    assert_eq!(w[23], 0, "reserved");
    assert_eq!(w.len(), 24 + 18, "header with the fee + one WRAP_SOL");
    // The same route without fee: four bytes fewer, and nothing else changes.
    let mut nf = b.clone();
    nf.no_fee();
    let wnf = nf.encode_unchecked();
    assert_eq!(wnf.len(), w.len() - 4);
    assert_eq!(wnf[6..20], w[6..20], "the rest of the header does not move");
    assert_eq!(
        wnf[20..],
        w[24..],
        "and the claims start four bytes earlier"
    );

    // Claim: 10 B fixed, +8 with an explicit `hi`, +2 with the gate, +1 with
    // the recipient. The four forms, in canonical order.
    assert_eq!(claim_bytes(CF_HI_MAX), 10);
    assert_eq!(claim_bytes(CF_HI_ZERO | CF_FRESH | CF_BOUNDARY), 10);
    assert_eq!(claim_bytes(CF_HI_EQ_LO | CF_ATA_GATE), 12);
    assert_eq!(claim_bytes(CF_HI_MAX | CF_ATA_GATE | CF_RECIPIENT), 13);
    assert_eq!(claim_bytes(CF_HI_EXPLICIT), 18);
    assert_eq!(claim_bytes(CF_HI_EXPLICIT | CF_ATA_GATE | CF_RECIPIENT), 21);
    for (lo, hi, form) in [
        (-7i64, 9i64, CF_HI_EXPLICIT),
        (3, i64::MAX, CF_HI_MAX),
        (-5, 0, CF_HI_ZERO),
        (-5, -5, CF_HI_EQ_LO),
        // The two collisions: `[0, 0]` and `[MAX, MAX]` could also be said by
        // `EQ_LO`, but the canonical order is MAX, ZERO, EQ_LO.
        (0, 0, CF_HI_ZERO),
        (i64::MAX, i64::MAX, CF_HI_MAX),
    ] {
        assert_eq!(hi_form(lo, hi), form, "{lo} {hi}");
        assert_eq!(
            hi_implicit(form, lo),
            (form != CF_HI_EXPLICIT).then_some(hi)
        );
    }
    let mut out = Vec::new();
    Claim::new(3, -7, 9).encode_into(&mut out);
    assert_eq!(out.len(), 18, "a free `hi` pays its eight bytes");
    assert_eq!(out[..2], [3, CF_HI_EXPLICIT]);
    assert_eq!(out[2..10], (-7i64).to_le_bytes());
    assert_eq!(out[10..18], 9i64.to_le_bytes());
    out.clear();
    Claim::new(3, 1, i64::MAX)
        .boundary()
        .ata_gate(7, 254)
        .recipient(2)
        .encode_into(&mut out);
    assert_eq!(out.len(), 13);
    assert_eq!(out[1], CF_HI_MAX | CF_ATA_GATE | CF_BOUNDARY | CF_RECIPIENT);
    assert_eq!(out[2..10], 1i64.to_le_bytes());
    assert_eq!(out[10..13], [7, 254, 2], "mint_ix, ata_bump, owner_lit_ix");

    // Meta: 1 B.
    assert_eq!(crate::budget::META_BYTES, 1);
    assert_eq!(AcctMeta::new(5, true, false).to_byte(), Some(0b1000_0101));
    assert_eq!(AcctMeta::new(0, false, true).to_byte(), Some(0b0100_0000));
    assert_eq!(AcctMeta::new(63, true, true).to_byte(), Some(0xFF));
    assert_eq!(AcctMeta::new(64, false, false).to_byte(), None);
    assert_eq!(AcctMeta::from_byte(0xC5), AcctMeta::new(5, true, true));

    // Patch: 11 / 19 / 27.
    let len = |p: Patch| {
        let mut o = Vec::new();
        p.encode_into(&mut o);
        assert_eq!(o.len(), p.byte_len());
        assert_eq!(o.len(), patch_bytes(p.src_enc()));
        o
    };
    assert_eq!(len(Patch::running_in(1, 2)).len(), 11);
    assert_eq!(len(Patch::hop_min_out(1, 2).xor(3)).len(), 19);
    assert_eq!(len(Patch::constant(1, 2, 4)).len(), 19);
    let p = len(Patch::constant(0x0A0B, 2, 4).xor(3));
    assert_eq!(p.len(), 27);
    assert_eq!(p[0], PS_CONST | PS_XOR);
    assert_eq!(p[1..3], [0x0B, 0x0A], "off");
    assert_eq!(p[3..11], 2u64.to_le_bytes(), "expect");
    assert_eq!(p[11..19], 3u64.to_le_bytes(), "mask");
    assert_eq!(p[19..27], 4u64.to_le_bytes(), "value, after the mask");

    // Predicates: 5 / 5 / 6 / 35, opcode included.
    assert_eq!(pred_bytes(OP_PRICE_LIMIT), Some(5));
    assert_eq!(pred_bytes(OP_IMPACT), Some(5));
    assert_eq!(pred_bytes(OP_DATA_CHANGED), Some(6));
    assert_eq!(pred_bytes(OP_JIT), Some(35));
    assert_eq!(pred_bytes(4), None);
    for (p, bytes) in [
        (
            Pred::PriceLimit {
                off: 0x0102,
                lo_lit: 3,
                hi_lit: 4,
            },
            vec![0, 0x02, 0x01, 3, 4],
        ),
        (
            Pred::Impact {
                in_ix: 5,
                out_ix: 6,
                cap_bps: 0x0708,
            },
            vec![1, 5, 6, 0x08, 0x07],
        ),
        (
            Pred::DataChanged {
                acct_ix: 9,
                off: 0x0A0B,
                len: 0x0C0D,
            },
            vec![2, 9, 0x0B, 0x0A, 0x0D, 0x0C],
        ),
    ] {
        let mut o = Vec::new();
        p.encode_into(&mut o);
        assert_eq!(o, bytes);
        assert_eq!(o.len(), p.byte_len());
    }

    // Step: 16 + A + Σpatch + Σpred + D, on the pinned vectors.
    // 11 B patches and 5 B IMPACT predicates. (0,0,0,0) and (1,16,1,0) are
    // FORM vectors: no valid step has them (a builtin carries A = 1 or
    // 2, a venue at least the two accounts of the leg), so they are pinned on
    // the raw bytes; the other two are also built as valid wires.
    let vectors = [
        (0usize, 0usize, 0usize, 0usize, 16usize),
        (1, 16, 1, 0, 44),
        (11, 42, 2, 1, 96),
        (28, 28, 2, 1, 99),
    ];
    for (a, d, p, q, want) in vectors {
        assert_eq!(step_bytes(a, 11 * p, 5 * q, d), want, "{:?}", (a, d, p, q));
        let s = StepSpec {
            kind: if a == 0 {
                StepKind::Builtin(BuiltinKind::UnwrapWsol)
            } else {
                StepKind::Venue { slot: 9 }
            },
            src_ix: 2,
            dst_ix: if a == 0 { 0 } else { 3 },
            metas: (0..a as u8).map(|i| AcctMeta::from_byte(i % 64)).collect(),
            rate_num_raw: 0x0102_0304,
            rate_den_raw: 0x0506_0708,
            patches: (0..p).map(|k| Patch::running_in(8 * k as u16, 0)).collect(),
            preds: (0..q)
                .map(|_| Pred::Impact {
                    in_ix: 1,
                    out_ix: 2,
                    cap_bps: 3,
                })
                .collect(),
            data: vec![0xEE; d],
        };
        let mut o = Vec::new();
        s.encode_into(&mut o);
        assert_eq!(o.len(), want);
        assert_eq!(o.len(), s.byte_len());
        assert_eq!(o[0], if a == 0 { 0x80 } else { 9 }, "kind_slot");
        assert_eq!(o[1..6], [2, s.dst_ix, a as u8, p as u8, q as u8]);
        assert_eq!(o[6..8], (d as u16).to_le_bytes(), "data_len");
        assert_eq!(o[8..12], 0x0102_0304u32.to_le_bytes(), "rate_num");
        assert_eq!(o[12..16], 0x0506_0708u32.to_le_bytes(), "rate_den");
        let metas: Vec<u8> = s.metas.iter().map(|m| m.to_byte().unwrap()).collect();
        assert_eq!(&o[16..16 + a], &metas[..], "metas right after");
        assert_eq!(&o[want - d..], &s.data[..], "the data at the end");
    }
    for (a, d, p, q) in [(11usize, 42usize, 2usize, 1usize), (28, 28, 2, 1)] {
        let mut b = SwapBuilder::new(1, 1);
        let mut metas = vec![meta(2, W, false), meta(3, W, false)];
        metas.extend((2..a - 1).map(|i| meta(i as u8, false, false)));
        let s = b.venue_step(0, 2, 3, 40, &metas, &vec![0; d]);
        for k in 0..p {
            s.patch(Patch::running_in(8 * k as u16, 0));
        }
        for _ in 0..q {
            s.pred(Pred::Impact {
                in_ix: 1,
                out_ix: 2,
                cap_bps: 3,
            });
        }
        let w = b.encode_unchecked();
        let want = step_bytes(a, 11 * p, 5 * q, d);
        assert_eq!(w.len(), 20 + want, "this builder has no fee");
        assert_eq!(b.byte_len(), w.len());
        let v = SwapView::parse(&w, 64).unwrap();
        assert_eq!(v.step(0).unwrap().byte_len(), want);
    }
    // The two real builtins: 17 and 18 B.
    let mut b = SwapBuilder::new(1, 1);
    b.step(StepSpec::unwrap_wsol(3, 11))
        .step(StepSpec::wrap_sol(3, 12, 11));
    let w = b.encode_unchecked();
    assert!(SwapView::parse(&w, 64).is_ok());
    assert_eq!(w.len(), 20 + 17 + 18);
    assert_eq!(w[20], 0x80, "UNWRAP_WSOL");
    assert_eq!(w[20 + 17], 0x81, "WRAP_SOL");
    assert_eq!(w[20 + 17 + 1..20 + 17 + 3], [0, 3], "payer → wSOL");
}

#[test]
fn base_offsets_are_what_the_tests_assume() {
    let w = wire();
    assert_eq!(w.len(), END);
    let v = parse_n(&w, N).unwrap();
    walk(&v);
    let lens: Vec<usize> = v.claims().map(|c| c.byte_len()).collect();
    assert_eq!(lens, [10, 12, 13]);
    assert_eq!((C0, C0 + 10, C1 + 12, C2 + 13), (24, C1, C2, LITS));
    assert_eq!(v.claims_offset(), C0);
    assert_eq!(v.lits_offset(), LITS);
    assert_eq!(v.steps_offset(), S0);
    let offs: Vec<usize> = v.steps().map(|s| s.offset).collect();
    assert_eq!(offs, [S0, S1, S2, S3]);
    assert_eq!(v.step(0).unwrap().data_offset, S0_DATA);
    assert_eq!(w[S0_P0], PS_RUNNING_IN);
    assert_eq!(w[S0_P1], PS_HOP_MIN_OUT | PS_XOR);
    assert_eq!(w[S0_P2], PS_CONST);
    assert_eq!([w[S0_Q0], w[S0_Q1], w[S0_Q2]], [0, 1, 2]);
    assert_eq!(v.fee_charged_ix(), Some(4));
    assert_eq!(v.first_src_ix(), 2);
}

#[test]
fn the_view_reads_back_what_was_built() {
    let b = base();
    let w = b.build();
    let v = parse_n(&w, N).unwrap();
    assert_eq!(
        (v.ops_ver(), v.n_claims(), v.n_steps(), v.n_lits()),
        (1, 3, 4, 3)
    );
    assert!(v.fee_present() && !v.fee_on_input() && !v.ix_guard() && !v.emit_cu());
    assert_eq!(
        (v.fee_bps(), v.fee_acct_ix(), v.slack_budget_bps()),
        (30, 9, 50)
    );
    assert_eq!((v.deadline_unix(), v.amount_in()), (1_800_000_000, 1_000));
    let claims: Vec<Claim> = v.claims().collect();
    assert_eq!(claims, b.claims);
    assert_eq!(claims[2].ata, Some((8, 255)));
    assert_eq!(claims[2].owner_lit_ix, Some(0));
    assert_eq!(v.lit(0), Some(&[0xAB; 32]));
    assert_eq!(v.lit_u128(1), Some(4_295_048_016));
    let s0 = v.step(0).unwrap();
    assert_eq!(s0.kind, StepKind::Venue { slot: 3 });
    assert_eq!((s0.src_ix, s0.dst_ix), (2, 3));
    assert_eq!(s0.program_meta(), Some(AcctMeta::new(10, false, false)));
    assert_eq!(s0.cpi_metas().len(), 4);
    assert_eq!(s0.program_metas(), [10]);
    assert_eq!(s0.meta(4), Some(AcctMeta::new(0, true, true)));
    assert_eq!((s0.rate_num, s0.rate_den), (900, 1_000));
    let patches: Vec<Patch> = s0.patches().collect();
    assert_eq!(patches, b.steps[0].patches);
    assert!(
        patches.iter().all(|p| p.expect_holds(s0.data)),
        "the expects are the bytes of the wire"
    );
    assert_eq!(s0.preds().collect::<Vec<_>>(), b.steps[0].preds);
    assert_eq!(s0.patch_offsets().collect::<Vec<_>>(), [8, 16, 32]);
    assert!(s0.patched(20, 1) && !s0.patched(24, 8));
    let s1 = v.step(1).unwrap();
    assert_eq!(s1.kind, StepKind::Builtin(BuiltinKind::UnwrapWsol));
    assert_eq!((s1.src_ix, s1.dst_ix, s1.metas), (3, 0, &[11u8][..]));
    assert!(s1.program_meta().is_none());
    // A builtin has no CPI metas: its metas are programs (§4.8).
    assert!(s1.cpi_metas().is_empty());
    assert_eq!(s1.program_metas(), [11]);
    assert_eq!(v.step(2).unwrap().metas, [12, 11]);
    assert!(v.step(2).unwrap().cpi_metas().is_empty());
    assert_eq!(v.step(2).unwrap().program_metas(), [12, 11]);
    assert_eq!(v.check_static(), Ok(()));
    assert!(v.step(4).is_none());
    assert_eq!(SwapBuilder::from_view(&v), b);
    assert_eq!(SwapBuilder::from_view(&v).build(), w);
}

// ---------------------------------------------------------------------------
// A negative test for every error, with the exact code
// ---------------------------------------------------------------------------

/// `(name, wire, n_accounts, expected error)`.
fn negatives() -> Vec<(&'static str, Vec<u8>, usize, SwapError)> {
    let n = N;
    let nofee = || {
        let mut b = base();
        b.no_fee();
        b.encode_unchecked()
    };
    let mut t: Vec<(&'static str, Vec<u8>, usize, SwapError)> = vec![
        // --- header ---
        ("empty data", vec![], n, BadTag),
        ("admin tag", vec![TAG_INIT_CONFIG], n, BadTag),
        ("unknown tag", with(|w| w[0] = 0x02), n, BadTag),
        ("only the tag", vec![TAG_SWAP], n, MalformedWire),
        ("ops_ver 0", with(|w| w[1] = 0), n, MalformedWire),
        (
            "ops_ver 3, two bytes",
            vec![TAG_SWAP, 3],
            n,
            OpsVersionTooNew,
        ),
        ("ops_ver 255", with(|w| w[1] = 255), n, OpsVersionTooNew),
        ("short header", wire()[..19].to_vec(), n, MalformedWire),
        ("ops_ver 1, two bytes", vec![TAG_SWAP, 1], n, MalformedWire),
        // The fee tail is inside the header only with the flag: a wire that
        // promises it and does not carry it stops here (a later case:
        // the four bytes used to be always present).
        (
            "truncated fee tail",
            wire()[..23].to_vec(),
            n,
            MalformedWire,
        ),
        ("reserved", with(|w| w[23] = 1), n, ReservedNotZero),
        ("flags bit3", with(|w| w[5] |= 1 << 3), n, ReservedNotZero),
        ("flags bit5", with(|w| w[5] |= 1 << 5), n, ReservedNotZero),
        ("flags bit7", with(|w| w[5] |= 1 << 7), n, ReservedNotZero),
        ("17 claims", with(|w| w[2] = 17), n, MalformedWire),
        ("0 steps", with(|w| w[3] = 0), n, MalformedWire),
        ("33 steps", with(|w| w[3] = 33), n, MalformedWire),
        ("17 literals", with(|w| w[4] = 17), n, MalformedWire),
        (
            "FEE_ON_INPUT without FEE_PRESENT",
            {
                let mut w = nofee();
                w[5] |= F_FEE_ON_INPUT;
                w
            },
            n,
            MalformedWire,
        ),
        (
            "fee_bps 0 with the fee",
            with(|w| put16(w, 20, 0)),
            n,
            MalformedWire,
        ),
        (
            "fee_acct_ix out of range",
            with(|w| w[22] = N as u8),
            n,
            AccountIndexOutOfRange,
        ),
        (
            // The flag moves the point where the claims start: set on
            // a wire that has no tail, the first four bytes of
            // claim 0 end up in the tail, and its fourth byte (a byte
            // of `lo`) is not zero.
            "FEE_PRESENT on a wire without a tail",
            {
                let mut w = nofee();
                w[5] |= F_FEE_PRESENT;
                w
            },
            n,
            ReservedNotZero,
        ),
        ("deadline 0", with(|w| put32(w, 8, 0)), n, MissingDeadline),
        ("amount_in 0", with(|w| put64(w, 12, 0)), n, ZeroAmount),
        // --- claim ---
        (
            "truncated claim",
            wire()[..C0 + 9].to_vec(),
            n,
            MalformedWire,
        ),
        (
            "claim acct_ix out of range",
            with(|w| w[C0] = N as u8),
            n,
            AccountIndexOutOfRange,
        ),
        (
            "claim acct_ix 64 on 200 accounts",
            with(|w| w[C0] = 64),
            200,
            AccountIndexOutOfRange,
        ),
        (
            "cflags bit6",
            with(|w| w[C0 + 1] |= 1 << 6),
            n,
            ReservedNotZero,
        ),
        // Bits 4-5 are the form of `hi`: they are not reserved,
        // but a form that is not the canonical one of `[lo, hi]` is a wire
        // that says the same thing in two ways, and the parser admits one.
        (
            "explicit hi that a form would say",
            {
                let mut w = wire();
                // Claim 0 is `[-5,000, 0]` in ZERO form: rewritten as
                // explicit, with the eight bytes of `hi` at zero.
                w[C0 + 1] &= !CF_HI_MASK;
                w.splice(C0 + 10..C0 + 10, [0; 8]);
                w
            },
            n,
            MalformedWire,
        ),
        (
            "EQ_LO form on a lo that is zero",
            {
                let mut w = wire();
                w[C0 + 1] = (w[C0 + 1] & !CF_HI_MASK) | CF_HI_EQ_LO;
                put64(&mut w, C0 + 2, 0);
                w
            },
            n,
            MalformedWire,
        ),
        // The two other directions: the collision at the other
        // end of the range, and an explicit `hi` equal to `i64::MAX`,
        // that is the form that the parser must require to be implicit.
        (
            "EQ_LO form on a lo that is i64::MAX",
            {
                let mut w = wire();
                w[C0 + 1] = (w[C0 + 1] & !CF_HI_MASK) | CF_HI_EQ_LO;
                put64(&mut w, C0 + 2, i64::MAX as u64);
                w
            },
            n,
            MalformedWire,
        ),
        (
            "explicit hi that is i64::MAX",
            {
                let mut w = wire();
                w[C0 + 1] &= !CF_HI_MASK;
                w.splice(C0 + 10..C0 + 10, i64::MAX.to_le_bytes());
                w
            },
            n,
            MalformedWire,
        ),
        (
            "truncated implicit hi",
            {
                // Claim 2 in explicit form, but without its eight bytes.
                let mut w = wire()[..C2 + 10].to_vec();
                w[C2 + 1] &= !CF_HI_MASK;
                w[2] = 3;
                w
            },
            n,
            MalformedWire,
        ),
        (
            "cflags bit7",
            with(|w| w[C0 + 1] |= 1 << 7),
            n,
            ReservedNotZero,
        ),
        (
            // Claim 0 is in ZERO form: `lo > 0` is `lo > hi`.
            "lo > hi",
            with(|w| put64(w, C0 + 2, 1)),
            n,
            MalformedWire,
        ),
        (
            "truncated gate",
            wire()[..C1 + 11].to_vec(),
            n,
            MalformedWire,
        ),
        (
            "mint_ix out of range",
            with(|w| w[C1 + 10] = N as u8),
            n,
            AccountIndexOutOfRange,
        ),
        (
            "truncated owner",
            wire()[..C2 + 12].to_vec(),
            n,
            MalformedWire,
        ),
        (
            "owner_lit_ix out of range",
            with(|w| w[C2 + 12] = 3),
            n,
            MalformedWire,
        ),
        ("duplicate claim", with(|w| w[C1] = 0), n, DuplicateClaim),
        // --- literal ---
        (
            "truncated literals",
            wire()[..LITS + 95].to_vec(),
            n,
            MalformedWire,
        ),
        // --- step: header ---
        (
            "truncated step",
            wire()[..S0 + 15].to_vec(),
            n,
            MalformedWire,
        ),
        ("builtin kind 2", with(|w| w[S1] = 0x82), n, UnknownOpcode),
        ("builtin kind 127", with(|w| w[S1] = 0xFF), n, UnknownOpcode),
        (
            "src_ix out of range",
            with(|w| w[S0 + 1] = N as u8),
            n,
            AccountIndexOutOfRange,
        ),
        (
            "dst_ix out of range",
            with(|w| w[S0 + 2] = N as u8),
            n,
            AccountIndexOutOfRange,
        ),
        ("src == dst", with(|w| w[S0 + 2] = 2), n, HopChainBroken),
        ("venue with A 0", with(|w| w[S3 + 3] = 0), n, MalformedWire),
        ("A 65", with(|w| w[S0 + 3] = 65), n, MalformedWire),
        ("D 4097", with(|w| put16(w, S0 + 6, 4097)), n, MalformedWire),
        (
            "builtin with A 2",
            with(|w| w[S1 + 3] = 2),
            n,
            BuiltinStepInvalid,
        ),
        (
            "builtin with A 0",
            with(|w| w[S2 + 3] = 0),
            n,
            BuiltinStepInvalid,
        ),
        (
            "builtin with a patch",
            with(|w| w[S1 + 4] = 1),
            n,
            BuiltinStepInvalid,
        ),
        (
            "builtin with a predicate",
            with(|w| w[S1 + 5] = 1),
            n,
            BuiltinStepInvalid,
        ),
        (
            "builtin with data",
            with(|w| put16(w, S1 + 6, 1)),
            n,
            BuiltinStepInvalid,
        ),
        (
            "builtin with different rates",
            with(|w| w[S1 + 8] ^= 1),
            n,
            BuiltinStepInvalid,
        ),
        (
            "builtin with the same quantity in two words",
            // 2 = (1 << 1) at exponent 1, or 2 at exponent 0: different words.
            with(|w| {
                put32(w, S1 + 8, 2);
                put32(w, S1 + 12, (1 << 26) | 1);
            }),
            n,
            BuiltinStepInvalid,
        ),
        (
            "UNWRAP_WSOL to a non-payer",
            with(|w| w[S1 + 2] = 5),
            n,
            BuiltinStepInvalid,
        ),
        (
            "WRAP_SOL from a non-payer",
            {
                let mut b = SwapBuilder::new(1, 1);
                b.step(StepSpec::builtin(BuiltinKind::WrapSol, 3, 4, &[12, 11]));
                b.encode_unchecked()
            },
            n,
            BuiltinStepInvalid,
        ),
        (
            "rate_num exponent 39",
            with(|w| put32(w, S0 + 8, (39 << 26) | 1)),
            n,
            RateExponentOutOfRange,
        ),
        (
            "rate_den exponent 63",
            with(|w| put32(w, S0 + 12, u32::MAX)),
            n,
            RateExponentOutOfRange,
        ),
        ("rate_num 0", with(|w| put32(w, S0 + 8, 0)), n, Coverage(8)),
        ("rate_den 0", with(|w| put32(w, S0 + 12, 0)), n, Coverage(8)),
        (
            "rate_num 0 at exponent 5",
            with(|w| put32(w, S0 + 8, 5 << 26)),
            n,
            Coverage(8),
        ),
        (
            "builtin at rate 0/0",
            with(|w| {
                put32(w, S1 + 8, 0);
                put32(w, S1 + 12, 0);
            }),
            n,
            Coverage(8),
        ),
        // --- step: meta ---
        (
            "truncated metas",
            wire()[..S0_METAS + 2].to_vec(),
            n,
            MalformedWire,
        ),
        (
            "meta out of range",
            with(|w| w[S0_METAS + 3] = 0x80 | N as u8),
            n,
            AccountIndexOutOfRange,
        ),
        (
            "program meta out of range",
            with(|w| w[S0_METAS] = N as u8),
            n,
            AccountIndexOutOfRange,
        ),
        (
            "builtin with a writable meta",
            with(|w| w[S1 + 16] |= META_WRITABLE),
            n,
            BuiltinStepInvalid,
        ),
        (
            "builtin with a signer meta",
            with(|w| w[S2 + 17] |= META_SIGNER),
            n,
            BuiltinStepInvalid,
        ),
        (
            "writable program meta",
            with(|w| w[S0_METAS] |= META_WRITABLE),
            n,
            MalformedWire,
        ),
        (
            "signer program meta",
            with(|w| w[S0_METAS] |= META_SIGNER),
            n,
            MalformedWire,
        ),
        (
            "src absent from the metas",
            with(|w| w[S0_METAS + 1] = 0x80 | 6),
            n,
            LegNotInStep,
        ),
        (
            "dst absent from the metas",
            with(|w| w[S0_METAS + 2] = 0x80 | 6),
            n,
            LegNotInStep,
        ),
        (
            "src only in the program meta",
            with(|w| {
                w[S0_METAS] = 2;
                w[S0_METAS + 1] = 0x80 | 6;
            }),
            n,
            LegNotInStep,
        ),
        // --- step: patch ---
        (
            "truncated patch",
            wire()[..S0_P0 + 10].to_vec(),
            n,
            MalformedWire,
        ),
        (
            "truncated mask",
            wire()[..S0_P1 + 18].to_vec(),
            n,
            MalformedWire,
        ),
        ("source 3", with(|w| w[S0_P0] = 3), n, UnknownOpcode),
        ("source 15", with(|w| w[S0_P0] = 15), n, UnknownOpcode),
        (
            "src_enc bit6 (bit5 is DIV)",
            with(|w| w[S0_P0] |= 1 << 6),
            n,
            ReservedNotZero,
        ),
        (
            "patch beyond D",
            with(|w| put16(w, S0_P2 + 1, 57)),
            n,
            MalformedWire,
        ),
        (
            "patch over another one",
            with(|w| put16(w, S0_P2 + 1, 20)),
            n,
            MalformedWire,
        ),
        (
            "patch over the previous one",
            with(|w| put16(w, S0_P1 + 1, 15)),
            n,
            MalformedWire,
        ),
        // --- step: predicates ---
        (
            "truncated predicate",
            wire()[..S0_Q0 + 4].to_vec(),
            n,
            MalformedWire,
        ),
        ("opcode 4", with(|w| w[S0_Q0] = 4), n, UnknownOpcode),
        ("opcode 255", with(|w| w[S0_Q1] = 255), n, UnknownOpcode),
        (
            "PRICE_LIMIT beyond D",
            with(|w| put16(w, S0_Q0 + 1, 49)),
            n,
            MalformedWire,
        ),
        (
            "PRICE_LIMIT lo_lit out of range",
            with(|w| w[S0_Q0 + 3] = 3),
            n,
            MalformedWire,
        ),
        (
            "PRICE_LIMIT hi_lit out of range",
            with(|w| w[S0_Q0 + 4] = 3),
            n,
            MalformedWire,
        ),
        (
            "PRICE_LIMIT under a patch",
            with(|w| put16(w, S0_Q0 + 1, 30)),
            n,
            MalformedWire,
        ),
        (
            "IMPACT in_ix out of range",
            with(|w| w[S0_Q1 + 1] = N as u8),
            n,
            AccountIndexOutOfRange,
        ),
        (
            "IMPACT out_ix out of range",
            with(|w| w[S0_Q1 + 2] = N as u8),
            n,
            AccountIndexOutOfRange,
        ),
        (
            "DATA_CHANGED acct_ix out of range",
            with(|w| w[S0_Q2 + 1] = N as u8),
            n,
            AccountIndexOutOfRange,
        ),
        (
            "DATA_CHANGED len 0",
            with(|w| put16(w, S0_Q2 + 4, 0)),
            n,
            MalformedWire,
        ),
        // --- data and end ---
        (
            "truncated data",
            wire()[..S0_DATA + 63].to_vec(),
            n,
            MalformedWire,
        ),
        (
            "one byte short",
            wire()[..END - 1].to_vec(),
            n,
            MalformedWire,
        ),
        ("one byte too many", with(|w| w.push(0)), n, MalformedWire),
        // The highest index of the base wire is 12 (System): 12 accounts are not enough.
        ("not enough accounts", wire(), 12, AccountIndexOutOfRange),
        ("no accounts", wire(), 0, AccountIndexOutOfRange),
    ];
    t.sort_by_key(|x| x.3.number());
    t
}

#[test]
fn every_parser_error_has_its_negative_test() {
    let mut seen = BTreeSet::new();
    for (name, w, n, want) in negatives() {
        let got = SwapView::parse(&w, n).map(|_| ());
        assert_eq!(got, Err(want), "{name}");
        assert_eq!(got.unwrap_err().code(), want.code(), "{name}");
        seen.insert(want.number());
        // And `describe` names it.
        let d = describe(&w, &vec![[1u8; 32]; n.min(64)]);
        assert_eq!(d.len(), 1, "{name}");
        assert!(d[0].contains(want.name()), "{name}: {d:?}");
    }
    // All the errors the parser can return, and only those: the checks
    // that the SPEC puts after point 1 (chain, RecipientInvalid, signer)
    // are not here (`every_static_error_has_its_negative_test`).
    let parser_errors: BTreeSet<u32> = [
        BadTag,
        OpsVersionTooNew,
        ReservedNotZero,
        MissingDeadline,
        ZeroAmount,
        MalformedWire,
        AccountIndexOutOfRange,
        DuplicateClaim,
        UnknownOpcode,
        HopChainBroken,
        BuiltinStepInvalid,
        RateExponentOutOfRange,
        Coverage(COV_BIT_ZERO_RATE),
        LegNotInStep,
    ]
    .iter()
    .map(|e| e.number())
    .collect();
    assert_eq!(seen, parser_errors);
}

#[test]
fn the_account_limit_is_min_of_n_accounts_and_64() {
    let w = wire();
    // The highest index of the base wire is 12 (System): 13 accounts are needed.
    assert!(parse_n(&w, 13).is_ok());
    assert_eq!(parse_n(&w, 12).map(|_| ()), Err(AccountIndexOutOfRange));
    assert!(parse_n(&w, 64).is_ok());
    assert!(parse_n(&w, usize::MAX).is_ok());
    let w63 = with(|w| w[C1 + 10] = 63); // mint_ix of claim 1
    assert!(parse_n(&w63, 1000).is_ok());
    assert_eq!(parse_n(&w63, 63).map(|_| ()), Err(AccountIndexOutOfRange));
}

#[test]
fn the_check_order_is_the_stream_order() {
    // Two defects in the same wire: the first in the stream wins.
    let w = with(|w| {
        w[5] |= 1 << 3; // flags, byte 5
        w[2] = 17; // counts, byte 2: later, in the stream of the CHECKS
    });
    assert_eq!(parse_n(&w, N).map(|_| ()), Err(ReservedNotZero));
    // The fee tail is read BEFORE the deadline, even though it comes later
    // in the bytes: it is point 6 against point 7.
    let w = with(|w| {
        w[23] = 1; // reserved of the tail
        put32(w, 8, 0); // deadline
    });
    assert_eq!(parse_n(&w, N).map(|_| ()), Err(ReservedNotZero));
    let w = with(|w| {
        put32(w, 8, 0); // deadline
        put64(w, 12, 0); // amount
    });
    assert_eq!(parse_n(&w, N).map(|_| ()), Err(MissingDeadline));
    // ops_ver before any length.
    assert_eq!(
        parse_n(&[TAG_SWAP, 9, 0xFF], N).map(|_| ()),
        Err(OpsVersionTooNew)
    );
    // A broken claim before a broken step.
    let w = with(|w| {
        w[C0 + 1] |= 0x80;
        w[S0 + 2] = 2;
    });
    assert_eq!(parse_n(&w, N).map(|_| ()), Err(ReservedNotZero));
    // In the step: the index before the chain, the chain before the builtin.
    let w = with(|w| {
        w[S1 + 1] = N as u8;
        w[S1 + 4] = 1;
    });
    assert_eq!(parse_n(&w, N).map(|_| ()), Err(AccountIndexOutOfRange));
    // The form of the builtin belongs to point 1; the chain to point 7.
    let w = with(|w| {
        w[S2 + 1] = 5; // chain
        w[S2 + 4] = 1; // builtin with a patch
    });
    assert_eq!(parse_n(&w, N).map(|_| ()), Err(BuiltinStepInvalid));
    // The zero rate before the metas.
    let w = with(|w| {
        put32(w, S0 + 8, 0);
        w[S0_METAS] |= META_SIGNER;
    });
    assert_eq!(parse_n(&w, N).map(|_| ()), Err(Coverage(8)));
    // The unknown source before the reserved bits of the patch.
    let w = with(|w| w[S0_P0] = 0xE3);
    assert_eq!(parse_n(&w, N).map(|_| ()), Err(UnknownOpcode));
}

// ---------------------------------------------------------------------------
// The order of the SPEC: what the parse must NOT do. Chain,
// RecipientInvalid and the signer bit belong to points 6 and 7; at point 1
// the form rules of §4 of the claims and of the later steps win.
// ---------------------------------------------------------------------------

#[test]
fn the_parse_leaves_chain_recipient_and_signer_to_points_6_and_7() {
    // A duplicate RECIPIENT claim with lo < 0: DuplicateClaim (§4.2, point 1),
    // not RecipientInvalid (§7 point 6).
    let w = with(|w| {
        w[C2] = 2;
        put64(w, C2 + 2, (-1i64) as u64);
    });
    assert_eq!(parse_n(&w, N).map(|_| ()), Err(DuplicateClaim));
    // RECIPIENT without BOUNDARY and an opcode 4 later: UnknownOpcode.
    let w = with(|w| {
        w[C2 + 1] &= !CF_BOUNDARY;
        w[S0_Q0] = 4;
    });
    assert_eq!(parse_n(&w, N).map(|_| ()), Err(UnknownOpcode));
    // Broken chain at step 3 (src 5, which is in the metas) and an exponent 39
    // on the same step: RateExponentOutOfRange.
    let w = with(|w| {
        w[S3 + 1] = 5;
        w[S3 + 16 + 1] = 0x80 | 5;
        put32(w, S3 + 8, (39 << 26) | 1);
    });
    assert_eq!(parse_n(&w, N).map(|_| ()), Err(RateExponentOutOfRange));
    // Broken chain and src absent from the metas: LegNotInStep.
    let w = with(|w| w[S3 + 1] = 5);
    assert_eq!(parse_n(&w, N).map(|_| ()), Err(LegNotInStep));
    // Broken chain at step 1, exponent 39 at step 2: the second.
    let w = with(|w| {
        w[S1 + 1] = 5;
        put32(w, S2 + 8, (39 << 26) | 1);
        put32(w, S2 + 12, (39 << 26) | 1);
    });
    assert_eq!(parse_n(&w, N).map(|_| ()), Err(RateExponentOutOfRange));
    // A non-payer signer meta (7) and dst absent from the metas: LegNotInStep.
    let w = with(|w| {
        w[S0_METAS + 3] = META_SIGNER | 7;
        w[S0_METAS + 2] = 0x80 | 6;
    });
    assert_eq!(parse_n(&w, N).map(|_| ()), Err(LegNotInStep));
    // Non-payer signer at step 0, step 3 broken in its form: point 1
    // reaches step 3 (the program would first return VenueSlotMismatch etc.
    // of step 0, at point 7, if they were there).
    let w = with(|w| {
        w[S0_METAS + 3] |= META_SIGNER;
        w[S3 + 3] = 0;
    });
    assert_eq!(parse_n(&w, N).map(|_| ()), Err(MalformedWire));
    // Alone, the three pass point 1 and fail later.
    for (w, want) in [
        (with(|w| w[S0_METAS + 3] |= META_SIGNER), IllegalSignerMeta),
        (
            with(|w| {
                w[S3 + 1] = 5;
                w[S3 + 16 + 1] = 0x80 | 5;
            }),
            HopChainBroken,
        ),
        (with(|w| put64(w, C2 + 2, 0)), RecipientInvalid),
    ] {
        let v = parse_n(&w, N).unwrap();
        assert_eq!(v.check_static(), Err(want));
    }
}

/// `(name, wire, error)`: wires that pass point 1 and that the static
/// checks reject, with the exact code.
fn static_negatives() -> Vec<(&'static str, Vec<u8>, SwapError)> {
    let b_with = |f: &dyn Fn(&mut SwapBuilder)| {
        let mut b = base();
        f(&mut b);
        b.encode_unchecked()
    };
    let pl = |v: u128| with(|w| w[S0_DATA + 48..S0_DATA + 64].copy_from_slice(&v.to_le_bytes()));
    let lit = |k: usize, v: u128| {
        with(|w| {
            let at = LITS + 32 * k;
            w[at..at + 16].copy_from_slice(&v.to_le_bytes());
        })
    };
    // The claims of the coverage: payer, source, destination, without RECIPIENT.
    let claims = |c: [Claim; 3]| {
        b_with(&|b| {
            b.claims = c.to_vec();
        })
    };
    let payer = Claim::new(0, -5_000, 0).boundary();
    let src = Claim::new(2, -1_000, -1_000).boundary().ata_gate(7, 254);
    let dst = Claim::new(4, 900, i64::MAX).boundary().ata_gate(8, 255);
    vec![
        // --- point 3: the caps of every config ---
        ("fee 1001 bps", with(|w| put16(w, 20, 1001)), FeeTooHigh),
        (
            "slack 10001 bps",
            with(|w| put16(w, 6, 10_001)),
            SlackTooHigh,
        ),
        (
            "fee and slack over: the fee first",
            with(|w| {
                put16(w, 20, u16::MAX);
                put16(w, 6, u16::MAX);
            }),
            FeeTooHigh,
        ),
        // --- point 6 ---
        (
            "RECIPIENT without BOUNDARY",
            with(|w| w[C2 + 1] &= !CF_BOUNDARY),
            RecipientInvalid,
        ),
        (
            "RECIPIENT with lo 0",
            with(|w| put64(w, C2 + 2, 0)),
            RecipientInvalid,
        ),
        (
            "RECIPIENT with lo < 0",
            with(|w| put64(w, C2 + 2, (-1i64) as u64)),
            RecipientInvalid,
        ),
        (
            "RECIPIENT without ATA_GATE",
            b_with(&|b| {
                b.claims[2] = Claim {
                    ata: None,
                    ..b.claims[2]
                }
            }),
            RecipientInvalid,
        ),
        (
            "fee above the cap and broken RECIPIENT: the fee first",
            with(|w| {
                w[C2 + 1] &= !CF_BOUNDARY;
                put16(w, 20, 1001);
            }),
            FeeTooHigh,
        ),
        // --- point 7 ---
        (
            "broken chain",
            with(|w| {
                w[S3 + 1] = 5;
                w[S3 + 16 + 1] = 0x80 | 5;
            }),
            HopChainBroken,
        ),
        (
            "broken chain on the builtin",
            with(|w| w[S1 + 1] = 5),
            HopChainBroken,
        ),
        (
            "signer on a non-payer",
            with(|w| w[S0_METAS + 3] |= META_SIGNER),
            IllegalSignerMeta,
        ),
        ("wrong expect", with(|w| w[S0_P0 + 3] ^= 1), LegPatch(0)),
        (
            "wrong mask of the XOR",
            with(|w| w[S0_P1 + 11] ^= 1),
            LegPatch(0),
        ),
        (
            "wrong expect of the CONST",
            with(|w| w[S0_P2 + 10] ^= 0x80),
            LegPatch(0),
        ),
        (
            "wrong expect at step 3",
            b_with(&|b| {
                b.steps[3].patch(Patch::running_in(0, 0));
            }),
            LegPatch(3),
        ),
        ("PRICE_LIMIT at MIN + 1", pl(PL_MIN + 1), LegPriceLimit(0)),
        ("PRICE_LIMIT at MAX − 1", pl(PL_MAX - 1), LegPriceLimit(0)),
        ("PRICE_LIMIT at 0", pl(0), LegPriceLimit(0)),
        ("PRICE_LIMIT at u128::MAX", pl(u128::MAX), LegPriceLimit(0)),
        (
            "PRICE_LIMIT with MIN = u128::MAX",
            lit(1, u128::MAX),
            LegPriceLimit(0),
        ),
        (
            "PRICE_LIMIT with MIN ≥ MAX",
            lit(1, PL_MAX),
            LegPriceLimit(0),
        ),
        (
            "chain and signer in the same step: the chain first",
            with(|w| {
                w[S3 + 1] = 5;
                w[S3 + 16 + 1] = 0xC0 | 5;
            }),
            HopChainBroken,
        ),
        (
            "signer before the expect",
            with(|w| {
                w[S0_METAS + 3] |= META_SIGNER;
                w[S0_P0 + 3] ^= 1;
            }),
            IllegalSignerMeta,
        ),
        (
            "expect before the PRICE_LIMIT",
            with(|w| {
                w[S0_P0 + 3] ^= 1;
                w[S0_DATA + 48..S0_DATA + 64].copy_from_slice(&0u128.to_le_bytes());
            }),
            LegPatch(0),
        ),
        (
            "step 0 before step 3",
            with(|w| {
                w[S0_P0 + 3] ^= 1;
                w[S3 + 1] = 5;
                w[S3 + 16 + 1] = 0x80 | 5;
            }),
            LegPatch(0),
        ),
        // --- point 7, IMPACT: first all the caps, then all the accounts ---
        (
            "IMPACT with cap 10,000",
            with(|w| put16(w, S0_Q1 + 3, 10_000)),
            ImpactNotAllowed,
        ),
        (
            "IMPACT with cap u16::MAX",
            with(|w| put16(w, S0_Q1 + 3, u16::MAX)),
            ImpactNotAllowed,
        ),
        (
            "IMPACT with in_ix outside the metas",
            with(|w| w[S0_Q1 + 1] = 6),
            LegNotInStep,
        ),
        (
            "IMPACT with out_ix outside the metas",
            with(|w| w[S0_Q1 + 2] = 6),
            LegNotInStep,
        ),
        (
            "IMPACT with out_ix on the venue program (meta 0)",
            with(|w| w[S0_Q1 + 2] = 10),
            LegNotInStep,
        ),
        (
            "IMPACT: the cap of the second before the account of the first",
            b_with(&|b| {
                b.steps[0].preds[1] = Pred::Impact {
                    in_ix: 6,
                    out_ix: 3,
                    cap_bps: 100,
                };
                b.steps[0].pred(Pred::Impact {
                    in_ix: 5,
                    out_ix: 3,
                    cap_bps: 10_000,
                });
            }),
            ImpactNotAllowed,
        ),
        (
            "PRICE_LIMIT before IMPACT",
            with(|w| {
                put16(w, S0_Q1 + 3, 10_000);
                w[S0_DATA + 48..S0_DATA + 64].copy_from_slice(&0u128.to_le_bytes());
            }),
            LegPriceLimit(0),
        ),
        (
            "IMPACT before the chain of the next step",
            with(|w| {
                w[S0_Q1 + 1] = 6;
                w[S3 + 1] = 5;
                w[S3 + 16 + 1] = 0x80 | 5;
            }),
            LegNotInStep,
        ),
        (
            "IMPACT before the fee to the account that pays it",
            with(|w| {
                put16(w, S0_Q1 + 3, 10_000);
                w[22] = 4;
            }),
            ImpactNotAllowed,
        ),
        // --- point 8 ---
        (
            "output fee to the account that pays it",
            with(|w| w[22] = 4),
            FeeAccountInvalid,
        ),
        (
            "input fee to the account that pays it",
            with(|w| {
                w[5] |= F_FEE_ON_INPUT;
                w[22] = 2;
            }),
            FeeAccountInvalid,
        ),
        // --- point 10 ---
        (
            "no boundary destination",
            claims([payer, src, Claim::new(4, 900, i64::MAX).ata_gate(8, 255)]),
            Coverage(0),
        ),
        (
            "no boundary source",
            claims([Claim::new(0, -5_000, 0), Claim::new(2, -1, -1), dst]),
            Coverage(1),
        ),
        (
            "destination without gate",
            claims([payer, src, Claim::new(4, 900, i64::MAX).boundary()]),
            Coverage(2),
        ),
        (
            "source without gate, not on the payer",
            claims([
                Claim::new(0, 0, 0),
                Claim::new(2, -1_000, -1_000).boundary(),
                dst,
            ]),
            Coverage(3),
        ),
        (
            "payer with lo = i64::MIN",
            claims([Claim::new(0, i64::MIN, 0), src, dst]),
            Coverage(4),
        ),
        (
            "lo = i64::MIN is not a spending cap",
            claims([
                Claim::new(0, 0, 0),
                Claim::new(2, i64::MIN, 0).boundary().ata_gate(7, 1),
                dst,
            ]),
            Coverage(1),
        ),
        (
            "the coverage after the fee",
            b_with(&|b| {
                b.claims = std::vec![payer, src];
                b.fee_acct_ix = 4;
            }),
            FeeAccountInvalid,
        ),
    ]
}

#[test]
fn every_static_error_has_its_negative_test() {
    let mut seen = BTreeSet::new();
    for (name, w, want) in static_negatives() {
        let v = parse_n(&w, N).unwrap_or_else(|e| panic!("{name}: the parse returns {e}"));
        assert_eq!(v.check_static(), Err(want), "{name}");
        seen.insert(want.number());
        // `describe` rejects with the same error.
        let d = describe(&w, &vec![[1u8; 32]; N]);
        assert_eq!(d.len(), 1, "{name}");
        assert!(d[0].contains(want.name()), "{name}: {d:?}");
        // And `try_build` returns the same error on the builder that reads the bytes back.
        assert_eq!(SwapBuilder::from_view(&v).try_build(N), Err(want), "{name}");
    }
    let static_errors: BTreeSet<u32> = [
        FeeTooHigh,
        SlackTooHigh,
        RecipientInvalid,
        HopChainBroken,
        IllegalSignerMeta,
        LegPatch(0),
        LegPriceLimit(0),
        ImpactNotAllowed,
        LegNotInStep,
        FeeAccountInvalid,
        Coverage(0),
        Coverage(1),
        Coverage(2),
        Coverage(3),
        Coverage(4),
        LegPatch(3),
    ]
    .iter()
    .map(|e| e.number())
    .collect();
    assert_eq!(seen, static_errors);
}

#[test]
fn a_price_limit_holds_strictly_inside_its_bounds() {
    assert!(price_limit_holds(PL_MIN + 2, PL_MIN, PL_MAX));
    assert!(price_limit_holds(PL_MAX - 2, PL_MIN, PL_MAX));
    assert!(!price_limit_holds(PL_MIN + 1, PL_MIN, PL_MAX));
    assert!(!price_limit_holds(PL_MAX - 1, PL_MIN, PL_MAX));
    // MAX − MIN = 4 is the minimum that admits a value: 3 + 1 < 5 and 5 + 1 < 7.
    assert!(price_limit_holds(5, 3, 7));
    assert!(!price_limit_holds(5, 3, 6));
    assert!(!price_limit_holds(5, 4, 7));
    assert!(!price_limit_holds(0, 0, u128::MAX), "MIN + 1 < 0 never");
    assert!(
        !price_limit_holds(u128::MAX, 0, u128::MAX),
        "v + 1 overflows"
    );
    assert!(!price_limit_holds(3, u128::MAX, 5), "MIN + 1 overflows");
    // In the base wire: inside passes, on the edge does not.
    for (v, ok) in [
        (PL_MIN + 2, true),
        (PL_MAX - 2, true),
        (PL_V, true),
        (PL_MIN, false),
    ] {
        let w = with(|w| w[S0_DATA + 48..S0_DATA + 64].copy_from_slice(&v.to_le_bytes()));
        let view = parse_n(&w, N).unwrap();
        assert_eq!(view.check_static().is_ok(), ok, "{v}");
    }
}

#[test]
fn the_static_pieces_are_callable_one_by_one() {
    // The program calls them in their place: the same outcomes as check_static.
    let w = wire();
    let v = parse_n(&w, N).unwrap();
    let mut prev = None;
    for s in v.steps() {
        assert_eq!(s.check_chain(prev), Ok(()));
        assert_eq!(s.check_signer_metas(), Ok(()));
        assert_eq!(s.check_patch_expects(), Ok(()));
        assert_eq!(v.check_price_limits(&s), Ok(()));
        assert_eq!(s.check_impacts(), Ok(()));
        prev = Some(s.dst_ix);
    }
    // A cap of 9,999 bps passes: the limit is `cap_bps < 10⁴`, strict.
    let w = with(|w| put16(w, S0_Q1 + 3, 9_999));
    let v9 = parse_n(&w, N).unwrap();
    assert_eq!(v9.step(0).unwrap().check_impacts(), Ok(()));
    assert_eq!(v9.check_static(), Ok(()));
    let s3 = v.step(3).unwrap();
    assert_eq!(s3.check_chain(Some(9)), Err(HopChainBroken));
    assert_eq!(s3.check_chain(None), Ok(()), "step 0 has no predecessor");
    assert!(v.claims().all(|c| c.check_recipient().is_ok()));
    assert_eq!(v.static_coverage(), COV_ALWAYS);
    assert_eq!(v.fee_of(1_000_000), 3_000);
    assert_eq!(v.fee_of(u64::MAX), (u64::MAX as u128 * 30 / 10_000) as u64);
}

#[test]
fn step_i_skips_without_building() {
    let w = wire();
    let v = parse_n(&w, N).unwrap();
    let all: Vec<Step<'_>> = v.steps().collect();
    for (i, s) in all.iter().enumerate() {
        assert_eq!(v.step(i as u8).as_ref(), Some(s));
    }
    assert!(v.step(4).is_none());
    assert!(v.step(255).is_none());
    let mut it = v.steps();
    assert_eq!(it.nth(1).map(|s| s.index), Some(1));
    assert_eq!(it.next().map(|s| s.index), Some(2));
}

// ---------------------------------------------------------------------------
// The builder: nothing is truncated silently
// ---------------------------------------------------------------------------

#[test]
fn try_build_rejects_what_the_wire_cannot_say() {
    let ok = base();
    assert!(ok.try_build(N).is_ok());
    let bad = |f: &dyn Fn(&mut SwapBuilder)| {
        let mut b = base();
        f(&mut b);
        b
    };
    // A meta at account 64: on the wire it would be the payer (64 & 0x3F = 0),
    // writable, passed to the venue in place of account 64.
    let m64 = bad(&|b| b.steps[3].metas.push(AcctMeta::new(64, true, false)));
    for n in [N, 65, 200] {
        assert_eq!(m64.try_build(n), Err(AccountIndexOutOfRange), "n = {n}");
    }
    let truncated = m64.encode_unchecked();
    let v = parse_n(&truncated, 65).unwrap();
    assert_eq!(
        v.step(3).unwrap().meta(3),
        Some(AcctMeta::new(0, true, false))
    );
    // The venue program at 70, a builtin meta at 65, a slot 130.
    assert_eq!(
        bad(&|b| b.steps[0].metas[0] = AcctMeta::new(70, false, false)).try_build(N),
        Err(AccountIndexOutOfRange)
    );
    assert_eq!(
        bad(&|b| b.steps[1].metas[0] = AcctMeta::new(65, false, false)).try_build(N),
        Err(AccountIndexOutOfRange)
    );
    let slot130 = bad(&|b| b.steps[0].kind = StepKind::Venue { slot: 130 });
    assert_eq!(slot130.try_build(N), Err(MalformedWire));
    let w = slot130.encode_unchecked();
    assert_eq!(
        parse_n(&w, N).unwrap().step(0).unwrap().kind,
        StepKind::Venue { slot: 2 },
        "encode_unchecked truncates: this is why try_build rejects first"
    );
    assert_eq!(StepKind::Venue { slot: 127 }.to_byte(), Some(127));
    assert_eq!(StepKind::Venue { slot: 128 }.to_byte(), None);
    // The counts that the header byte cannot say.
    let many = |n: usize| {
        bad(&|b| {
            let s = b.steps[3].clone();
            b.steps = std::vec![s; n];
        })
    };
    assert_eq!(many(0).try_build(N), Err(MalformedWire));
    assert_eq!(many(33).try_build(N), Err(MalformedWire));
    assert_eq!(many(257).try_build(N), Err(MalformedWire), "257 & 0xFF = 1");
    assert_eq!(
        bad(&|b| b.claims = std::vec![Claim::new(0, 0, 0); 17]).try_build(N),
        Err(MalformedWire)
    );
    assert_eq!(
        bad(&|b| b.lits = std::vec![[0; 32]; 17]).try_build(N),
        Err(MalformedWire)
    );
    assert_eq!(
        bad(&|b| b.steps[3].metas = std::vec![AcctMeta::new(3, true, false); 65]).try_build(N),
        Err(MalformedWire)
    );
    assert_eq!(
        bad(&|b| b.steps[3].data = std::vec![0; MAX_STEP_DATA + 1]).try_build(N),
        Err(MalformedWire)
    );
    assert_eq!(
        bad(&|b| b.steps[0].patches = std::vec![Patch::running_in(8, 0); 256]).try_build(N),
        Err(MalformedWire)
    );
    // Flags and fields that do not go together.
    assert_eq!(
        bad(&|b| b.claims[1].ata = None).try_build(N),
        Err(MalformedWire)
    );
    assert_eq!(
        bad(&|b| b.claims[0].cflags |= CF_RECIPIENT).try_build(N),
        Err(MalformedWire)
    );
    // The form of `hi` is not declared: it is in the bytes, and a builder that
    // carries it in its flags says something that `[lo, hi]` does not say.
    for f in [CF_HI_MAX, CF_HI_ZERO, CF_HI_EQ_LO] {
        assert_eq!(
            bad(&|b| b.claims[0].cflags |= f).try_build(N),
            Err(MalformedWire),
            "{f:#04x}"
        );
    }
    // And the fee tail is not written without its flag.
    assert_eq!(
        bad(&|b| {
            b.no_fee();
            b.fee_bps = 30;
        })
        .try_build(N),
        Err(MalformedWire)
    );
    assert_eq!(
        bad(&|b| {
            b.no_fee();
            b.fee_acct_ix = 9;
        })
        .try_build(N),
        Err(MalformedWire)
    );
    assert_eq!(
        bad(&|b| b.steps[0].patches[2].value = None).try_build(N),
        Err(MalformedWire)
    );
    assert_eq!(
        bad(&|b| b.steps[0].patches[0].value = Some(1)).try_build(N),
        Err(MalformedWire)
    );
    // Point 1 and the static checks go through try_build.
    assert_eq!(
        bad(&|b| b.steps[0].patches[0].expect ^= 1).try_build(N),
        Err(LegPatch(0))
    );
    assert_eq!(
        bad(&|b| b.claims[0].acct_ix = 64).try_build(200),
        Err(AccountIndexOutOfRange)
    );
}

/// **The hybrid claim stays expressible**: "spend between
/// 1 and 10 SOL" is a `hi` that none of the three implicit forms says, and the
/// wire writes it out in full, paying its eight bytes. The router does not
/// build it today; the wire must be able to say it all the same, or the form
/// would be lost until a new tag.
#[test]
fn a_hybrid_claim_still_fits_the_wire() {
    const SOL: i64 = 1_000_000_000;
    let mut b = base();
    // On the payer: it spends between 1 and 10 SOL, that is `[-10 SOL, -1 SOL]`.
    b.claims[0] = Claim::new(0, -10 * SOL, -SOL).boundary();
    let w = b.try_build(N).expect("a free cap is a valid wire");
    let v = parse_n(&w, N).unwrap();
    let c = v.claims().next().unwrap();
    assert_eq!((c.lo, c.hi), (-10 * SOL, -SOL));
    assert_eq!(c.byte_len(), 18, "10 fixed plus the eight of `hi`");
    assert_eq!(w[C0 + 1] & CF_HI_MASK, CF_HI_EXPLICIT);
    assert_eq!(w[C0 + 10..C0 + 18], (-SOL).to_le_bytes());
    assert_eq!(SwapBuilder::from_view(&v), b);
    // And `describe` says it as before: the form is in the bytes, not in the meaning.
    let d = describe(&w, &vec![[1u8; 32]; N]);
    assert!(
        d.iter()
            .any(|s| s.contains("spends at least 1") && s.contains("and at most 10")),
        "{d:?}"
    );
}

#[test]
fn a_patch_takes_its_expect_from_the_data() {
    let data: Vec<u8> = (0..32u8).collect();
    let cur = u64::from_le_bytes(data[8..16].try_into().unwrap());
    assert_eq!(Patch::running_in(8, 0).expect_from(&data).expect, cur);
    let x = Patch::hop_min_out(8, 0).xor(0xFF00).expect_from(&data);
    assert_eq!(x.expect, cur ^ 0xFF00);
    assert!(x.expect_holds(&data));
    // Outside the data it stays as it is: the parse will reject it.
    assert_eq!(Patch::running_in(30, 7).expect_from(&data).expect, 7);
    let mut s = StepSpec::venue(0, 2, 3, 9, &[meta(2, W, false), meta(3, W, false)], &data);
    s.patch_from_data(Patch::constant(16, 0, 5).xor(3));
    assert!(s.patches[0].expect_holds(&s.data));
}

// ---------------------------------------------------------------------------
// Proptest
// ---------------------------------------------------------------------------

/// 100,000 cases each; `PROPTEST_CASES` changes them.
fn cfg() -> ProptestConfig {
    let cases = std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(100_000);
    ProptestConfig {
        cases,
        failure_persistence: None,
        ..ProptestConfig::default()
    }
}

/// Bytes that often pass the header: pure noise dies at the first byte.
fn noisy_wire() -> impl Strategy<Value = Vec<u8>> {
    (
        any::<bool>(),
        proptest::collection::vec(any::<u8>(), 0..400),
    )
        .prop_map(|(head, mut v)| {
            if head && v.len() >= 2 {
                v[0] = TAG_SWAP;
                v[1] = 1;
                if v.len() > 9 {
                    v[9] = 0;
                }
                if v.len() > 5 {
                    v[5] &= !F_RESERVED;
                }
            }
            v
        })
}

#[derive(Debug, Clone)]
enum Mutation {
    Flip(usize, u8),
    Set(usize, u8),
    Insert(usize, u8),
    Remove(usize),
    Truncate(usize),
}

fn mutation() -> impl Strategy<Value = Mutation> {
    prop_oneof![
        4 => (any::<usize>(), 1..=255u8).prop_map(|(i, x)| Mutation::Flip(i, x)),
        3 => (any::<usize>(), any::<u8>()).prop_map(|(i, x)| Mutation::Set(i, x)),
        1 => (any::<usize>(), any::<u8>()).prop_map(|(i, x)| Mutation::Insert(i, x)),
        1 => any::<usize>().prop_map(Mutation::Remove),
        1 => any::<usize>().prop_map(Mutation::Truncate),
    ]
}

fn mutate(w: &mut Vec<u8>, m: &Mutation) {
    let n = w.len().max(1);
    match *m {
        Mutation::Flip(i, x) => {
            if let Some(b) = w.get_mut(i % n) {
                *b ^= x;
            }
        }
        Mutation::Set(i, x) => {
            if let Some(b) = w.get_mut(i % n) {
                *b = x;
            }
        }
        Mutation::Insert(i, x) => w.insert(i % (w.len() + 1), x),
        Mutation::Remove(i) => {
            if !w.is_empty() {
                w.remove(i % n);
            }
        }
        Mutation::Truncate(i) => w.truncate(i % n),
    }
}

/// An accepted wire re-encodes identically: re-encoding is the identity on
/// the bytes, because the builder read back keeps every byte the parser
/// accepts. It does not mean that two different wires cannot say the same
/// route: a non-canonical Amt32 word, a `PS_XOR` with mask 0 or the tail of a
/// literal read only by a `PRICE_LIMIT` allow it (see `hi_form`).
fn reencodes(v: &SwapView<'_>) {
    assert_eq!(SwapBuilder::from_view(v).encode_unchecked(), v.bytes());
}

fn keys(n: usize) -> Vec<[u8; 32]> {
    (0..n).map(|i| [i as u8; 32]).collect()
}

proptest! {
    #![proptest_config(cfg())]

    #[test]
    fn parse_is_total_on_noise(w in noisy_wire(), n in 0usize..80) {
        if let Ok(v) = SwapView::parse(&w, n) {
            walk(&v);
            reencodes(&v);
        }
    }

    #[test]
    fn parse_is_total_on_mutations_of_good_wires(
        entropy in proptest::collection::vec(any::<u8>(), 0..600),
        muts in proptest::collection::vec(mutation(), 1..4),
        n in 0usize..80,
    ) {
        let mut w = SwapBuilder::from_entropy(&entropy).build();
        for m in &muts {
            mutate(&mut w, m);
        }
        if let Ok(v) = SwapView::parse(&w, n) {
            walk(&v);
            reencodes(&v);
        }
    }

    #[test]
    fn encoder_and_parser_round_trip(entropy in proptest::collection::vec(any::<u8>(), 0..800)) {
        let b = SwapBuilder::from_entropy(&entropy);
        let w = b.try_build(MAX_ACCOUNTS).expect("from_entropy builds valid wires");
        prop_assert_eq!(w.len(), b.byte_len());
        let v = SwapView::parse(&w, 64).unwrap();
        prop_assert_eq!(v.check_static(), Ok(()));
        walk(&v);
        let back = SwapBuilder::from_view(&v);
        prop_assert_eq!(&back, &b);
        prop_assert_eq!(back.build(), w);
    }

    /// The bitmap overlap check of the parse is the pairwise one of §4.5 and
    /// §4.6: patch against patch, PRICE_LIMIT against patch.
    #[test]
    fn the_linear_overlap_check_is_the_pairwise_one(
        d in 16usize..200,
        offs in proptest::collection::vec(any::<u16>(), 0..24),
        pl in any::<u16>(),
    ) {
        let offs: Vec<u16> = offs.iter().map(|o| o % (d as u16 - 7)).collect();
        let pl = pl % (d as u16 - 15);
        let mut b = SwapBuilder::new(1, 1);
        b.lit([0; 32]);
        let s = b.venue_step(0, 2, 3, 9, &[meta(2, W, false), meta(3, W, false)], &vec![0; d]);
        for &o in &offs {
            s.patch(Patch::running_in(o, 0));
        }
        s.pred(Pred::PriceLimit { off: pl, lo_lit: 0, hi_lit: 0 });
        let w = b.encode_unchecked();
        let pairwise = offs.iter().enumerate().any(|(i, &a)| {
            offs[..i].iter().any(|&c| spans_overlap(a as usize, 8, c as usize, 8))
        }) || offs.iter().any(|&a| spans_overlap(a as usize, 8, pl as usize, 16));
        let got = SwapView::parse(&w, 64).map(|_| ());
        prop_assert_eq!(got, if pairwise { Err(MalformedWire) } else { Ok(()) });
    }

    #[test]
    fn describe_is_total(
        entropy in proptest::collection::vec(any::<u8>(), 0..400),
        noise in noisy_wire(),
        muts in proptest::collection::vec(mutation(), 0..3),
        n in 0usize..80,
        use_noise in any::<bool>(),
    ) {
        let mut w = if use_noise { noise } else { SwapBuilder::from_entropy(&entropy).build() };
        for m in &muts {
            mutate(&mut w, m);
        }
        let out = describe(&w, &keys(n));
        prop_assert!(!out.is_empty());
        if SwapView::parse(&w, n).is_err() {
            prop_assert_eq!(out.len(), 1);
        }
    }
}

#[test]
fn from_entropy_covers_every_shape() {
    // Over a few thousand seeds the encoder produces every shape: builtins of
    // both kinds, all the patch sources with and without XOR, the three
    // predicates, the four claim flags, the fee on both sides.
    let mut seen = BTreeSet::new();
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    for _ in 0..3000 {
        let e: Vec<u8> = (0..600)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 7;
                x ^= x << 17;
                x as u8
            })
            .collect();
        let w = SwapBuilder::from_entropy(&e).build();
        let v = SwapView::parse(&w, 64).unwrap();
        if v.fee_present() {
            seen.insert(if v.fee_on_input() {
                "fee in"
            } else {
                "fee out"
            });
        }
        for c in v.claims() {
            for (f, name) in [
                (CF_FRESH, "fresh"),
                (CF_ATA_GATE, "ata"),
                (CF_BOUNDARY, "boundary"),
                (CF_RECIPIENT, "recipient"),
            ] {
                if c.cflags & f != 0 {
                    seen.insert(name);
                }
            }
        }
        for s in v.steps() {
            match s.kind {
                StepKind::Builtin(BuiltinKind::UnwrapWsol) => seen.insert("unwrap"),
                StepKind::Builtin(BuiltinKind::WrapSol) => seen.insert("wrap"),
                StepKind::Venue { .. } => seen.insert("venue"),
            };
            for p in s.patches() {
                seen.insert(match (p.source, p.xor_mask.is_some()) {
                    (PatchSource::RunningIn, false) => "running",
                    (PatchSource::RunningIn, true) => "running xor",
                    (PatchSource::HopMinOut, false) => "minout",
                    (PatchSource::HopMinOut, true) => "minout xor",
                    (PatchSource::Const, false) => "const",
                    (PatchSource::Const, true) => "const xor",
                });
            }
            for p in s.preds() {
                seen.insert(match p {
                    Pred::PriceLimit { .. } => "price",
                    Pred::Impact { .. } => "impact",
                    Pred::DataChanged { .. } => "data",
                    Pred::Jit(_) => "jit",
                });
            }
            if s.data.len() == MAX_STEP_DATA {
                seen.insert("D 4096");
            }
        }
        if v.n_steps() as usize == MAX_STEPS {
            seen.insert("32 step");
        }
    }
    let want = [
        "fee in",
        "fee out",
        "fresh",
        "ata",
        "boundary",
        "recipient",
        "unwrap",
        "wrap",
        "venue",
        "running",
        "running xor",
        "minout",
        "minout xor",
        "const",
        "const xor",
        "price",
        "impact",
        "data",
    ];
    for w in want {
        assert!(seen.contains(w), "missing {w}: {seen:?}");
    }
}

/// **The cycle** (SPEC §7 point 5): when the two ends are the same
/// account, the boundary claim on that account gives `DST_FLOOR` and
/// `SRC_CAP` together — and the two `*_ATA` with the gate or on the payer — if
/// at least one atom of the seed returns; otherwise neither. The routes that
/// are not cycles do not change.
#[test]
fn a_cycle_box_gives_both_ends_only_if_it_returns_an_atom_of_the_seed() {
    const SEED: u64 = 1_000_000;
    // Without a claim on the payer its default box `[0, 0]` already gives
    // `PAYER_LAM`: it is the base of every row below.
    let base = COV_DEADLINE | COV_PAYER_LAM;
    let both = base | COV_DST_FLOOR | COV_SRC_CAP | COV_DST_ATA | COV_SRC_ATA;
    let gated = |lo: i64| Claim::new(3, lo, i64::MAX).boundary().ata_gate(4, 255);
    let cov = |c: Claim| claims_coverage([c], 3, 3, SEED);
    // The net negative, positive, at the limit: `lo + seed ≥ 1`.
    for lo in [-(SEED as i64) + 1, -1, 0, 1, 500_000] {
        assert_eq!(cov(gated(lo)), both, "lo {lo}");
    }
    // A cycle that may return nothing: nothing.
    for lo in [-(SEED as i64), -(SEED as i64) - 1, i64::MIN] {
        assert_eq!(cov(gated(lo)), base, "lo {lo}");
    }
    // Without gate, the two floors but not the two `*_ATA`; on the payer yes.
    assert_eq!(
        cov(Claim::new(3, -1, i64::MAX).boundary()),
        base | COV_DST_FLOOR | COV_SRC_CAP
    );
    assert_eq!(
        claims_coverage([Claim::new(0, -1, i64::MAX).boundary()], 0, 0, SEED),
        both
    );
    // Without BOUNDARY it is not a boundary.
    assert_eq!(cov(Claim::new(3, 1, i64::MAX).ata_gate(4, 255)), base);
    // On the wrong account it gives nothing.
    assert_eq!(claims_coverage([gated(1)], 5, 5, SEED), base);
    // A seed above `i64::MAX`: every `lo > i64::MIN` returns an atom.
    assert_eq!(claims_coverage([gated(i64::MIN + 1)], 3, 3, u64::MAX), both);
    assert!(cycle_returns(i64::MIN + 1, u64::MAX));
    assert!(!cycle_returns(i64::MIN, u64::MAX));
    // A route that is not a cycle: the usual rule, two claims.
    let src = Claim::new(3, -(SEED as i64), -(SEED as i64))
        .boundary()
        .ata_gate(4, 255);
    let dst = Claim::new(5, 1, i64::MAX).boundary().ata_gate(6, 255);
    assert_eq!(claims_coverage([src, dst], 3, 5, SEED), both);
    assert_eq!(
        claims_coverage([gated(-1)], 3, 5, SEED),
        base | COV_SRC_CAP | COV_SRC_ATA
    );
}

// ---------------------------------------------------------------------------
// JIT groups (SPEC §4.6.1)
// ---------------------------------------------------------------------------

fn jit_spec(max_legs: u8) -> JitSpec {
    let mut j = JitSpec {
        kernel: JIT_KERNEL_CP,
        max_legs,
        fee_in_ppm: 2_500,
        fee_out_ppm: 0,
        terms: [0; JIT_TERMS * JIT_TERM_BYTES],
    };
    j.set_term(0, 5, false, 64);
    j.set_term(1, 6, true, 192);
    j.set_term(4, 13, false, 64);
    j
}

/// Source 2 to recipient 4, `n` candidates on venues 10 and 3, each
/// reading the vaults 5 and 13 and the state 6.
fn jit_route(n: usize, ops_ver: u8) -> SwapBuilder {
    let mut b = SwapBuilder::new(1_000, 1_800_000_000);
    b.ops_ver = ops_ver;
    b.claim(Claim::new(2, -1_000, -1_000).boundary().ata_gate(7, 254));
    b.claim(Claim::new(4, 900, i64::MAX).boundary().ata_gate(8, 255));
    for k in 0..n {
        b.venue_step(
            k as u8,
            2,
            4,
            10,
            &[
                meta(2, W, false),
                meta(4, W, false),
                meta(5, W, false),
                meta(6, W, false),
                meta(13, W, false),
                meta(0, W, true),
            ],
            &[k as u8; 8],
        )
        .rate(amt32::encode_floor(900), amt32::encode_ceil(1_000).unwrap())
        .pred(Pred::Jit(jit_spec(2)));
    }
    b
}

#[test]
fn a_jit_group_reads_back_and_passes_the_static_checks() {
    let w = jit_route(4, OPS_VER_JIT).try_build(N).unwrap();
    let v = SwapView::parse(&w, N).unwrap();
    assert_eq!(v.check_static(), Ok(()));
    let steps: Vec<_> = v.steps().collect();
    assert_eq!(steps.len(), 4);
    for s in &steps {
        let j = s.jit().unwrap();
        assert_eq!(j, jit_spec(2));
        let terms: Vec<_> = j.terms().collect();
        assert_eq!(
            terms,
            vec![
                JitTerm {
                    slot: 0,
                    signed: false,
                    out_side: false,
                    acct_ix: 5,
                    neg: false,
                    off: 64
                },
                JitTerm {
                    slot: 1,
                    signed: false,
                    out_side: false,
                    acct_ix: 6,
                    neg: true,
                    off: 192
                },
                JitTerm {
                    slot: 4,
                    signed: false,
                    out_side: true,
                    acct_ix: 13,
                    neg: false,
                    off: 64
                },
            ]
        );
    }
    assert_eq!(pred_bytes(OP_JIT), Some(35));
    assert_eq!(Pred::Jit(jit_spec(1)).byte_len(), 35);
    // The four candidates link as one group.
    let mut prev = None;
    for s in &steps {
        prev = Some(s.check_link(prev).unwrap());
    }
    assert_eq!(prev.unwrap().members, 4);
    reencodes(&v);
}

#[test]
fn a_jit_group_breaks_where_its_rules_do() {
    // Generation 2: refused in a wire of generation 1.
    let w = jit_route(2, OPS_VER_BASE).encode_unchecked();
    assert_eq!(SwapView::parse(&w, N).err(), Some(MalformedWire));
    // A fifth candidate on the same legs.
    let w = jit_route(5, OPS_VER_JIT).encode_unchecked();
    assert_eq!(
        SwapView::parse(&w, N).unwrap().check_static(),
        Err(MalformedWire)
    );
    // Candidates at different rates.
    let mut b = jit_route(2, OPS_VER_JIT);
    b.steps[1].rate(amt32::encode_floor(899), amt32::encode_ceil(1_000).unwrap());
    let w = b.encode_unchecked();
    assert_eq!(
        SwapView::parse(&w, N).unwrap().check_static(),
        Err(MalformedWire)
    );
    // A term on an account the candidate's venue is not given.
    let mut b = jit_route(2, OPS_VER_JIT);
    let mut j = jit_spec(2);
    j.set_term(2, 9, false, 0);
    b.steps[1].preds = vec![Pred::Jit(j)];
    let w = b.encode_unchecked();
    assert_eq!(
        SwapView::parse(&w, N).unwrap().check_static(),
        Err(LegNotInStep)
    );
    // Bodies the parse refuses.
    for (why, f) in [
        (
            "max_legs 0",
            (|j: &mut JitSpec| j.max_legs = 0) as fn(&mut JitSpec),
        ),
        ("max_legs 5", |j| j.max_legs = 5),
        ("kernel 2", |j| j.kernel = 2),
        ("a fee of the whole", |j| j.fee_in_ppm = JIT_PPM),
        ("no output term", |j| j.terms[12..].fill(0)),
    ] {
        let mut b = jit_route(2, OPS_VER_JIT);
        let mut j = jit_spec(2);
        f(&mut j);
        b.steps[0].preds = vec![Pred::Jit(j)];
        let w = b.encode_unchecked();
        assert_eq!(SwapView::parse(&w, N).err(), Some(MalformedWire), "{why}");
    }
    let mut b = jit_route(2, OPS_VER_JIT);
    let mut j = jit_spec(2);
    j.terms[0] |= JIT_TERM_RESERVED;
    b.steps[0].preds = vec![Pred::Jit(j)];
    assert_eq!(
        SwapView::parse(&b.encode_unchecked(), N).err(),
        Some(ReservedNotZero)
    );
    // Two JIT predicates on one step.
    let mut b = jit_route(2, OPS_VER_JIT);
    b.steps[0].preds.push(Pred::Jit(jit_spec(2)));
    assert_eq!(
        SwapView::parse(&b.encode_unchecked(), N).err(),
        Some(MalformedWire)
    );
    // A candidate after an ordinary step on the same legs does not chain.
    let mut b = jit_route(2, OPS_VER_JIT);
    b.steps[0].preds.clear();
    let w = b.encode_unchecked();
    assert_eq!(
        SwapView::parse(&w, N).unwrap().check_static(),
        Err(HopChainBroken)
    );
}

#[test]
fn a_patch_divides_a_running_amount_down_and_a_floor_up() {
    let mut b = jit_route(2, OPS_VER_BASE);
    for s in &mut b.steps {
        s.preds.clear();
        s.patches = vec![Patch::running_in(0, u64::from_le_bytes([s.data[0]; 8])).div(1_000)];
    }
    b.steps.truncate(1);
    let w = b.try_build(N).unwrap();
    let v = SwapView::parse(&w, N).unwrap();
    let p = v.steps().next().unwrap().patches().next().unwrap();
    assert_eq!(p.div, Some(1_000));
    assert_eq!(p.byte_len(), 19);
    assert_eq!(p.scaled(2_999), 2);
    let floor = Patch::hop_min_out(0, 0).div(1_000);
    assert_eq!(floor.scaled(2_001), 3);
    assert_eq!(floor.scaled(2_000), 2);
    assert_eq!(Patch::running_in(0, 0).scaled(7), 7);
    reencodes(&v);
    // A divisor of nothing, or on a constant, is refused.
    let mut zero = b.clone();
    zero.steps[0].patches[0].div = Some(0);
    assert_eq!(zero.try_build(N).err(), Some(MalformedWire));
    assert_eq!(
        SwapView::parse(&zero.encode_unchecked(), N).err(),
        Some(MalformedWire)
    );
    let mut on_const = b.clone();
    on_const.steps[0].patches[0] = Patch::constant(0, 0, 5).div(10);
    assert_eq!(
        SwapView::parse(&on_const.encode_unchecked(), N).err(),
        Some(MalformedWire)
    );
    // Bits 6-7 stay reserved.
    let s = v.steps().next().unwrap();
    let at = s.offset + STEP_BASE_LEN + s.metas.len();
    let mut w = w.clone();
    assert_eq!(w[at], PS_DIV);
    w[at] |= 0x40;
    assert_eq!(SwapView::parse(&w, N).err(), Some(ReservedNotZero));
}

/// **Kernel 3's walk form reads back and breaks where its rules do**: a
/// tick's net read in terms five and seven, the turns' literals in term
/// six, the second tick none or both of its halves.
#[test]
fn a_walk_across_ticks_reads_back_and_breaks_where_its_rules_do() {
    let walk = |second: Option<((u8, u16), u8)>| {
        let mut j = JitSpec {
            kernel: JIT_KERNEL_CL,
            max_legs: 2,
            fee_in_ppm: 400,
            fee_out_ppm: 0,
            terms: [0; JIT_TERMS * JIT_TERM_BYTES],
        };
        j.set_cl((6, 65), (6, 137), 0, true);
        let mut ticks = vec![((5, 13), 1)];
        ticks.extend(second);
        j.set_cl_walk(&ticks);
        j
    };
    let route = |j: JitSpec| {
        let mut b = jit_route(2, OPS_VER_JIT);
        b.lit([1; 32]);
        b.lit([2; 32]);
        b.lit([3; 32]);
        for s in &mut b.steps {
            s.preds = vec![Pred::Jit(j)];
        }
        b
    };
    for second in [None, Some(((13, 200), 2))] {
        let j = walk(second);
        let w = route(j).try_build(N).unwrap();
        let v = SwapView::parse(&w, N).unwrap();
        let read = v.steps().next().unwrap().jit().unwrap();
        let ticks: Vec<_> = read
            .cl_walk()
            .map(|(t, lit)| (t.acct_ix, t.off, lit))
            .collect();
        let mut want = vec![(5, 13, 1)];
        want.extend(second.map(|((a, o), l)| (a, o, l)));
        assert_eq!(ticks, want);
        assert_eq!(read.cl_position(), None);
    }
    // A literal past the instruction's, a second tick with no read, a
    // read with a reserved bit: refused.
    let mut j = walk(None);
    j.terms[6 * JIT_TERM_BYTES] = 9;
    assert_eq!(route(j).try_build(N), Err(MalformedWire));
    let mut j = walk(None);
    j.terms[6 * JIT_TERM_BYTES + 1] = 2;
    assert_eq!(route(j).try_build(N), Err(MalformedWire));
    let mut j = walk(Some(((13, 200), 2)));
    j.terms[7 * JIT_TERM_BYTES] |= JIT_TERM_NEG;
    assert_eq!(route(j).try_build(N), Err(MalformedWire));
    // A mode past the walk: refused.
    let mut j = walk(None);
    j.terms[4 * JIT_TERM_BYTES + 2] = 3;
    assert_eq!(route(j).try_build(N), Err(MalformedWire));
}
