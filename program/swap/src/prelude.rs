//! Validate the swap before any CPI (SPEC §5). Interleave wire, runtime account and
//! deploy policy checks in the defined order.

use dad_wire::config::{min_out_permitted, ConfigView, VenueRowView, CONFIG_LEN};
use dad_wire::consts::*;
use dad_wire::error::check_coverage;
use dad_wire::wire::{cycle_returns, BuiltinKind, Pred, Step, StepKind};
use dad_wire::SwapError::{self, *};
use dad_wire::SwapView;
use pinocchio::sysvars::{clock::Clock, Sysvar};
use pinocchio::AccountView;

use crate::acct::*;
use crate::heap::{Arena, Entry, K_PAYER, K_RECIPIENT, K_SYSTEM, K_TOKEN};
use crate::ixguard::{self, COV_BIT_IX_GUARD};
use crate::{sys, tlv};

/// Outputs of validation consumed by the execution loop.
pub struct Prelude {
    pub n_users: usize,

    pub running: u64,

    pub fee_in: u64,

    pub fee_entry: usize,
}

/// Validate the account list, config, deadline, snapshots, claims, steps, fee, guard
/// and coverage.
pub fn run<'a>(
    v: &SwapView<'_>,
    program_id: &[u8; 32],
    accounts: &'a [AccountView],
    a: &mut Arena,
) -> Result<(ConfigView<'a>, Prelude), SwapError> {
    // 2. Accounts.
    let payer = accounts.first().ok_or(BadPayer)?;
    if !payer.is_signer() || !payer.is_writable() {
        return Err(BadPayer);
    }
    let cfg = config(accounts, program_id)?;

    // 3. Config.
    if cfg.paused() {
        return Err(Paused);
    }
    if v.fee_bps() > cfg.max_fee_bps() {
        return Err(FeeTooHigh);
    }
    if v.slack_budget_bps() > cfg.max_slack_bps() {
        return Err(SlackTooHigh);
    }

    // 4. Deadline.
    let now = Clock::get().map_err(|_| DeadlineExpired)?.unix_timestamp;
    if now > v.deadline_unix() as i64 {
        return Err(DeadlineExpired);
    }
    let mut cov = COV_DEADLINE;

    // 5. Classify and snapshot protected accounts.
    let mut n_users = classify(accounts, a)?;

    // 6. Claims and gates.
    let (claim_cov, need_t22) = claims(v, accounts, &cfg, a, &mut n_users)?;
    cov |= claim_cov;

    // 7. Validate steps.
    check_steps(v, accounts, &cfg, a)?;

    // 8. Validate the fee.
    let (fee_entry, fee_in) = check_fee(v, accounts, &cfg, a)?;
    let running = v.amount_in().checked_sub(fee_in).ok_or(ZeroAmount)?;
    if running == 0 {
        return Err(ZeroAmount);
    }

    // 9. Instruction guard: on unless the deploy turns it off, and then
    // where the instruction asks for it.
    let n_users = n_users.n;
    let ix_guard = v.ix_guard() || !cfg.ix_guard_off();
    if ix_guard {
        guard(accounts, &a.users[..n_users], program_id)?;
        cov |= COV_IX_GUARD;
    }

    // 10. Ensure route boundary coverage.
    let mut need = COV_ALWAYS;
    if need_t22 {
        need |= COV_T22_GATE;
    }
    if ix_guard {
        need |= COV_IX_GUARD;
    }
    check_coverage(need, cov)?;

    if v.emit_cu() {
        sys::log_cu();
    }
    Ok((
        cfg,
        Prelude {
            n_users,
            running,
            fee_in,
            fee_entry,
        },
    ))
}

/// Check the owner, address, version and flags of the config of this deploy.
fn config<'a>(
    accounts: &'a [AccountView],
    program_id: &[u8; 32],
) -> Result<ConfigView<'a>, SwapError> {
    let c = accounts.get(1).ok_or(BadConfig)?;
    if !key_eq(owner(c), program_id) || c.data_len() != CONFIG_LEN || c.is_writable() {
        return Err(BadConfig);
    }
    let cfg = ConfigView::new(data(c)).ok_or(BadConfig)?;
    if cfg.layout_version() != CONFIG_LAYOUT_VERSION
        || !is_config_of(c, cfg.config_bump(), program_id)
    {
        return Err(BadConfig);
    }
    Ok(cfg)
}

