//! Run the validated route (SPEC §10), measuring each leg and charging an optional
//! integrator fee (§8).

use dad_wire::config::ConfigView;
use dad_wire::consts::{JIT_BIN_ARRAYS, JIT_KERNEL_BINS};
use dad_wire::consts::{
    JIT_KERNEL_CL, JIT_KERNEL_CURVE, JIT_WALK_TICKS, MAX_JIT_MEMBERS, MAX_STEP_DATA,
    MINT_DECIMALS_OFF,
};
use dad_wire::event::{builtin_tag, EventWriter, StepRecord};
use dad_wire::jit::{self, Cand, Curve};
use dad_wire::wire::{BuiltinKind, JitSpec, PatchSource, Pred, Step, StepKind};
use dad_wire::SwapError::{self, *};
use dad_wire::SwapView;
use pinocchio::sysvars::{clock::Clock, Sysvar};
use pinocchio::AccountView;

use crate::acct::{data, token_amount, token_balance, tp_key};
use crate::heap::{CpiArea, Entry, K_PAYER, MAX_PREDS};
use crate::math::{fee_of, hop_min_out, impact_ok, leg_rate};
use crate::prelude::{live_row, Prelude};
use crate::{cpi, sys};

pub struct Work<'w> {
    pub cpi: &'w mut CpiArea,
    pub buf: &'w mut [u8; MAX_STEP_DATA],
    pub preds: &'w mut [[u8; 32]; MAX_PREDS],
}

pub struct Outcome {
    pub slack_left: u16,

    pub fee: u64,
}

/// Measure leg balances: lamports for the payer, token balances otherwise.
#[inline(always)]
fn bal(accounts: &[AccountView], ix: u8) -> Result<u64, SwapError> {
    let a = accounts.get(ix as usize).ok_or(AccountIndexOutOfRange)?;
    if ix == 0 {
        Ok(a.lamports())
    } else {
        Ok(token_balance(data(a), a.lamports()))
    }
}

#[inline(never)]
fn charge(
    v: &SwapView<'_>,
    accounts: &[AccountView],
    e: &Entry,
    amount: u64,
) -> Result<(), SwapError> {
    if amount == 0 {
        return Ok(());
    }
    let payer = &accounts[0];
    let f = accounts
        .get(v.fee_acct_ix() as usize)
        .ok_or(AccountIndexOutOfRange)?;
    if e.kind == K_PAYER {
        cpi::system_transfer(payer, f, amount);
        return Ok(());
    }
    let c = accounts.get(e.ix as usize).ok_or(AccountIndexOutOfRange)?;
    let mint = accounts
        .get(e.mint_ix as usize)
        .ok_or(AccountIndexOutOfRange)?;
    let decimals = *data(mint).get(MINT_DECIMALS_OFF).ok_or(FeeAccountInvalid)?;
    cpi::transfer_checked(tp_key(e.tp), c, mint, f, payer, amount, decimals);
    Ok(())
}

/// Write only the validated patches into the venue instruction buffer. A
/// `JIT` candidate's minimum is what the kernel priced its share at
/// (`priced`), less the slack ceiling, rather than the group's rate.
#[inline(never)]
fn patch(
    s: &Step<'_>,
    running: u64,
    priced: Option<u64>,
    cap_bps: u16,
    buf: &mut [u8; MAX_STEP_DATA],
) -> Result<usize, SwapError> {
    let d = s.data.len();
    buf.get_mut(..d)
        .ok_or(MalformedWire)?
        .copy_from_slice(s.data);
    for p in s.patches() {
        let value = p.scaled(match p.source {
            PatchSource::RunningIn => running,
            PatchSource::HopMinOut => match priced {
                Some(q) => hop_min_out(q, 1, 1, cap_bps),
                None => hop_min_out(running, s.rate_num, s.rate_den, cap_bps),
            },
            PatchSource::Const => p.value.unwrap_or(0),
        });
        let off = p.off as usize;
        buf.get_mut(off..off + 8)
            .ok_or(MalformedWire)?
            .copy_from_slice(&p.encode_value(value).to_le_bytes());
    }
    Ok(d)
}

