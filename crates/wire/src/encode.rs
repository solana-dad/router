//! The wire encoder (feature `alloc`): the router builds a route with
//! [`SwapBuilder`], and every wire that [`SwapBuilder::build`] emits passes the
//! parse and the static checks (a `debug_assert` verifies it, and the tests and
//! the fuzz prove it).
//!
//! The builder does not validate while it is filled: it holds the fields as the
//! user gives them, even those the wire cannot express (an index 64, a slot 130),
//! and there is ONE validation, that of the parser and of the static checks —
//! [`SwapBuilder::try_build`] calls it and returns its error. Two
//! validators would be two truths. What the builder adds is only the
//! check that the bytes say EXACTLY what it holds: nothing is
//! truncated silently.

use alloc::vec::Vec;

use crate::amt32;
use crate::budget;
use crate::consts::*;
use crate::error::SwapError;
use crate::wire::{
    claims_coverage, AcctMeta, BuiltinKind, Claim, Patch, PatchSource, Pred, Step, StepKind,
    SwapView,
};

impl Claim {
    /// A bare claim on `acct_ix`, box `[lo, hi]`, no flags.
    pub const fn new(acct_ix: u8, lo: i64, hi: i64) -> Claim {
        Claim {
            acct_ix,
            cflags: 0,
            lo,
            hi,
            ata: None,
            owner_lit_ix: None,
        }
    }
    /// `FRESH`: the account must be empty beforehand.
    pub const fn fresh(mut self) -> Claim {
        self.cflags |= CF_FRESH;
        self
    }
    /// `BOUNDARY`: the claim enters the coverage.
    pub const fn boundary(mut self) -> Claim {
        self.cflags |= CF_BOUNDARY;
        self
    }
    /// `ATA_GATE`: the account is the canonical ATA of the mint at index `mint_ix`.
    pub const fn ata_gate(mut self, mint_ix: u8, bump: u8) -> Claim {
        self.cflags |= CF_ATA_GATE;
        self.ata = Some((mint_ix, bump));
        self
    }
    /// `RECIPIENT`: a third-party token account, owned by the wallet in the literal.
    pub const fn recipient(mut self, owner_lit_ix: u8) -> Claim {
        self.cflags |= CF_RECIPIENT;
        self.owner_lit_ix = Some(owner_lit_ix);
        self
    }

    /// The bytes this claim takes once encoded.
    pub const fn byte_len_encoded(&self) -> usize {
        budget::claim_bytes(self.wire_cflags())
    }

    pub fn encode_into(&self, out: &mut Vec<u8>) {
        let cflags = self.wire_cflags();
        out.push(self.acct_ix);
        out.push(cflags);
        out.extend_from_slice(&self.lo.to_le_bytes());
        // `hi` in full only if no form expresses it.
        if cflags & CF_HI_MASK == CF_HI_EXPLICIT {
            out.extend_from_slice(&self.hi.to_le_bytes());
        }
        if let Some((mint_ix, bump)) = self.ata {
            out.push(mint_ix);
            out.push(bump);
        }
        if let Some(o) = self.owner_lit_ix {
            out.push(o);
        }
    }
}

impl Patch {
    /// A patch without XOR; `value` only for `Const`.
    pub const fn new(source: PatchSource, off: u16, expect: u64) -> Patch {
        Patch {
            source,
            xor_mask: None,
            off,
            expect,
            value: match source {
                PatchSource::Const => Some(0),
                _ => None,
            },
            div: None,
        }
    }
    pub const fn running_in(off: u16, expect: u64) -> Patch {
        Patch::new(PatchSource::RunningIn, off, expect)
    }
    pub const fn hop_min_out(off: u16, expect: u64) -> Patch {
        Patch::new(PatchSource::HopMinOut, off, expect)
    }
    pub const fn constant(off: u16, expect: u64, value: u64) -> Patch {
        Patch {
            value: Some(value),
            ..Patch::new(PatchSource::Const, off, expect)
        }
    }
    pub const fn xor(mut self, mask: u64) -> Patch {
        self.xor_mask = Some(mask);
        self
    }
    /// [`PS_DIV`]: the value written is the source's over `divisor` (a
    /// venue that counts in lots of `divisor` atoms).
    pub const fn div(mut self, divisor: u64) -> Patch {
        self.div = Some(divisor);
        self
    }
    /// The `expect` taken from the venue's data: what the program will find
    /// at `off` (with XOR, after the mask). It must be called after
    /// [`xor`](Self::xor). If `off + 8` falls outside `data` the `expect` stays as
    /// it is and the parse will reject the patch (`MalformedWire`).
    pub fn expect_from(mut self, data: &[u8]) -> Patch {
        if let Some(b) = data.get(self.off as usize..self.off as usize + PATCH_SPAN) {
            let mut cur = [0u8; PATCH_SPAN];
            cur.copy_from_slice(b);
            let cur = u64::from_le_bytes(cur);
            self.expect = match self.xor_mask {
                Some(m) => cur ^ m,
                None => cur,
            };
        }
        self
    }