/// The current set of protected accounts.
#[derive(Default)]
struct Count {
    n: usize,
    top: usize,
}

#[inline(always)]
fn push<'u>(
    accounts: &[AccountView],
    a: &'u mut Arena,
    c: &mut Count,
    j: usize,
    kind: u8,
    tp: u8,
) -> Result<&'u mut Entry, SwapError> {
    let p = accounts[j].account_ptr() as usize;
    if p <= c.top {
        for e in &a.users[..c.n] {
            if accounts[e.ix as usize].account_ptr() as usize == p {
                return Err(DuplicateAccount);
            }
        }
    }
    if c.n >= MAX_USER_ACCOUNTS {
        return Err(TooManyUserAccounts);
    }
    c.top = c.top.max(p);
    a.u_of[j] = (c.n + 1) as u8;
    let e = &mut a.users[c.n];
    c.n += 1;

    e.lam0 = accounts[j].lamports();
    e.ix = j as u8;
    e.kind = kind;
    e.tp = tp;
    e.declared = 0;
    e.gated = 0;
    e.mint_ix = 0;
    e.owner_lit = 0;
    Ok(e)
}

/// Classify writable accounts and take the initial snapshot (SPEC §6).
#[inline(never)]
fn classify(accounts: &[AccountView], a: &mut Arena) -> Result<Count, SwapError> {
    a.u_of = [0; MAX_ACCOUNTS];
    let payer = key(&accounts[0]);
    let mut n = Count::default();
    for (j, acc) in accounts.iter().enumerate() {
        if j == 1 || !acc.is_writable() {
            continue;
        }
        if j == 0 {
            let e = push(accounts, a, &mut n, j, K_PAYER, TP_NONE)?;
            e.bal0 = acc.lamports();
            e.lo = 0;
            e.hi = 0;
            continue;
        }
        let own = owner(acc);
        let tp = token_prog(own);
        if tp != TP_NONE {
            let d = data(acc);
            if !token_shape(d) {
                continue;
            }
            let state = token_state(d);
            if state != TA_STATE_INITIALIZED && state != TA_STATE_FROZEN {
                continue;
            }
            match token_owner(d) {
                Some(o) if key_eq(o, payer) => {}

                _ => continue,
            }
            if state == TA_STATE_FROZEN {
                return Err(UserAccountFrozen);
            }
            let e = push(accounts, a, &mut n, j, K_TOKEN, tp)?;
            e.bal0 = token_balance(d, acc.lamports());
            e.lo = 0;
            e.hi = 0;
            e.mint.copy_from_slice(&d[TA_MINT..TA_MINT + 32]);
            e.ident.copy_from_slice(&d[TA_IDENTITY]);
        } else if is_zero_key(own) {
            if acc.data_len() > 0 {
                return Err(SystemAccountWithData);
            }
            if acc.lamports() == 0 {
                continue;
            }
            let e = push(accounts, a, &mut n, j, K_SYSTEM, TP_NONE)?;
            e.bal0 = acc.lamports();

            e.lo = 0;
            e.hi = i64::MAX;
        }
    }
    Ok(n)
}