#[inline(always)]
fn reserve(accounts: &[AccountView], ix: u8) -> Result<u64, SwapError> {
    let a = accounts.get(ix as usize).ok_or(AccountIndexOutOfRange)?;
    Ok(token_amount(data(a)).unwrap_or(0))
}

#[inline(always)]
fn window_hash(
    accounts: &[AccountView],
    ix: u8,
    off: u16,
    len: u16,
    out: &mut [u8; 32],
) -> Result<(), SwapError> {
    let a = accounts.get(ix as usize).ok_or(AccountIndexOutOfRange)?;
    let (off, len) = (off as usize, len as usize);
    let w = data(a).get(off..off + len).ok_or(BadLegAccount)?;
    sys::sha256(w, out);
    Ok(())
}

/// Evaluate the saved predicates across the call.
#[inline(never)]
fn preds_pre(
    s: &Step<'_>,
    accounts: &[AccountView],
    st: &mut [[u8; 32]; MAX_PREDS],
) -> Result<(), SwapError> {
    for (k, p) in s.preds().enumerate() {
        let slot = st.get_mut(k).ok_or(MalformedWire)?;
        match p {
            Pred::PriceLimit { .. } => {}
            Pred::Impact { in_ix, out_ix, .. } => {
                slot[..8].copy_from_slice(&reserve(accounts, in_ix)?.to_le_bytes());
                slot[8..16].copy_from_slice(&reserve(accounts, out_ix)?.to_le_bytes());
            }
            Pred::DataChanged { acct_ix, off, len } => {
                window_hash(accounts, acct_ix, off, len, slot)?;
            }
            Pred::Jit(_) => {}
        }
    }
    Ok(())
}

/// Check the configured price-impact bound.
#[inline(never)]
fn preds_post(
    s: &Step<'_>,
    accounts: &[AccountView],
    st: &[[u8; 32]; MAX_PREDS],
) -> Result<(), SwapError> {
    for (k, p) in s.preds().enumerate() {
        let slot = st.get(k).ok_or(MalformedWire)?;
        match p {
            Pred::PriceLimit { .. } => {}
            Pred::Impact {
                in_ix,
                out_ix,
                cap_bps,
            } => {
                let mut w = [0u8; 8];
                w.copy_from_slice(&slot[..8]);
                let in_pre = u64::from_le_bytes(w);
                w.copy_from_slice(&slot[8..16]);
                let out_pre = u64::from_le_bytes(w);
                let in_post = reserve(accounts, in_ix)?;
                let out_post = reserve(accounts, out_ix)?;
                if !impact_ok(in_pre, out_pre, in_post, out_post, cap_bps) {
                    return Err(LegImpact(s.index));
                }
            }
            Pred::DataChanged { acct_ix, off, len } => {
                let mut h = [0u8; 32];
                window_hash(accounts, acct_ix, off, len, &mut h)?;
                if h == *slot {
                    return Err(LegNoEffect(s.index));
                }
            }
            Pred::Jit(_) => {}
        }
    }
    Ok(())
}

/// A `JIT` group being run (SPEC §4.6.1).
struct Group {
    /// Each candidate's share of the group's input, in order, and what the
    /// kernel priced it at.
    shares: [u64; MAX_JIT_MEMBERS],
    priced: [u64; MAX_JIT_MEMBERS],
    /// The split's shares are run: each candidate held to its route's own
    /// minimum, as its route alone.
    as_split: bool,
    /// The candidates run so far, and how many the group has.
    k: u8,
    n: u8,
    /// The index of the group's first step: the `i` of its `LegRate`.
    first: u8,
    /// The running amount the group was given.
    input: u64,
    /// What its candidates took and paid, measured.
    took: u64,
    paid: u64,
    /// The lowest slack ceiling among the rows of the candidates called.
    cap: u16,
}