    pub fn encode_into(&self, out: &mut Vec<u8>) {
        out.push(self.src_enc());
        out.extend_from_slice(&self.off.to_le_bytes());
        out.extend_from_slice(&self.expect.to_le_bytes());
        if let Some(m) = self.xor_mask {
            out.extend_from_slice(&m.to_le_bytes());
        }
        if self.source == PatchSource::Const {
            out.extend_from_slice(&self.value.unwrap_or(0).to_le_bytes());
        }
        if let Some(d) = self.div {
            out.extend_from_slice(&d.to_le_bytes());
        }
    }
}

impl Pred {
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        out.push(self.op());
        match *self {
            Pred::PriceLimit {
                off,
                lo_lit,
                hi_lit,
            } => {
                out.extend_from_slice(&off.to_le_bytes());
                out.push(lo_lit);
                out.push(hi_lit);
            }
            Pred::Impact {
                in_ix,
                out_ix,
                cap_bps,
            } => {
                out.push(in_ix);
                out.push(out_ix);
                out.extend_from_slice(&cap_bps.to_le_bytes());
            }
            Pred::DataChanged { acct_ix, off, len } => {
                out.push(acct_ix);
                out.extend_from_slice(&off.to_le_bytes());
                out.extend_from_slice(&len.to_le_bytes());
            }
            Pred::Jit(j) => {
                out.push(j.kernel);
                out.push(j.max_legs);
                out.extend_from_slice(&j.fee_in_ppm.to_le_bytes());
                out.extend_from_slice(&j.fee_out_ppm.to_le_bytes());
                out.extend_from_slice(&j.terms);
            }
        }
    }
}

/// A step to build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StepSpec {
    pub kind: StepKind,
    pub src_ix: u8,
    pub dst_ix: u8,
    /// The metas; for a venue the first is the program (no privileges), for
    /// a builtin the programs of the table in §4.8.
    pub metas: Vec<AcctMeta>,
    pub rate_num_raw: u32,
    pub rate_den_raw: u32,
    pub patches: Vec<Patch>,
    pub preds: Vec<Pred>,
    pub data: Vec<u8>,
}

impl StepSpec {
    /// A venue step: meta 0 is `program_ix` (no privileges), then the
    /// accounts of the CPI in order. Rate 1/1 until one is given with
    /// [`rate`](Self::rate).
    pub fn venue(
        slot: u8,
        src_ix: u8,
        dst_ix: u8,
        program_ix: u8,
        cpi_metas: &[AcctMeta],
        data: &[u8],
    ) -> StepSpec {
        let mut metas = Vec::with_capacity(cpi_metas.len() + 1);
        metas.push(AcctMeta::new(program_ix, false, false));
        metas.extend_from_slice(cpi_metas);
        StepSpec {
            kind: StepKind::Venue { slot },
            src_ix,
            dst_ix,
            metas,
            rate_num_raw: amt32::ONE,
            rate_den_raw: amt32::ONE,
            patches: Vec::new(),
            preds: Vec::new(),
            data: data.to_vec(),
        }
    }

    /// A builtin step; `meta_ixs` are the indexes of the accounts of the table
    /// (`UNWRAP_WSOL`: Token; `WRAP_SOL`: System, Token).
    pub fn builtin(kind: BuiltinKind, src_ix: u8, dst_ix: u8, meta_ixs: &[u8]) -> StepSpec {
        StepSpec {
            kind: StepKind::Builtin(kind),
            src_ix,
            dst_ix,
            metas: meta_ixs
                .iter()
                .map(|&i| AcctMeta::new(i, false, false))
                .collect(),
            rate_num_raw: amt32::ONE,
            rate_den_raw: amt32::ONE,
            patches: Vec::new(),
            preds: Vec::new(),
            data: Vec::new(),
        }
    }

    /// The payer's wSOL (`src_ix`) → payer.
    pub fn unwrap_wsol(src_ix: u8, token_program_ix: u8) -> StepSpec {
        StepSpec::builtin(BuiltinKind::UnwrapWsol, src_ix, 0, &[token_program_ix])
    }

    /// payer → the payer's wSOL (`dst_ix`).
    pub fn wrap_sol(dst_ix: u8, system_program_ix: u8, token_program_ix: u8) -> StepSpec {
        StepSpec::builtin(
            BuiltinKind::WrapSol,
            0,
            dst_ix,
            &[system_program_ix, token_program_ix],
        )
    }

    /// The two Amt32 words as they are.
    pub fn rate(&mut self, num_raw: u32, den_raw: u32) -> &mut Self {
        self.rate_num_raw = num_raw;
        self.rate_den_raw = den_raw;
        self
    }