/// Resolve claims and verify account gates (SPEC §7).
#[inline(never)]
fn claims(
    v: &SwapView<'_>,
    accounts: &[AccountView],
    cfg: &ConfigView<'_>,
    a: &mut Arena,
    n_users: &mut Count,
) -> Result<(u16, bool), SwapError> {
    let payer = key(&accounts[0]);
    let mut cov = 0u16;
    let mut need_t22 = false;
    let mut t22_all_gated = true;

    let ciclo = v.first_src_ix() == v.last_dst_ix();
    for c in v.claims() {
        let ix = c.acct_ix as usize;
        let acc = accounts.get(ix).ok_or(AccountIndexOutOfRange)?;

        let ei = match a.u_of[ix] {
            0 => {
                if !c.is_recipient() || !acc.is_writable() {
                    return Err(ClaimOnForeignAccount);
                }
                let tp = token_prog(owner(acc));
                let d = data(acc);
                let state = token_state(d);
                if tp == TP_NONE
                    || !token_shape(d)
                    || (state != TA_STATE_INITIALIZED && state != TA_STATE_FROZEN)
                {
                    return Err(ClaimOnForeignAccount);
                }
                let e = push(accounts, a, n_users, ix, K_RECIPIENT, tp)?;
                e.bal0 = token_balance(d, acc.lamports());
                e.mint.copy_from_slice(&d[TA_MINT..TA_MINT + 32]);
                e.owner_lit = c.owner_lit_ix.unwrap_or(0);
                n_users.n - 1
            }
            k => k as usize - 1,
        };
        let e = &mut a.users[ei];
        // 2. Set the claim interval.
        e.lo = c.lo;
        e.hi = c.hi;
        e.declared = 1;
        // 3. Check FRESH.
        if c.is_fresh() && e.bal0 != 0 {
            return Err(FreshNotEmpty);
        }
        // 4. Check the ATA gate, including any Token-2022 mint restrictions.
        let mut gated = false;
        if let Some((mint_ix, bump)) = c.ata {
            if e.kind != K_TOKEN && e.kind != K_RECIPIENT {
                return Err(AtaGateMismatch);
            }
            let mint = accounts
                .get(mint_ix as usize)
                .ok_or(AccountIndexOutOfRange)?;
            if token_prog(owner(mint)) != e.tp || !key_eq(key(mint), &e.mint) {
                return Err(AtaGateMismatch);
            }
            let wallet = if c.is_recipient() {
                let lit = c.owner_lit_ix.and_then(|l| v.lit(l)).ok_or(MalformedWire)?;
                match token_owner(data(acc)) {
                    Some(o) if key_eq(o, lit) => lit,
                    _ => return Err(AtaGateMismatch),
                }
            } else {
                payer
            };
            let bump = [bump];
            let seeds: [&[u8]; 4] = [wallet, tp_key(e.tp), key(mint), &bump];
            // The wire supplies the bump. This hashes the seeds without testing the
            // curve. The gate also requires an existing token account with the
            // matching token program, wallet and mint; the ATA program only creates
            // accounts at its canonical off-curve addresses.

            let mut ata = [0u8; 32];
            sys::program_address_unchecked(&seeds, &ATA_PROGRAM, &mut ata);
            if !key_eq(&ata, key(acc)) {
                return Err(AtaGateMismatch);
            }
            e.gated = 1;
            e.mint_ix = mint_ix;
            if e.tp == TP_T22 {
                tlv::mint_gate(data(mint), cfg.t22_denied_ext())?;
            }
            gated = true;
        }
        // 5. Credit coverage only for the route endpoints; a cycle uses one net claim.

        if c.is_boundary() {
            let ata = gated || e.kind == K_PAYER;

            let (dst, src) = if ciclo {
                let ok = c.acct_ix == v.last_dst_ix() && cycle_returns(c.lo, v.amount_in());
                (ok, ok)
            } else {
                (
                    c.lo > 0 && c.acct_ix == v.last_dst_ix(),
                    c.lo < 0 && c.lo > i64::MIN && c.acct_ix == v.first_src_ix(),
                )
            };
            if dst {
                cov |= COV_DST_FLOOR;
                if ata {
                    cov |= COV_DST_ATA;
                }
            }
            if src {
                cov |= COV_SRC_CAP;
                if ata {
                    cov |= COV_SRC_ATA;
                }
            }
            // Require the mint check at every Token-2022 boundary, not just one of
            // them.

            if e.tp == TP_T22 {
                need_t22 = true;
                t22_all_gated &= gated;
            }
        }

        c.check_recipient()?;
    }
    if need_t22 && t22_all_gated {
        cov |= COV_T22_GATE;
    }

    if a.users[0].lo > i64::MIN {
        cov |= COV_PAYER_LAM;
    }
    Ok((cov, need_t22))
}