/// `±u64_le(data[off..off+8])` summed over one side's terms; `None` where a
/// term is not in the account's data or the sum leaves the `u64` range.
#[inline(never)]
fn reserve_of(accounts: &[AccountView], j: &JitSpec, out_side: bool) -> Option<u64> {
    let mut sum: i128 = 0;
    for t in j.terms().filter(|t| t.out_side == out_side) {
        let a = accounts.get(t.acct_ix as usize)?;
        let off = t.off as usize;
        let b: [u8; 8] = data(a).get(off..off + 8)?.try_into().ok()?;
        let v = u64::from_le_bytes(b) as i128;
        sum += if t.neg { -v } else { v };
    }
    u64::try_from(sum).ok()
}

/// A `JIT` kernel 3 candidate as read when the group is reached.
#[derive(Clone, Copy, Default)]
struct Cl {
    sqrt: u128,
    liquidity: u128,
    a_to_b: bool,
    lower: u128,
    upper: u128,
    /// The position form: what the pool tracks of the output.
    tracked_out: Option<u64>,
    /// The walk form: the ticks it may cross, in order.
    crosses: [Option<dad_num::cl::Cross>; JIT_WALK_TICKS],
}

/// A `u128` LE at `off` of account `ix`.
#[inline(never)]
fn u128_of(accounts: &[AccountView], ix: u8, off: u16) -> Option<u128> {
    let a = accounts.get(ix as usize)?;
    let off = off as usize;
    let b: [u8; 16] = data(a).get(off..off + 16)?.try_into().ok()?;
    Some(u128::from_le_bytes(b))
}

/// Kernel 3's reads: `√P`, `L` and the range of literal `lit`.
#[inline(never)]
fn cl_of(v: &SwapView<'_>, accounts: &[AccountView], j: &JitSpec) -> Option<Cl> {
    let (sqrt, liquidity, lit, a_to_b) = j.cl()?;
    let range = v.lits().nth(lit as usize)?;
    let half = |at: usize| -> Option<u128> {
        Some(u128::from_le_bytes(
            range.get(at..at + 16)?.try_into().ok()?,
        ))
    };
    let tracked_out = match j.cl_position() {
        Some(t) => {
            let a = accounts.get(t.acct_ix as usize)?;
            let off = t.off as usize;
            let b: [u8; 8] = data(a).get(off..off + 8)?.try_into().ok()?;
            Some(u64::from_le_bytes(b))
        }
        None => None,
    };
    let mut crosses = [None; JIT_WALK_TICKS];
    for (n, (t, lit)) in j.cl_walk().enumerate() {
        let a = accounts.get(t.acct_ix as usize)?;
        let off = t.off as usize;
        let b: [u8; 16] = data(a).get(off..off + 16)?.try_into().ok()?;
        let r = v.lits().nth(lit as usize)?;
        let half = |at: usize| -> Option<u128> {
            Some(u128::from_le_bytes(r.get(at..at + 16)?.try_into().ok()?))
        };
        crosses[n] = Some(dad_num::cl::Cross {
            net: i128::from_le_bytes(b),
            lower: half(0)?,
            upper: half(16)?,
        });
    }
    Some(Cl {
        tracked_out,
        crosses,
        sqrt: u128_of(accounts, sqrt.acct_ix, sqrt.off)?,
        liquidity: u128_of(accounts, liquidity.acct_ix, liquidity.off)?,
        a_to_b,
        lower: half(0)?,
        upper: half(16)?,
    })
}

/// A `JIT` kernel 4 candidate as read when the group is reached: the
/// pair's state now, and where its bin arrays are among the accounts.
#[derive(Clone, Copy)]
struct BinsRead {
    pair: dad_num::bins::Pair,
    arrays: [Option<u8>; JIT_BIN_ARRAYS],
    most: u8,
}