    /// The rate `out / inp` of [`amt32::rate`]; `None` (and nothing changes) if
    /// there is no nonzero rate.
    pub fn rate_amounts(&mut self, out: u64, inp: u64) -> Option<&mut Self> {
        let (n, d) = amt32::rate(out, inp)?;
        Some(self.rate(n, d))
    }

    pub fn patch(&mut self, p: Patch) -> &mut Self {
        self.patches.push(p);
        self
    }

    /// A patch with the `expect` taken from the step's data
    /// ([`Patch::expect_from`]): the way the router builds them, so that
    /// the `expect` is by construction what the program verifies.
    pub fn patch_from_data(&mut self, p: Patch) -> &mut Self {
        let p = p.expect_from(&self.data);
        self.patch(p)
    }

    pub fn pred(&mut self, p: Pred) -> &mut Self {
        self.preds.push(p);
        self
    }

    /// `16 + A + Σpatch + Σpred + D`, like [`budget::step_bytes`].
    pub fn byte_len(&self) -> usize {
        budget::step_bytes(
            self.metas.len(),
            self.patches.iter().map(Patch::byte_len).sum(),
            self.preds.iter().map(Pred::byte_len).sum(),
            self.data.len(),
        )
    }

    /// The steps of a view, to re-encode them.
    pub fn from_step(s: &Step<'_>) -> StepSpec {
        StepSpec {
            kind: s.kind,
            src_ix: s.src_ix,
            dst_ix: s.dst_ix,
            metas: s.metas.iter().map(|&b| AcctMeta::from_byte(b)).collect(),
            rate_num_raw: s.rate_num_raw,
            rate_den_raw: s.rate_den_raw,
            patches: s.patches().collect(),
            preds: s.preds().collect(),
            data: s.data.to_vec(),
        }
    }

    /// What the wire cannot express, before encoding: a slot beyond 7
    /// bits, `A` above 64, `P` or `Q` above 255, `D` above 4096, a `value`
    /// that does not match the source (`MalformedWire`); a meta index beyond
    /// 6 bits (`AccountIndexOutOfRange`).
    fn check_representable(&self) -> Result<(), SwapError> {
        if self.kind.to_byte().is_none()
            || self.metas.len() > MAX_STEP_ACCOUNTS
            || self.patches.len() > u8::MAX as usize
            || self.preds.len() > u8::MAX as usize
            || self.data.len() > MAX_STEP_DATA
        {
            return Err(SwapError::MalformedWire);
        }
        if self.metas.iter().any(|m| m.to_byte().is_none()) {
            return Err(SwapError::AccountIndexOutOfRange);
        }
        if self.patches.iter().any(|p| {
            p.value.is_some() != (p.source == PatchSource::Const)
                || (p.div.is_some() && p.source == PatchSource::Const)
                || p.div == Some(0)
        }) {
            return Err(SwapError::MalformedWire);
        }
        Ok(())
    }

    /// Encodes as is: the meta indexes beyond 6 bits and the slot
    /// beyond 7 are truncated, and `A`, `P`, `Q` above 255 and `D` above 65,535
    /// are truncated in the header. Only for `encode_unchecked`: `try_build`
    /// rejects it first.
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        out.push(self.kind.to_byte_lossy());
        out.push(self.src_ix);
        out.push(self.dst_ix);
        out.push(self.metas.len() as u8);
        out.push(self.patches.len() as u8);
        out.push(self.preds.len() as u8);
        out.extend_from_slice(&(self.data.len() as u16).to_le_bytes());
        out.extend_from_slice(&self.rate_num_raw.to_le_bytes());
        out.extend_from_slice(&self.rate_den_raw.to_le_bytes());
        out.extend(self.metas.iter().map(|m| m.to_byte_lossy()));
        for p in &self.patches {
            p.encode_into(out);
        }
        for p in &self.preds {
            p.encode_into(out);
        }
        out.extend_from_slice(&self.data);
    }
}

/// A `SWAP` instruction to build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwapBuilder {
    pub ops_ver: u8,
    pub flags: u8,
    pub fee_bps: u16,
    pub fee_acct_ix: u8,
    pub slack_budget_bps: u16,
    pub deadline_unix: u32,
    pub amount_in: u64,
    pub claims: Vec<Claim>,
    pub lits: Vec<[u8; 32]>,
    pub steps: Vec<StepSpec>,
}

impl SwapBuilder {
    /// An empty route with the seed and the deadline; `ops_ver =
    /// OPS_VER_BASE`, which every deployed executable reads.
    pub fn new(amount_in: u64, deadline_unix: u32) -> SwapBuilder {
        SwapBuilder {
            ops_ver: OPS_VER_BASE,
            flags: 0,
            fee_bps: 0,
            fee_acct_ix: 0,
            slack_budget_bps: 0,
            deadline_unix,
            amount_in,
            claims: Vec::new(),
            lits: Vec::new(),
            steps: Vec::new(),
        }
    }