#[inline(always)]
pub fn live_row<'c>(cfg: &ConfigView<'c>, slot: u8) -> Result<VenueRowView<'c>, SwapError> {
    if slot as u16 >= cfg.n_slots() {
        return Err(VenueSlotMismatch);
    }
    let row = cfg.row(slot as usize).ok_or(VenueSlotMismatch)?;
    if is_zero_key(row.program_id()) {
        return Err(VenueTombstoned);
    }
    Ok(row)
}

#[inline(always)]
fn leg(accounts: &[AccountView], ix: u8) -> Result<(), SwapError> {
    if ix == 0 {
        return Ok(());
    }
    let a = accounts.get(ix as usize).ok_or(AccountIndexOutOfRange)?;
    if leg_token_prog(a) == TP_NONE {
        return Err(BadLegAccount);
    }
    Ok(())
}

/// Check the builtin’s fixed metas and its Token wrapped-SOL account.
fn check_builtin(
    b: BuiltinKind,
    s: &Step<'_>,
    accounts: &[AccountView],
    a: &Arena,
) -> Result<(), SwapError> {
    for (&m, want) in s.metas.iter().zip(b.meta_keys()) {
        let acc = accounts
            .get((m & META_INDEX_MASK) as usize)
            .ok_or(AccountIndexOutOfRange)?;
        if !key_eq(key(acc), want) {
            return Err(BuiltinStepInvalid);
        }
    }
    let wsol = match b {
        BuiltinKind::UnwrapWsol => s.src_ix,
        BuiltinKind::WrapSol => s.dst_ix,
    };
    let e = match a.u_of[wsol as usize] {
        0 => return Err(BuiltinStepInvalid),
        k => &a.users[k as usize - 1],
    };
    if e.kind != K_TOKEN || e.tp != TP_TOKEN || !key_eq(&e.mint, &WSOL_MINT) {
        return Err(BuiltinStepInvalid);
    }
    Ok(())
}

/// Validate each step’s venue, accounts, patches and predicates (SPEC §5).
#[inline(never)]
fn check_steps(
    v: &SwapView<'_>,
    accounts: &[AccountView],
    cfg: &ConfigView<'_>,
    a: &Arena,
) -> Result<(), SwapError> {
    let mut prev = None;
    for s in v.steps() {
        let row = match s.kind {
            StepKind::Venue { slot } => {
                let row = live_row(cfg, slot)?;
                if row.caps() & CAP_INTRA_CPI_CUSTODY != 0 {
                    return Err(VenueNotAllowed);
                }
                let pm = s.program_meta().ok_or(MalformedWire)?;
                let prog = accounts
                    .get(pm.index() as usize)
                    .ok_or(AccountIndexOutOfRange)?;
                if !key_eq(key(prog), row.program_id()) {
                    return Err(VenueSlotMismatch);
                }
                Some(row)
            }
            StepKind::Builtin(b) => {
                check_builtin(b, &s, accounts, a)?;
                None
            }
        };
        // Require adjacent legs to link by account index, or a JIT candidate
        // to share its group's two legs and rate (SPEC §4.6.1).
        let link = s.check_link(prev)?;
        leg(accounts, s.src_ix)?;
        leg(accounts, s.dst_ix)?;
        // Only the payer can be a CPI signer; writable metas must already be writable.

        s.check_signer_metas()?;
        for &m in s.cpi_metas() {
            if m & META_WRITABLE != 0 {
                let acc = accounts
                    .get((m & META_INDEX_MASK) as usize)
                    .ok_or(AccountIndexOutOfRange)?;
                if !acc.is_writable() {
                    return Err(IllegalSignerMeta);
                }
            }
        }
        // Check patch expectations and the row’s permission to patch a minimum.
        if s.n_patches > 0 {
            s.check_patch_expects()?;
            if let Some(row) = &row {
                if !min_out_permitted(row.rules(), &s) {
                    return Err(MinOutPatchNotAllowed);
                }
            }
        }
        // Check static predicates, including the row’s price impact policy.
        if s.n_preds > 0 {
            v.check_price_limits(&s)?;
            let max_impact = row.as_ref().map_or(0, |r| r.max_impact_bps());
            for p in s.preds() {
                if let Pred::Impact { cap_bps, .. } = p {
                    if max_impact == 0 || cap_bps > max_impact || cap_bps as u64 >= BPS_DENOM {
                        return Err(ImpactNotAllowed);
                    }
                }
            }
            for p in s.preds() {
                if let Pred::Impact { in_ix, out_ix, .. } = p {
                    for ix in [in_ix, out_ix] {
                        let acc = accounts.get(ix as usize).ok_or(AccountIndexOutOfRange)?;
                        if leg_token_prog(acc) == TP_NONE {
                            return Err(BadLegAccount);
                        }
                        // The venue must see the reserve accounts used to measure its
                        // price impact.

                        if !s.cpi_metas().iter().any(|m| m & META_INDEX_MASK == ix) {
                            return Err(LegNotInStep);
                        }
                    }
                }
            }
            s.check_jit_accounts()?;
        }
        prev = Some(link);
    }
    Ok(())
}