/// Kernel 4's reads: the pair's active bin and bin step, its fee block,
/// and the clock's time, which the fee's references depend on.
#[inline(never)]
fn bins_of(accounts: &[AccountView], j: &JitSpec) -> Option<BinsRead> {
    let b = j.bins()?;
    let at = |t: &dad_wire::wire::JitTerm, rel: usize, len: usize| -> Option<&[u8]> {
        let a = accounts.get(t.acct_ix as usize)?;
        let off = (t.off as usize).checked_add(rel)?;
        data(a).get(off..off + len)
    };
    let u16_ =
        |t, rel| -> Option<u16> { Some(u16::from_le_bytes(at(t, rel, 2)?.try_into().ok()?)) };
    let u32_ =
        |t, rel| -> Option<u32> { Some(u32::from_le_bytes(at(t, rel, 4)?.try_into().ok()?)) };
    let active_id = i32::from_le_bytes(at(&b.active, 0, 4)?.try_into().ok()?);
    let bin_step = u16_(&b.active, 4)?;
    let f = &b.fees;
    let fee = dad_num::bins::FeeParameters {
        base_factor: u16_(f, 0)?,
        filter_period: u16_(f, 2)?,
        decay_period: u16_(f, 4)?,
        reduction_factor: u16_(f, 6)?,
        variable_fee_control: u32_(f, 8)?,
        max_volatility_accumulator: u32_(f, 12)?,
        base_fee_power_factor: *at(f, 26, 1)?.first()?,
        volatility_accumulator: u32_(f, 32)?,
        volatility_reference: u32_(f, 36)?,
        index_reference: i32::from_le_bytes(at(f, 40, 4)?.try_into().ok()?),
        last_update_timestamp: i64::from_le_bytes(at(f, 48, 8)?.try_into().ok()?),
    };
    let now = Clock::get().ok()?.unix_timestamp;
    Some(BinsRead {
        pair: dad_num::bins::Pair {
            active_id,
            swap_for_y: b.swap_for_y,
            fee_on_input: b.fee_on_input,
            orders: b.orders,
            fees: dad_num::bins::Fees::at(&fee, bin_step, active_id, now)?,
        },
        arrays: b.arrays,
        most: b.most_bins,
    })
}

/// Kernel 2's reads: each term `±u64` (or `±i64`) at its offset, the
/// reserves summed, the caps apart.
#[inline(never)]
fn curve_of(accounts: &[AccountView], j: &JitSpec) -> Option<Curve> {
    let (mode, rates, rate_ppm) = j.curve()?;
    let mut sums = [0i128; 4];
    let mut capped = [false; 4];
    for t in j.terms() {
        let a = accounts.get(t.acct_ix as usize)?;
        let off = t.off as usize;
        let b: [u8; 8] = data(a).get(off..off + 8)?.try_into().ok()?;
        let v = if t.signed {
            i64::from_le_bytes(b) as i128
        } else {
            u64::from_le_bytes(b) as i128
        };
        // 0: the input reserve, 1: its cap, 2: the output reserve, 3: its cap.
        let at = (t.slot / 2) as usize;
        capped[at] = true;
        sums[at] += if t.neg { -v } else { v };
    }
    let u = |v: i128| u64::try_from(v).ok();
    let cap = |k: usize| {
        if capped[k] {
            u(sums[k])
        } else {
            Some(jit::NO_CAP)
        }
    };
    Some(Curve {
        x: u(sums[0])?,
        in_cap: cap(1)?,
        y: u(sums[2])?,
        out_cap: cap(3)?,
        mode,
        rates,
        rate_ppm,
    })
}