    pub fn slack_budget_bps(&mut self, bps: u16) -> &mut Self {
        self.slack_budget_bps = bps;
        self
    }

    /// A fee of `bps` to the account `acct_ix`, on the input or on the output.
    pub fn fee(&mut self, bps: u16, acct_ix: u8, on_input: bool) -> &mut Self {
        self.flags |= F_FEE_PRESENT;
        if on_input {
            self.flags |= F_FEE_ON_INPUT;
        } else {
            self.flags &= !F_FEE_ON_INPUT;
        }
        self.fee_bps = bps;
        self.fee_acct_ix = acct_ix;
        self
    }

    pub fn no_fee(&mut self) -> &mut Self {
        self.flags &= !(F_FEE_PRESENT | F_FEE_ON_INPUT);
        self.fee_bps = 0;
        self.fee_acct_ix = 0;
        self
    }

    pub fn ix_guard(&mut self, on: bool) -> &mut Self {
        self.set_flag(F_IX_GUARD, on)
    }

    pub fn emit_cu(&mut self, on: bool) -> &mut Self {
        self.set_flag(F_EMIT_CU, on)
    }

    fn set_flag(&mut self, f: u8, on: bool) -> &mut Self {
        if on {
            self.flags |= f;
        } else {
            self.flags &= !f;
        }
        self
    }

    pub fn claim(&mut self, c: Claim) -> &mut Self {
        self.claims.push(c);
        self
    }

    /// Adds a literal and returns its index.
    pub fn lit(&mut self, l: [u8; 32]) -> u8 {
        self.lits.push(l);
        (self.lits.len() - 1) as u8
    }

    pub fn step(&mut self, s: StepSpec) -> &mut Self {
        self.steps.push(s);
        self
    }

    /// Adds a venue step and returns it, for rate, patches and
    /// predicates.
    pub fn venue_step(
        &mut self,
        slot: u8,
        src_ix: u8,
        dst_ix: u8,
        program_ix: u8,
        cpi_metas: &[AcctMeta],
        data: &[u8],
    ) -> &mut StepSpec {
        self.push_step(StepSpec::venue(
            slot, src_ix, dst_ix, program_ix, cpi_metas, data,
        ))
    }

    /// Adds a builtin step and returns it.
    pub fn builtin_step(
        &mut self,
        kind: BuiltinKind,
        src_ix: u8,
        dst_ix: u8,
        meta_ixs: &[u8],
    ) -> &mut StepSpec {
        self.push_step(StepSpec::builtin(kind, src_ix, dst_ix, meta_ixs))
    }

    fn push_step(&mut self, s: StepSpec) -> &mut StepSpec {
        self.steps.push(s);
        let last = self.steps.len() - 1;
        &mut self.steps[last]
    }

    /// The bytes of the instruction, like [`budget::swap_bytes`].
    pub fn byte_len(&self) -> usize {
        budget::swap_bytes(
            self.flags,
            self.claims.iter().map(Claim::byte_len_encoded).sum(),
            self.lits.len(),
            self.steps.iter().map(StepSpec::byte_len).sum(),
        )
    }