/// Check the fee accounts even if the fee would round to zero.
#[inline(never)]
fn check_fee(
    v: &SwapView<'_>,
    accounts: &[AccountView],
    cfg: &ConfigView<'_>,
    a: &Arena,
) -> Result<(usize, u64), SwapError> {
    let Some(c_ix) = v.fee_charged_ix() else {
        return Ok((0, 0));
    };
    let ei = match a.u_of[c_ix as usize] {
        0 => return Err(FeeAccountInvalid),
        k => k as usize - 1,
    };
    let e = &a.users[ei];
    let c = accounts.get(c_ix as usize).ok_or(AccountIndexOutOfRange)?;
    let f = accounts
        .get(v.fee_acct_ix() as usize)
        .ok_or(AccountIndexOutOfRange)?;
    if !f.is_writable() || key_eq(key(f), key(c)) {
        return Err(FeeAccountInvalid);
    }
    match e.kind {
        K_TOKEN => {
            let d = data(f);
            if token_prog(owner(f)) != e.tp || !token_shape(d) {
                return Err(FeeAccountInvalid);
            }
            match token_mint(d) {
                Some(m) if key_eq(m, &e.mint) => {}
                _ => return Err(FeeAccountInvalid),
            }
            // The ATA gate supplies the mint for TransferChecked.
            if e.gated == 0 {
                return Err(FeeAccountInvalid);
            }
            if cfg.fee_pinned() {
                match token_owner(d) {
                    Some(o) if key_eq(o, cfg.fee_authority()) => {}
                    _ => return Err(FeeAccountInvalid),
                }
            }
        }
        K_PAYER => {
            if cfg.fee_pinned() && !key_eq(key(f), cfg.fee_authority()) {
                return Err(FeeAccountInvalid);
            }
        }
        _ => return Err(FeeAccountInvalid),
    }
    let fee_in = if v.fee_on_input() {
        crate::math::fee_of(v.amount_in(), v.fee_bps())?
    } else {
        0
    };
    Ok((ei, fee_in))
}

/// Read the Instructions sysvar. The same-deploy exception uses the runtime program
/// address.
#[inline(never)]
fn guard(
    accounts: &[AccountView],
    users: &[Entry],
    program_id: &[u8; 32],
) -> Result<(), SwapError> {
    let sv = accounts
        .iter()
        .find(|x| key_eq(key(x), &SYSVAR_INSTRUCTIONS))
        .ok_or(Coverage(COV_BIT_IX_GUARD))?;
    let in_u = |k: &[u8; 32]| {
        users
            .iter()
            .any(|e| key_eq(k, key(&accounts[e.ix as usize])))
    };
    ixguard::scan(data(sv), key(&accounts[0]), program_id, in_u)
}