/// What candidate `c` pays for `a`, by its kernel: 0 where it does not
/// serve it.
#[inline(never)]
fn kernel_quote(
    c: &Cand,
    curve: &Option<Curve>,
    cl: &Option<Cl>,
    bins: &Option<BinsRead>,
    accounts: &[AccountView],
    a: u64,
) -> u64 {
    if let Some(k) = curve {
        return jit::curve_quote(k, a);
    }
    if let Some(b) = bins {
        let array = |k: usize| -> Option<&[u8]> {
            Some(data(accounts.get((*b.arrays.get(k)?)? as usize)?))
        };
        let n = b.arrays.iter().take_while(|a| a.is_some()).count();
        return dad_num::bins::exact_in(
            &b.pair,
            n,
            |k| i32::try_from(i64::from_le_bytes(array(k)?.get(8..16)?.try_into().ok()?)).ok(),
            |k, place| dad_num::bins::Bin::read(array(k)?, place),
            a,
            u32::from(b.most),
        )
        .unwrap_or(0);
    }
    match cl {
        Some(k) if k.tracked_out.is_some() => dad_num::cl::position_exact_in(
            &dad_num::cl::Position {
                sqrt_price: k.sqrt,
                liquidity: k.liquidity,
                fee_numerator: u64::from(c.fee_in_ppm.max(c.fee_out_ppm)),
                fee_on_input: c.fee_out_ppm == 0,
                a_to_b: k.a_to_b,
                min: k.lower,
                max: k.upper,
                tracked_out: k.tracked_out.unwrap_or(0),
            },
            a,
        )
        .unwrap_or(0),
        Some(k) => {
            let turn = dad_num::cl::Turn {
                sqrt_price: k.sqrt,
                liquidity: k.liquidity,
                fee_in: c.fee_in_ppm,
                fee_out: c.fee_out_ppm,
                a_to_b: k.a_to_b,
                lower: k.lower,
                upper: k.upper,
            };
            let mut crosses = [dad_num::cl::Cross {
                net: 0,
                lower: 0,
                upper: 0,
            }; JIT_WALK_TICKS];
            let mut n = 0;
            for x in k.crosses.iter().flatten() {
                crosses[n] = *x;
                n += 1;
            }
            dad_num::cl::walk_exact_in(&turn, &crosses[..n], a).unwrap_or(0)
        }
        None => jit::quote(c, a),
    }
}