    /// Encodes as is, without validating: for the tests that build a
    /// broken wire on purpose. The router uses [`build`](Self::build) or
    /// [`try_build`](Self::try_build).
    pub fn encode_unchecked(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.byte_len());
        out.push(TAG_SWAP);
        out.push(self.ops_ver);
        out.push(self.claims.len() as u8);
        out.push(self.steps.len() as u8);
        out.push(self.lits.len() as u8);
        out.push(self.flags);
        out.extend_from_slice(&self.slack_budget_bps.to_le_bytes());
        out.extend_from_slice(&self.deadline_unix.to_le_bytes());
        out.extend_from_slice(&self.amount_in.to_le_bytes());
        // The fee tail: it is there only with the flag, and `encode_unchecked` writes
        // what the builder holds, even if the flag and the fields disagree
        // (`try_build` is what rejects it).
        if self.flags & F_FEE_PRESENT != 0 {
            out.extend_from_slice(&self.fee_bps.to_le_bytes());
            out.push(self.fee_acct_ix);
            out.push(0);
        }
        for c in &self.claims {
            c.encode_into(&mut out);
        }
        for l in &self.lits {
            out.extend_from_slice(l);
        }
        for s in &self.steps {
            s.encode_into(&mut out);
        }
        out
    }

    /// What the wire cannot express, before encoding: counts above the
    /// caps, claim flags that do not match the fields (`MalformedWire`), and for
    /// every step [`StepSpec::check_representable`].
    fn check_representable(&self) -> Result<(), SwapError> {
        if self.claims.len() > MAX_CLAIMS
            || self.steps.is_empty()
            || self.steps.len() > MAX_STEPS
            || self.lits.len() > MAX_LITS
        {
            return Err(SwapError::MalformedWire);
        }
        // Without `FEE_PRESENT` the wire has nowhere to PUT the two fields:
        // `encode_unchecked` would not write them and the builder read back would
        // not be this one. Better to say it here than to infer it from the roundtrip.
        if self.flags & F_FEE_PRESENT == 0 && (self.fee_bps != 0 || self.fee_acct_ix != 0) {
            return Err(SwapError::MalformedWire);
        }
        // The bits of the form of `hi` are not declared: they are in the bytes, not
        // in the builder's flags (`Claim::cflags`), and a claim that carries them
        // would say something that its `lo`/`hi` do not say.
        if self
            .claims
            .iter()
            .any(|c| c.wire_cflags() & !CF_HI_MASK != c.cflags)
        {
            return Err(SwapError::MalformedWire);
        }
        for s in &self.steps {
            s.check_representable()?;
        }
        Ok(())
    }

    /// Encodes and validates against `n_accounts` accounts. The error is the one
    /// the program would give on these bytes if every check on the accounts and
    /// on the config passed: the parse (point 1 of the prelude), then
    /// [`SwapView::check_static`]. Before that, what the bytes cannot
    /// express (a meta index ≥ 64 is `AccountIndexOutOfRange`, a
    /// slot ≥ 128 `MalformedWire`): an Ok wire says exactly what the
    /// builder holds, and this is verified by rebuilding the builder from the bytes.
    pub fn try_build(&self, n_accounts: usize) -> Result<Vec<u8>, SwapError> {
        self.check_representable()?;
        let out = self.encode_unchecked();
        let v = SwapView::parse(&out, n_accounts)?;
        v.check_static()?;
        if SwapBuilder::from_view(&v) != *self {
            return Err(SwapError::MalformedWire);
        }
        Ok(out)
    }

    /// Encodes. In debug it checks [`try_build`](Self::try_build) against 64
    /// accounts: a badly filled builder is a defect of the caller, and it
    /// shows at once.
    pub fn build(&self) -> Vec<u8> {
        debug_assert!(
            self.try_build(MAX_ACCOUNTS).is_ok(),
            "SwapBuilder::build: invalid wire: {:?}",
            self.try_build(MAX_ACCOUNTS).err()
        );
        self.encode_unchecked()
    }

    /// The builder of an already parsed wire: `from_view(&v).build()` gives back
    /// the same bytes: re-encoding is the identity on the bytes, because the
    /// builder holds every byte the parser accepts.
    ///
    /// It is a property of the bytes, not of the meaning: the format has
    /// redundancies, and two different wires can say the same route — a
    /// non-canonical Amt32 word (`amt32::is_canonical`: the wire accepts the
    /// other forms too), a `PS_XOR` patch with mask 0 (8 more bytes,
    /// same value), the bytes 16..32 of a literal that only a
    /// `PRICE_LIMIT` reads. Each of the two re-encodes itself. The form of `hi`,
    /// by contrast, is only one ([`crate::wire::hi_form`]).
    pub fn from_view(v: &SwapView<'_>) -> SwapBuilder {
        SwapBuilder {
            ops_ver: v.ops_ver(),
            flags: v.flags(),
            fee_bps: v.fee_bps(),
            fee_acct_ix: v.fee_acct_ix(),
            slack_budget_bps: v.slack_budget_bps(),
            deadline_unix: v.deadline_unix(),
            amount_in: v.amount_in(),
            claims: v.claims().collect(),
            lits: v.lits().copied().collect(),
            steps: v.steps().map(|s| StepSpec::from_step(&s)).collect(),
        }
    }

    /// An arbitrary valid wire, decided byte by byte by `entropy` (once the
    /// entropy runs out, the choices are zero). It passes `try_build(64)` by
    /// construction — parse AND static checks: the `expect`s are taken from the
    /// data, the `PRICE_LIMIT`s have a value between their bounds, the claims give
    /// the coverage. It is for the fuzz and the proptests, which thus explore the
    /// GOOD wires and not only the noise the parser rejects at the second byte.
    pub fn from_entropy(entropy: &[u8]) -> SwapBuilder {
        let mut e = Entropy { b: entropy, i: 0 };
        let n_lits = e.below(MAX_LITS + 1);
        let mut b = SwapBuilder::new(e.u64().max(1), e.u32().max(1));
        b.slack_budget_bps(e.u16() % (MAX_SLACK_BPS_CAP + 1));
        let fee = if e.bool() {
            Some((1 + e.u16() % MAX_FEE_BPS_CAP, e.ix(), e.bool()))
        } else {
            None
        };
        b.ix_guard(e.bool());
        b.emit_cu(e.bool());
        for _ in 0..n_lits {
            let mut l = [0u8; 32];
            fill(&mut l, e.u64());
            b.lit(l);
        }

        // The steps before the claims: the coverage is tied to the two ends of the
        // route, and the steps decide the ends.
        let n_steps = 1 + e.below(MAX_STEPS);
        let mut prev_dst: Option<u8> = None;
        let mut first_src = 0u8;
        for i in 0..n_steps {
            let src = prev_dst.unwrap_or_else(|| e.ix());
            // The last step cannot return to where the route started: a single
            // index cannot carry `DST_FLOOR` and `SRC_CAP` together.
            let forbid = if i + 1 == n_steps && i > 0 {
                Some(first_src)
            } else {
                None
            };
            let mut s = None;
            if e.below(4) == 0 {
                s = entropy_builtin(&mut e, src, forbid);
            }
            let s = match s {
                Some(s) => s,
                None => entropy_venue(&mut e, src, &b.lits, forbid),
            };
            if i == 0 {
                first_src = s.src_ix;
            }
            prev_dst = Some(s.dst_ix);
            b.step(s);
        }
        let last_dst = prev_dst.unwrap_or(0);

        // At least two claims: the coverage wants a boundary destination and a
        // boundary source, and they are on the two ends. The first two go there.
        let n_claims = 2 + e.below(MAX_CLAIMS - 1);
        let mut used = 0u64;
        for k in 0..n_claims {
            let mut ix = match k {
                0 => last_dst,
                1 => first_src,
                _ => e.ix(),
            };
            while used & (1 << ix) != 0 {
                ix = (ix + 1) % MAX_ACCOUNTS as u8;
            }
            used |= 1 << ix;
            let (x, y) = (e.i64(), e.i64());
            let mut c = Claim::new(ix, x.min(y), x.max(y));
            if e.bool() {
                c = c.fresh();
            }
            if e.bool() {
                c = c.boundary();
            }
            if e.bool() {
                c = c.ata_gate(e.ix(), e.u8());
            }
            if n_lits > 0 && e.below(4) == 0 {
                let owner = e.below(n_lits) as u8;
                c = c.boundary().recipient(owner);
                if c.ata.is_none() {
                    c = c.ata_gate(e.ix(), e.u8());
                }
                c.lo = positive(c.lo);
                c.hi = c.hi.max(c.lo);
            }
            b.claim(c);
        }
        cover(&mut b.claims, first_src, last_dst, b.amount_in, &mut e);

        // The fee is not paid to the account that pays it (SPEC §8, `F != C`).
        if let Some((bps, mut ix, on_input)) = fee {
            let charged = match (on_input, b.steps.first(), b.steps.last()) {
                (true, Some(s), _) => s.src_ix,
                (false, _, Some(s)) => s.dst_ix,
                _ => 0,
            };
            if ix == charged {
                ix = (ix + 1) % MAX_ACCOUNTS as u8;
            }
            b.fee(bps, ix, on_input);
        }
        b
    }
}