/// **Price a group** at the step that opens it: read each candidate's
/// state now, and share `amount` among them: at equal marginal price where
/// every candidate is a constant product ([`jit::split`]), by sixteenths and
/// their halves otherwise ([`jit::split_fine`]). A candidate whose state cannot
/// be read is priced at nothing; a group none of whose candidates pays
/// anything is `LegRate` of its first step.
#[inline(never)]
fn price_group(
    v: &SwapView<'_>,
    accounts: &[AccountView],
    first: &Step<'_>,
    amount: u64,
) -> Result<Group, SwapError> {
    let mut cands = [Cand::default(); MAX_JIT_MEMBERS];
    let mut cls: [Option<Cl>; MAX_JIT_MEMBERS] = [None; MAX_JIT_MEMBERS];
    let mut curves: [Option<Curve>; MAX_JIT_MEMBERS] = [None; MAX_JIT_MEMBERS];
    let mut binss: [Option<BinsRead>; MAX_JIT_MEMBERS] = [None; MAX_JIT_MEMBERS];
    let mut n = 0usize;
    let mut max_legs = 1u8;
    let mut split_given = false;
    let mut all_cp = true;
    for s in v.steps().skip(first.index as usize) {
        if n == MAX_JIT_MEMBERS || s.src_ix != first.src_ix || s.dst_ix != first.dst_ix {
            break;
        }
        let Some(j) = (if s.n_preds > 0 { s.jit() } else { None }) else {
            break;
        };
        if n == 0 {
            max_legs = j.legs();
            split_given = j.split_shares();
        }
        cands[n].fee_in_ppm = j.fee_in_ppm;
        cands[n].fee_out_ppm = j.fee_out_ppm;
        if j.kernel == JIT_KERNEL_CURVE {
            all_cp = false;
            // Unreadable: priced at nothing, as a constant product of nothing.
            curves[n] = curve_of(accounts, &j);
            if curves[n].is_none() {
                cands[n] = Cand::default();
            }
        } else if j.kernel == JIT_KERNEL_BINS {
            all_cp = false;
            binss[n] = bins_of(accounts, &j);
            if binss[n].is_none() {
                cands[n] = Cand::default();
            }
        } else if j.kernel == JIT_KERNEL_CL {
            all_cp = false;
            cls[n] = cl_of(v, accounts, &j);
            if cls[n].is_none() {
                cands[n] = Cand::default();
            }
        } else if let (Some(x), Some(y)) = (
            reserve_of(accounts, &j, false),
            reserve_of(accounts, &j, true),
        ) {
            cands[n].x = x;
            cands[n].y = y;
        }
        n += 1;
    }
    let mut shares = [0u64; MAX_JIT_MEMBERS];
    // The split's shares, where the router gave them: the last literal.
    let given = if split_given {
        v.lits().last().map(|l| {
            let mut g = [0u64; MAX_JIT_MEMBERS];
            for (k, s) in g.iter_mut().enumerate() {
                *s = u64::from_le_bytes(l[8 * k..8 * k + 8].try_into().unwrap_or([0; 8]));
            }
            g
        })
    } else {
        None
    };
    let chosen = jit::choose(
        amount,
        &cands[..n],
        all_cp,
        max_legs,
        |i, a| kernel_quote(&cands[i], &curves[i], &cls[i], &binss[i], accounts, a),
        given.as_ref(),
        &mut shares,
    );
    if chosen.total == 0 && !chosen.as_split {
        return Err(LegRate(first.index));
    }
    let mut priced = [0u64; MAX_JIT_MEMBERS];
    if !chosen.as_split {
        for k in 0..n {
            if shares[k] > 0 {
                priced[k] = kernel_quote(
                    &cands[k], &curves[k], &cls[k], &binss[k], accounts, shares[k],
                );
            }
        }
    }
    Ok(Group {
        shares,
        priced,
        as_split: chosen.as_split,
        k: 0,
        n: n as u8,
        first: first.index,
        input: amount,
        took: 0,
        paid: 0,
        cap: u16::MAX,
    })
}

#[inline(never)]
pub fn run(
    v: &SwapView<'_>,
    accounts: &[AccountView],
    cfg: &ConfigView<'_>,
    users: &[Entry],
    p: &Prelude,
    w: &mut Work<'_>,
    ev: &mut EventWriter<'_>,
) -> Result<Outcome, SwapError> {
    // Charge an input fee before the first leg.

    if v.fee_on_input() {
        charge(v, accounts, &users[p.fee_entry], p.fee_in)?;
    }
    let payer = &accounts[0];
    let mut running = p.running;
    let mut slack = v.slack_budget_bps();

    let mut src_bal = 0u64;
    let mut last_out = 0u64;
    let mut grp: Option<Group> = None;
    for s in v.steps() {
        // Read the row again rather than retaining a loan of config data across CPI.

        let (program, max_slack, tag) = match s.kind {
            StepKind::Venue { slot } => {
                let row = live_row(cfg, slot)?;
                (Some(row.program_id()), row.max_slack_bps(), row.venue_id())
            }
            StepKind::Builtin(b) => (None, 0, builtin_tag(b)),
        };
        // 0. A JIT candidate (SPEC §4.6.1): the first of its group prices them
        // all and shares the running amount; each then runs on its share.
        let member = s.n_preds > 0 && s.jit().is_some();
        if member && !grp.as_ref().is_some_and(|g| g.k < g.n) {
            grp = Some(price_group(v, accounts, &s, running)?);
        }
        let (amount, priced) = match (&grp, member) {
            (Some(g), true) => (
                g.shares[g.k as usize],
                (!g.as_split).then_some(g.priced[g.k as usize]),
            ),
            _ => (running, None),
        };
        if member && amount == 0 {
            // No share: the candidate is not called.
            ev.set_step(
                s.index,
                StepRecord {
                    tag,
                    actual_in: 0,
                    actual_out: 0,
                },
            );
        } else {
            // 1. Prepare the venue instruction data and apply any patches.
            let ix_data: &[u8] = if s.n_patches == 0 {
                s.data
            } else {
                let d = patch(&s, amount, priced, slack.min(max_slack), w.buf)?;
                &w.buf[..d]
            };
            // 2. Evaluate entry predicates.
            if s.n_preds > 0 {
                preds_pre(&s, accounts, w.preds)?;
            }
            // 3. Snapshot leg balances.
            if s.index == 0 || member {
                src_bal = bal(accounts, s.src_ix)?;
            }
            let dst_pre = bal(accounts, s.dst_ix)?;
            // 4. Invoke the leg.
            match (s.kind, program) {
                (StepKind::Venue { .. }, Some(program)) => {
                    cpi::venue(accounts, program, s.cpi_metas(), ix_data, w.cpi)?
                }
                (StepKind::Builtin(BuiltinKind::UnwrapWsol), _) => {
                    let src = accounts
                        .get(s.src_ix as usize)
                        .ok_or(AccountIndexOutOfRange)?;
                    cpi::unwrap_wsol(src, payer, running);
                }
                (StepKind::Builtin(BuiltinKind::WrapSol), _) => {
                    let dst = accounts
                        .get(s.dst_ix as usize)
                        .ok_or(AccountIndexOutOfRange)?;
                    cpi::wrap_sol(payer, dst, running);
                }
                (StepKind::Venue { .. }, None) => return Err(VenueSlotMismatch),
            }
            // 5. Read balances again and measure the amounts moved.
            let src_post = bal(accounts, s.src_ix)?;
            let dst_post = bal(accounts, s.dst_ix)?;
            let actual_in = src_bal.saturating_sub(src_post);
            let actual_out = dst_post.saturating_sub(dst_pre);
            // 6. Evaluate exit predicates.
            if s.n_preds > 0 {
                preds_post(&s, accounts, w.preds)?;
            }
            ev.set_step(
                s.index,
                StepRecord {
                    tag,
                    actual_in,
                    actual_out,
                },
            );
            match (&mut grp, member) {
                (Some(g), true) => {
                    // A candidate's rate is held on its group as a whole, below.
                    g.took = g.took.saturating_add(actual_in);
                    g.paid = g.paid.saturating_add(actual_out);
                    g.cap = g.cap.min(max_slack);
                }
                _ => {
                    // 7. Hold the rate and charge any shortfall to the shared slack budget.
                    slack = leg_rate(
                        s.index, actual_in, actual_out, running, s.rate_num, s.rate_den, max_slack,
                        slack,
                    )?;
                    // 8. A builtin converts the asset without paying a venue fee.
                    running = if s.kind.is_builtin() {
                        actual_out.min(running)
                    } else {
                        actual_out
                    };
                    last_out = actual_out;
                    src_bal = dst_post;
                }
            }
        }
        // 9. The group's last candidate: its rate on what the candidates took
        // and paid together, one shortfall charged to the slack.
        if let (Some(g), true) = (&mut grp, member) {
            g.k += 1;
            if g.k == g.n {
                slack = leg_rate(
                    g.first, g.took, g.paid, g.input, s.rate_num, s.rate_den, g.cap, slack,
                )?;
                running = g.paid;
                last_out = g.paid;
                src_bal = bal(accounts, s.dst_ix)?;
            }
        }
    }
    // Charge any output fee after the last leg.

    let fee = if v.fee_present() && !v.fee_on_input() {
        let f = fee_of(last_out, v.fee_bps())?;
        charge(v, accounts, &users[p.fee_entry], f)?;
        f
    } else {
        p.fee_in
    };

    if v.emit_cu() {
        sys::log_cu();
    }
    Ok(Outcome {
        slack_left: slack,
        fee,
    })
}