/// A positive i64 from an arbitrary one.
fn positive(x: i64) -> i64 {
    ((x as u64) >> 1) as i64 | 1
}

/// Completes the always-required coverage (`COV_ALWAYS`) touching as little
/// as possible: claim 0 (which is on the destination of the route) becomes
/// a boundary destination with the gate, claim 1 (on the source) a
/// boundary source with the gate, only if needed; a box of the payer with
/// `lo == i64::MIN` goes up by one.
fn cover(claims: &mut [Claim], first_src: u8, last_dst: u8, amount_in: u64, e: &mut Entropy<'_>) {
    for c in claims.iter_mut() {
        if c.acct_ix == 0 && c.lo == i64::MIN {
            c.lo += 1;
            c.hi = c.hi.max(c.lo);
        }
    }
    const DST: u16 = COV_DST_FLOOR | COV_DST_ATA;
    const SRC: u16 = COV_SRC_CAP | COV_SRC_ATA;
    if missing(claims, first_src, last_dst, amount_in, DST) {
        to_boundary(claims, 0, e, true);
    }
    if missing(claims, first_src, last_dst, amount_in, SRC) {
        to_boundary(claims, 1, e, false);
    }
}

fn missing(claims: &[Claim], first_src: u8, last_dst: u8, amount_in: u64, bits: u16) -> bool {
    claims_coverage(claims.iter().copied(), first_src, last_dst, amount_in) & bits != bits
}

/// Claim `k` becomes a boundary claim with the gate (or on the payer): a
/// destination (`lo > 0`) or a source (`i64::MIN < lo < 0`, and then it
/// is not a third-party recipient).
fn to_boundary(claims: &mut [Claim], k: usize, e: &mut Entropy<'_>, dst: bool) {
    let Some(c) = claims.get_mut(k) else {
        return;
    };
    let mut n = c.boundary();
    if n.ata.is_none() && n.acct_ix != 0 {
        n = n.ata_gate(e.ix(), e.u8());
    }
    if dst {
        n.lo = positive(n.lo);
    } else {
        n.cflags &= !CF_RECIPIENT;
        n.owner_lit_ix = None;
        n.lo = -(((n.lo as u64) >> 2) as i64) - 1;
    }
    n.hi = n.hi.max(n.lo);
    *c = n;
}

/// A source of choices: it reads the bytes in order, then zeros.
struct Entropy<'a> {
    b: &'a [u8],
    i: usize,
}

impl Entropy<'_> {
    fn u8(&mut self) -> u8 {
        let v = self.b.get(self.i).copied().unwrap_or(0);
        self.i = self.i.saturating_add(1);
        v
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes([self.u8(), self.u8()])
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes([self.u8(), self.u8(), self.u8(), self.u8()])
    }
    fn u64(&mut self) -> u64 {
        (self.u32() as u64) | ((self.u32() as u64) << 32)
    }
    /// An i64 that often falls on the extremes.
    fn i64(&mut self) -> i64 {
        match self.u8() % 8 {
            0 => 0,
            1 => i64::MIN,
            2 => i64::MAX,
            3 => -1,
            4 => 1,
            _ => self.u64() as i64,
        }
    }
    fn bool(&mut self) -> bool {
        self.u8() & 1 == 1
    }
    /// In `0..n` (0 if `n == 0`).
    fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            self.u16() as usize % n
        }
    }
    fn ix(&mut self) -> u8 {
        self.u8() % MAX_ACCOUNTS as u8
    }
    /// A valid, nonzero Amt32 word.
    fn rate_word(&mut self) -> u32 {
        let m = (self.u32() & amt32::MANTISSA_MASK).max(1);
        let e = self.below(amt32::MAX_EXP as usize + 1) as u32;
        (e << amt32::MANTISSA_BITS) | m
    }
}

/// A builtin step; `None` when the table of §4.8 wants a
/// destination that `forbid` excludes (an `UNWRAP_WSOL` delivers to the payer
/// and nowhere else), and then the caller falls back to a venue.
fn entropy_builtin(e: &mut Entropy<'_>, src: u8, forbid: Option<u8>) -> Option<StepSpec> {
    let (kind, dst) = if src == 0 {
        let mut dst = 1 + e.below(MAX_ACCOUNTS - 1) as u8;
        if forbid == Some(dst) {
            dst = 1 + dst % (MAX_ACCOUNTS as u8 - 1);
        }
        (BuiltinKind::WrapSol, dst)
    } else {
        if forbid == Some(0) {
            return None;
        }
        (BuiltinKind::UnwrapWsol, 0)
    };
    let metas: Vec<u8> = (0..kind.n_accounts()).map(|_| e.ix()).collect();
    let mut s = StepSpec::builtin(kind, src, dst, &metas);
    let w = e.rate_word();
    s.rate(w, w);
    Some(s)
}

fn entropy_venue(e: &mut Entropy<'_>, src: u8, lits: &[[u8; 32]], forbid: Option<u8>) -> StepSpec {
    let n = MAX_ACCOUNTS as u8;
    let mut dst = (src + 1 + e.below(MAX_ACCOUNTS - 1) as u8) % n;
    // `dst != src` by construction; `forbid` asks for a third index, and 64
    // are enough.
    if forbid == Some(dst) {
        dst = (dst + 1) % n;
        if dst == src {
            dst = (dst + 1) % n;
        }
    }
    let dst = dst;
    let slot = e.u8() & KIND_VALUE_MASK;
    let a = 3 + e.below(MAX_STEP_ACCOUNTS - 2);
    let mut metas = Vec::with_capacity(a);
    metas.push(AcctMeta::new(e.ix(), false, false));
    for _ in 1..a {
        let ix = e.ix();
        let w = e.bool();
        let s = ix == 0 && e.bool();
        metas.push(AcctMeta::new(ix, w, s));
    }
    // src and dst in two distinct places among the metas 1..A.
    let slots = a - 1;
    let p1 = 1 + e.below(slots);
    let mut p2 = 1 + e.below(slots);
    if p2 == p1 {
        p2 = 1 + p1 % slots;
    }
    for (p, ix) in [(p1, src), (p2, dst)] {
        let old = metas[p];
        metas[p] = AcctMeta::new(ix, old.is_writable(), old.is_signer() && ix == 0);
    }
    let d = match e.u8() % 16 {
        0 => 0,
        15 => MAX_STEP_DATA - e.below(64),
        _ => e.below(160),
    };
    // The venue's opaque bytes from a seed: the entropy is kept for the structure.
    let mut data = alloc::vec![0u8; d];
    fill(&mut data, e.u64());
    let mut s = StepSpec {
        kind: StepKind::Venue { slot },
        src_ix: src,
        dst_ix: dst,
        metas,
        rate_num_raw: e.rate_word(),
        rate_den_raw: e.rate_word(),
        patches: Vec::new(),
        preds: Vec::new(),
        data,
    };
    // Patches in places that do not overlap, sometimes in reverse order; the
    // expect from the data.
    let mut cursor = 0usize;
    for _ in 0..e.below(5) {
        let off = cursor + e.below(12);
        if off + PATCH_SPAN > d {
            break;
        }
        let source = match e.below(3) {
            0 => PatchSource::RunningIn,
            1 => PatchSource::HopMinOut,
            _ => PatchSource::Const,
        };
        let mut p = Patch::new(source, off as u16, 0);
        if source == PatchSource::Const {
            p.value = Some(e.u64());
        }
        if e.bool() {
            p = p.xor(e.u64());
        }
        s.patch_from_data(p);
        cursor = off + PATCH_SPAN;
    }
    if e.bool() {
        s.patches.reverse();
    }
    // Predicates. A PRICE_LIMIT writes its value into the data, between the bounds,
    // in a window that neither the patches nor another PRICE_LIMIT touch.
    let mut windows: Vec<usize> = Vec::new();
    for _ in 0..e.below(4) {
        let op = e.below(3) as u8;
        let limit = if op == OP_PRICE_LIMIT && d >= PRICE_LIMIT_SPAN {
            let pair = price_pair(lits, e);
            let start = e.below(d - PRICE_LIMIT_SPAN + 1);
            pair.zip(free_window(&s.patches, &windows, d, start))
        } else {
            None
        };
        let p = match (op, limit) {
            (OP_PRICE_LIMIT, Some(((lo_lit, hi_lit, min, max), off))) => {
                let v = min + 2 + e.u64() as u128 % (max - min - 3);
                s.data[off..off + PRICE_LIMIT_SPAN].copy_from_slice(&v.to_le_bytes());
                windows.push(off);
                Pred::PriceLimit {
                    off: off as u16,
                    lo_lit,
                    hi_lit,
                }
            }
            (OP_DATA_CHANGED, _) => Pred::DataChanged {
                acct_ix: e.ix(),
                off: e.u16(),
                len: e.u16().max(1),
            },
            // IMPACT on two accounts among the metas `1..A` (the leg sees them) and
            // with a cap below 100 %: the two checks of
            // `Step::check_impacts`, which the program runs on the bytes alone.
            _ => {
                let mut leg = || s.metas[1 + e.u8() as usize % (a - 1)].index();
                Pred::Impact {
                    in_ix: leg(),
                    out_ix: leg(),
                    cap_bps: e.u16() % BPS_DENOM as u16,
                }
            }
        };
        s.preds.push(p);
    }
    s
}

/// Two literals `(lo, hi)` between which a value `v` with `MIN + 1 < v < MAX − 1`
/// exists (`MAX − MIN ≥ 4`), searched starting from a random pair.
fn price_pair(lits: &[[u8; 32]], e: &mut Entropy<'_>) -> Option<(u8, u8, u128, u128)> {
    let n = lits.len();
    let (a0, b0) = (e.below(n), e.below(n));
    let bound = |i: usize| {
        let mut b = [0u8; 16];
        b.copy_from_slice(&lits[i][..16]);
        u128::from_le_bytes(b)
    };
    (0..n * n).find_map(|k| {
        let (a, b) = ((a0 + k / n) % n, (b0 + k % n) % n);
        let (min, max) = (bound(a), bound(b));
        match max.checked_sub(min) {
            Some(gap) if gap >= 4 => Some((a as u8, b as u8, min, max)),
            _ => None,
        }
    })
}

/// Fills `out` with an xorshift64 seeded by `seed` (0 gives all zeros:
/// once the entropy runs out the data are zero, like every other choice).
fn fill(out: &mut [u8], seed: u64) {
    let mut x = seed;
    for b in out.iter_mut() {
        if x != 0 {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
        }
        *b = x as u8;
    }
}

/// An `[off, off+16)` inside `d` that no patch and no window already
/// taken touch, searched from `start`.
fn free_window(patches: &[Patch], taken: &[usize], d: usize, start: usize) -> Option<usize> {
    let n = d.checked_sub(PRICE_LIMIT_SPAN)? + 1;
    (0..n).map(|k| (start + k) % n).find(|&off| {
        !patches.iter().any(|p| p.touches(off, PRICE_LIMIT_SPAN))
            && !taken
                .iter()
                .any(|&t| crate::wire::spans_overlap(t, PRICE_LIMIT_SPAN, off, PRICE_LIMIT_SPAN))
    })
}
