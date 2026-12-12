//! **A split folded into one `JIT` group** (SPEC §4.6.1).
//!
//! A split of two to four single-step routes on the same two legs is
//! built as usual, one `swap` instruction a route, each with its share
//! ([`crate::build`]). [`fold`] makes it one instruction whose steps are
//! the routes' steps as candidates of one group: the program prices them
//! all when it runs and shares the whole input among them as their pools
//! stand then. What the folded instruction holds the wallet to is what
//! the split's instructions held it to together: every claim on an
//! account is the sum of the split's claims on it, the least output the
//! sum of the floors, the group's rate the split's quoted rate. The
//! transaction names the same accounts, so it loads the same bytes; it
//! makes one call of the program where the split made several, and the
//! kernel prices each candidate within [`CU_MODEL`](dad_wire::budget::CU_MODEL)'s `pred_jit`.

use std::sync::Arc;

use dad_token::address::COMPUTE_BUDGET_PROGRAM;
use dad_venue::{AccountMeta, Address, Instruction, JitRead, JitReads};
use dad_wire::consts::{
    JIT_KERNEL_CL, JIT_KERNEL_CP, JIT_KERNEL_CURVE, MAX_JIT_MEMBERS, OPS_VER_JIT,
};
use dad_wire::encode::{StepSpec, SwapBuilder};
use dad_wire::jit::Cand;
use dad_wire::wire::{AcctMeta, Claim, JitSpec, Pred, StepKind};
use dad_wire::{SwapError, SwapView};

use dad_tx::wire::{self as tx_wire, Version};

use crate::{Built, Declined, Request};

/// **Why a split is not folded.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NotFolded {
    /// Fewer than two routes or more than [`MAX_JIT_MEMBERS`].
    Members(usize),
    /// A route is not one venue step of the `swap` program, or the
    /// routes do not cross the same two accounts.
    Shape(&'static str),
    /// A candidate's pool has no reads ([`dad_venue::Pool::jit`]), or one
    /// names an account its step does not.
    Reads(usize),
    /// The folded wire does not pass the program's checks, or names more
    /// accounts than one instruction holds.
    Wire(SwapError),
}

/// `a + b` of two claim bounds, `i64::MAX` the open end.
fn sum(a: i64, b: i64) -> i64 {
    if a == i64::MAX || b == i64::MAX {
        i64::MAX
    } else {
        a.saturating_add(b)
    }
}

/// **`built`, a split, folded into one group** (a route alone is a group
/// of one, priced by the program before it runs): `reads[i]` are where the
/// program reads the pool of route `i` (in the order of `built.swaps`),
/// `max_legs` how many candidates may take a share. The least output is
/// the split's (the sum of its floors), or `floor` where one is given: the
/// floor of the best route alone, for a group that picks one pool among
/// the split's (`max_legs` 1). The group's rate is that floor's, so the
/// route's claims are the minimum that binds. Everything else of the
/// transaction stays as built: the instructions before and after the
/// swaps, the compute and loaded bytes it declares.
pub fn fold(
    built: &Built,
    reads: &[JitReads],
    max_legs: u8,
    floor: Option<u64>,
) -> Result<Built, NotFolded> {
    let swaps: Vec<usize> = built.swaps.iter().map(|&at| usize::from(at)).collect();
    if swaps.is_empty() || swaps.len() > MAX_JIT_MEMBERS || reads.len() != swaps.len() {
        return Err(NotFolded::Members(swaps.len()));
    }
    let first = &built.instructions[swaps[0]];
    let mut accounts: Vec<AccountMeta> = first.accounts.clone();
    let mut out: Option<SwapBuilder> = None;
    let mut legs: Option<(Address, Address)> = None;
    // The literals of every route, each once, and the candidates' ranges.
    let mut lits: Vec<[u8; 32]> = Vec::new();
    let lit_of = |lits: &mut Vec<[u8; 32]>, l: &[u8; 32]| -> u8 {
        match lits.iter().position(|k| k == l) {
            Some(p) => p as u8,
            None => {
                lits.push(*l);
                (lits.len() - 1) as u8
            }
        }
    };
    for (n, &at) in swaps.iter().enumerate() {
        let ix = &built.instructions[at];
        if ix.program_id != first.program_id {
            return Err(NotFolded::Shape("the routes are not on one deploy"));
        }
        let view = SwapView::parse(&ix.data, ix.accounts.len()).map_err(NotFolded::Wire)?;
        let b = SwapBuilder::from_view(&view);
        if b.steps.len() != 1 || !matches!(b.steps[0].kind, StepKind::Venue { .. }) {
            return Err(NotFolded::Shape("a route of more than one venue step"));
        }
        if b.fee_bps != 0 {
            return Err(NotFolded::Shape("a route that charges a fee"));
        }
        // A candidate's share is not its route's amount: the program must
        // set its venue's minimum for the share, which it does only where
        // the step patches it (the config's row admits `HOP_MIN_OUT`).
        // Otherwise the minimum stays the route's, and a smaller share is
        // refused by the venue.
        if !b.steps[0]
            .patches
            .iter()
            .any(|p| p.source == dad_wire::wire::PatchSource::HopMinOut)
        {
            return Err(NotFolded::Shape(
                "a candidate whose minimum the program does not set",
            ));
        }
        // Where an account of this instruction is in the folded one.
        let mut at_of = |i: u8| place(&mut accounts, &ix.accounts[usize::from(i)]);
        let s = &b.steps[0];
        let mut step = StepSpec {
            src_ix: at_of(s.src_ix),
            dst_ix: at_of(s.dst_ix),
            metas: s
                .metas
                .iter()
                .map(|m| AcctMeta::new(at_of(m.index()), m.is_writable(), m.is_signer()))
                .collect(),
            preds: Vec::new(),
            ..s.clone()
        };
        for p in &s.preds {
            step.preds.push(match *p {
                Pred::Impact {
                    in_ix,
                    out_ix,
                    cap_bps,
                } => Pred::Impact {
                    in_ix: at_of(in_ix),
                    out_ix: at_of(out_ix),
                    cap_bps,
                },
                Pred::DataChanged { acct_ix, off, len } => Pred::DataChanged {
                    acct_ix: at_of(acct_ix),
                    off,
                    len,
                },
                Pred::PriceLimit {
                    off,
                    lo_lit,
                    hi_lit,
                } => Pred::PriceLimit {
                    off,
                    lo_lit: lit_of(&mut lits, &b.lits[usize::from(lo_lit)]),
                    hi_lit: lit_of(&mut lits, &b.lits[usize::from(hi_lit)]),
                },
                other => other,
            });
        }
        let claims: Vec<Claim> = b
            .claims
            .iter()
            .map(|c| Claim {
                acct_ix: at_of(c.acct_ix),
                ata: c.ata.map(|(mint, bump)| (at_of(mint), bump)),
                owner_lit_ix: c
                    .owner_lit_ix
                    .map(|o| lit_of(&mut lits, &b.lits[usize::from(o)])),
                ..*c
            })
            .collect();
        let leg_keys = (
            accounts[usize::from(step.src_ix)].pubkey,
            accounts[usize::from(step.dst_ix)].pubkey,
        );
        if *legs.get_or_insert(leg_keys) != leg_keys {
            return Err(NotFolded::Shape("the routes cross different accounts"));
        }
        // A concentrated candidate's range is a literal too.
        let mut range = [0u8; 32];
        if let Some(cl) = &reads[n].cl {
            range[..16].copy_from_slice(&cl.lower.to_le_bytes());
            range[16..].copy_from_slice(&cl.upper.to_le_bytes());
        }
        let lit = if reads[n].cl.is_some() {
            lit_of(&mut lits, &range)
        } else {
            0
        };
        // The walk's turns after each tick it may cross: their ranges too.
        let walk_lits: Vec<u8> = reads[n]
            .cl
            .iter()
            .flat_map(|cl| cl.crossings.iter())
            .map(|x| {
                let mut r = [0u8; 32];
                r[..16].copy_from_slice(&x.lower.to_le_bytes());
                r[16..].copy_from_slice(&x.upper.to_le_bytes());
                lit_of(&mut lits, &r)
            })
            .collect();
        let j = spec(&reads[n], max_legs, &step, &accounts, lit, &walk_lits)
            .ok_or(NotFolded::Reads(n))?;
        step.preds.push(Pred::Jit(j));
        match &mut out {
            None => {
                let mut f = b.clone();
                f.ops_ver = OPS_VER_JIT;
                f.claims = claims;
                f.steps = vec![step];
                out = Some(f);
            }
            Some(f) => {
                if b.flags != f.flags {
                    return Err(NotFolded::Shape("the routes' headers differ"));
                }
                f.amount_in = f.amount_in.saturating_add(b.amount_in);
                f.slack_budget_bps = f.slack_budget_bps.min(b.slack_budget_bps);
                f.deadline_unix = f.deadline_unix.min(b.deadline_unix);
                for c in claims {
                    match f.claims.iter_mut().find(|k| k.acct_ix == c.acct_ix) {
                        Some(k) => {
                            k.lo = sum(k.lo, c.lo);
                            k.hi = sum(k.hi, c.hi);
                        }
                        None => f.claims.push(c),
                    }
                }
                f.steps.push(step);
            }
        }
    }
    let mut f = out.ok_or(NotFolded::Members(0))?;
    // The split's shares, last, where the program is to weigh them.
    if max_legs & dad_wire::consts::JIT_SPLIT_SHARES != 0 {
        let mut given = [0u8; 32];
        for (k, &at) in swaps.iter().enumerate() {
            let ix = &built.instructions[at];
            let view = SwapView::parse(&ix.data, ix.accounts.len()).map_err(NotFolded::Wire)?;
            given[8 * k..8 * k + 8].copy_from_slice(&view.amount_in().to_le_bytes());
        }
        lits.push(given);
    }
    if lits.len() > dad_wire::consts::MAX_LITS {
        return Err(NotFolded::Shape("more literals than one instruction holds"));
    }
    f.lits = lits;
    // The least output: the destination's claim.
    let dst = f.steps[0].dst_ix;
    let min_return = match floor {
        Some(least) => {
            let claim = f
                .claims
                .iter_mut()
                .find(|c| c.acct_ix == dst && c.lo > 0)
                .ok_or(NotFolded::Shape("the split has no floor on its output"))?;
            claim.lo = i64::try_from(least).map_err(|_| NotFolded::Shape("a floor past an i64"))?;
            least
        }
        None => built.min_return,
    };
    // The group's rate: the floor's, or a route's own where it is lower (a
    // leg whose output pays a rent the build declares measures less than
    // it quotes), on every candidate.
    let (mut num, mut den) = dad_wire::amt32::rate(min_return, f.amount_in)
        .ok_or(NotFolded::Shape("the split pays nothing"))?;
    let value = |raw: u32| u128::from(dad_wire::amt32::decode(raw).unwrap_or(0));
    for s in &f.steps {
        let (n, d) = (s.rate_num_raw, s.rate_den_raw);
        // n/d < num/den, in whole products.
        if value(n) * value(den) < value(num) * value(d) {
            (num, den) = (n, d);
        }
    }
    for s in &mut f.steps {
        s.rate(num, den);
    }
    let data = f.try_build(accounts.len()).map_err(NotFolded::Wire)?;
    let folded = Instruction {
        program_id: first.program_id,
        accounts,
        data,
    };
    let mut instructions = Vec::with_capacity(built.instructions.len());
    for (i, ix) in built.instructions.iter().enumerate() {
        if i == swaps[0] {
            instructions.push(folded.clone());
        } else if !swaps.contains(&i) {
            instructions.push(ix.clone());
        }
    }
    // One call of the program in place of one a route: its own compute is
    // the group's envelope, the candidates' pricing in it, where the
    // split's was each route's.
    let none_len = |_: &Address| None;
    let none_mint = |_: &Address| None;
    let split_units: u32 = swaps
        .iter()
        .map(|&at| crate::envelope_units(&built.instructions[at], 0, &none_len, &none_mint))
        .fold(0u32, u32::saturating_add);
    let group_units = crate::envelope_units(&folded, 0, &none_len, &none_mint);
    let compute_units = built
        .compute_units
        .saturating_sub(split_units)
        .saturating_add(group_units);
    // A group whose pricing alone is past what a transaction computes is
    // not one to send.
    if compute_units > dad_tx::budget::COMPUTE_UNITS_MOST {
        return Err(NotFolded::Shape(
            "the group computes past a transaction's limit",
        ));
    }
    for ix in instructions.iter_mut() {
        if ix.program_id == COMPUTE_BUDGET_PROGRAM && ix.data.first() == Some(&2) {
            let mut data = vec![2u8];
            data.extend_from_slice(&compute_units.to_le_bytes());
            ix.data = data;
        }
    }
    let mut config = built.config;
    if config.compute_unit_limit.is_some() {
        config.compute_unit_limit = Some(compute_units);
    }
    let mut at = dad_search::route::Fixed::new();
    let _ = at.push(swaps[0] as u16);
    Ok(Built {
        instructions,
        swaps: at,
        min_return,
        compute_units,
        config,
        transaction: None,
        ..built.clone()
    })
}

/// **The folded transaction's bytes**, as [`crate::build`] writes a
/// route's: where `req` gives a blockhash, the message of `group`'s
/// instructions in `req`'s version, within the wire's limit; `None`
/// without one. [`fold`] leaves them out (it does not know the blockhash),
/// so a build that serves bytes writes them again here.
pub fn transaction(group: &Built, req: &Request<'_>) -> Result<Option<Vec<u8>>, Declined> {
    let Some(blockhash) = req.blockhash else {
        return Ok(None);
    };
    let unsigned = match req.version {
        Version::V1 => tx_wire::v1(&req.payer, &group.instructions, &blockhash, &group.config),
        Version::V0 => tx_wire::v0(&req.payer, &group.instructions, &blockhash),
    };
    unsigned
        .and_then(tx_wire::Unsigned::within_limit)
        .map(|u| Some(u.into_bytes()))
        .map_err(|_| Declined::WireLimit)
}

/// **What the program pays for the `JIT` group of `group`, as the accounts
/// stand**: the program's own pricing of a group (`exec.rs`, `price_group`)
/// run on the folded instruction, each account's bytes from `data`. The
/// candidates' reads as the wire names them; [`jit::split`](dad_wire::jit::split) where every
/// candidate is a constant product, otherwise the sharing of the build the
/// deploy runs (`sharing`: [`Sharing`]); each kernel's quote. `None` where the group's
/// instruction does not parse or the group is not its first step; `Some(0)`
/// where the program would price it at nothing, which it refuses
/// (`LegRate`). A router folds a split only where this pays what the split
/// was quoted: a share a candidate cannot take in its kernel (a turn of
/// concentrated liquidity that crosses a tick) is priced at nothing there.
pub fn priced(
    group: &Built,
    data: &dyn Fn(&Address) -> Option<Arc<[u8]>>,
    sharing: Sharing,
    now: i64,
) -> Option<u64> {
    priced_at(group, data, sharing, now, None)
}

/// How far past its input the group's kernels must serve for the router to
/// fold it, in quarters: none, since a build that weighs the split's shares
/// runs them where its kernels cannot price its own (it lands where the
/// split lands).
pub const FOLD_HEADROOM_QUARTERS: u64 = 0;

/// **Whether a router sends `group` in place of the split** that quoted
/// `split_out`: the program prices it, as the accounts stand, at that
/// quote and `cost_out` more at least (its sixteenths no worse than the
/// split's shares, and what it pays over the quote covering what its
/// compute costs past the split's, in output atoms), and
/// its kernels serve its input and a
/// quarter more ([`FOLD_HEADROOM_QUARTERS`]).
pub fn worth_folding(
    group: &Built,
    data: &dyn Fn(&Address) -> Option<Arc<[u8]>>,
    sharing: Sharing,
    now: i64,
    split_out: u64,
    cost_out: u64,
) -> bool {
    worth_folding_with(
        group,
        data,
        sharing,
        now,
        split_out,
        cost_out,
        FOLD_HEADROOM_QUARTERS,
    )
}

/// [`worth_folding`] with `quarters` of headroom in place of
/// [`FOLD_HEADROOM_QUARTERS`].
pub fn worth_folding_with(
    group: &Built,
    data: &dyn Fn(&Address) -> Option<Arc<[u8]>>,
    sharing: Sharing,
    now: i64,
    split_out: u64,
    cost_out: u64,
    quarters: u64,
) -> bool {
    let Some(pays) = priced(group, data, sharing, now) else {
        return false;
    };
    if pays < split_out.saturating_add(cost_out) {
        return false;
    }
    let input = group.amount_in;
    let more = input.saturating_add(input / 4 * quarters);
    priced_at(group, data, sharing, now, Some(more)).is_some_and(|p| p > 0)
}

/// **Each candidate's share of the group's input and what its kernel
/// prices it at**, as the program shares it: for a diagnosis.
pub fn shares(
    group: &Built,
    data: &dyn Fn(&Address) -> Option<Arc<[u8]>>,
    sharing: Sharing,
    now: i64,
) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    let _ = priced_into(group, data, sharing, now, None, Some(&mut out));
    out
}

/// **What `group`'s compute past `split`'s costs the trader, in atoms of
/// the output**: the units it declares past the split's at the
/// transaction's price a unit (nothing where the transaction pays its
/// priority as a total, which more units do not change), converted at the
/// split's quote where one side is wrapped SOL; `None` where neither is.
pub fn compute_cost_out(
    group: &Built,
    split: &Built,
    input: &Address,
    output: &Address,
) -> Option<u64> {
    let more = u128::from(group.compute_units.saturating_sub(split.compute_units));
    let lamports = more * u128::from(split.priority_micro_lamports) / 1_000_000;
    if lamports == 0 {
        return Some(0);
    }
    let sol = dad_token::address::WRAPPED_SOL_MINT;
    let out = if *output == sol {
        lamports
    } else if *input == sol {
        lamports * u128::from(split.amount_out) / u128::from(split.amount_in.max(1))
    } else {
        return None;
    };
    u64::try_from(out).ok()
}

/// [`priced`] of `amount` where one is given, of the group's input else.
fn priced_at(
    group: &Built,
    data: &dyn Fn(&Address) -> Option<Arc<[u8]>>,
    sharing: Sharing,
    now: i64,
    amount: Option<u64>,
) -> Option<u64> {
    priced_into(group, data, sharing, now, amount, None)
}

fn priced_into(
    group: &Built,
    data: &dyn Fn(&Address) -> Option<Arc<[u8]>>,
    sharing: Sharing,
    now: i64,
    amount: Option<u64>,
    mut detail: Option<&mut Vec<(u64, u64)>>,
) -> Option<u64> {
    let at = usize::from(*group.swaps.first()?);
    let ix = group.instructions.get(at)?;
    let view = SwapView::parse(&ix.data, ix.accounts.len()).ok()?;
    let bytes: Vec<Option<Arc<[u8]>>> = ix.accounts.iter().map(|m| data(&m.pubkey)).collect();
    let word = |acct: u8, off: u16, len: usize| -> Option<&[u8]> {
        let d = bytes.get(usize::from(acct))?.as_ref()?;
        d.get(usize::from(off)..usize::from(off) + len)
    };
    let u64_at = |acct: u8, off: u16| -> Option<u64> {
        Some(u64::from_le_bytes(word(acct, off, 8)?.try_into().ok()?))
    };
    let u128_at = |acct: u8, off: u16| -> Option<u128> {
        Some(u128::from_le_bytes(word(acct, off, 16)?.try_into().ok()?))
    };
    let bin_of = |arrays: &[Option<u8>; dad_wire::consts::JIT_BIN_ARRAYS],
                  pair: &dad_num::bins::Pair,
                  most: u32,
                  amount: u64|
     -> Option<u64> {
        let array = |k: usize| -> Option<&[u8]> {
            Some(bytes.get(usize::from((*arrays.get(k)?)?))?.as_ref()?)
        };
        let n = arrays.iter().take_while(|a| a.is_some()).count();
        dad_num::bins::exact_in(
            pair,
            n,
            |k| i32::try_from(i64::from_le_bytes(array(k)?.get(8..16)?.try_into().ok()?)).ok(),
            |k, place| dad_num::bins::Bin::read(array(k)?, place),
            amount,
            most,
        )
    };
    let lits: Vec<&[u8; 32]> = view.lits().collect();
    let mut steps = view.steps();
    let first = steps.next()?;
    if first.index != 0 {
        return None;
    }
    let mut cands = [Cand::default(); MAX_JIT_MEMBERS];
    let mut kernels: [Kernel; MAX_JIT_MEMBERS] = [Kernel::Cp; MAX_JIT_MEMBERS];
    let mut n = 0usize;
    let mut max_legs = 1u8;
    let mut split_given = false;
    let mut all_cp = true;
    for s in core::iter::once(first).chain(steps) {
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
            kernels[n] = match curve_of(&j, &u64_at) {
                Some(c) => Kernel::Curve(c),
                None => Kernel::Nothing,
            };
        } else if j.kernel == dad_wire::consts::JIT_KERNEL_BINS {
            all_cp = false;
            kernels[n] = match bins_of(&j, &word, now) {
                Some(b) => Kernel::Bins(b),
                None => Kernel::Nothing,
            };
        } else if j.kernel == JIT_KERNEL_CL {
            all_cp = false;
            kernels[n] = match cl_of(&j, &lits, &u64_at, &u128_at) {
                Some(c) => Kernel::Cl(c),
                None => Kernel::Nothing,
            };
        } else {
            let side = |out: bool| -> Option<u64> {
                let mut sum: i128 = 0;
                for t in j.terms().filter(|t| t.out_side == out) {
                    let v = i128::from(u64_at(t.acct_ix, t.off)?);
                    sum += if t.neg { -v } else { v };
                }
                u64::try_from(sum).ok()
            };
            if let (Some(x), Some(y)) = (side(false), side(true)) {
                cands[n].x = x;
                cands[n].y = y;
            }
        }
        n += 1;
    }
    if n == 0 {
        return None;
    }
    let amount = amount.unwrap_or(view.amount_in());
    let mut shares = [0u64; MAX_JIT_MEMBERS];
    let given = if split_given {
        lits.last().map(|l| {
            let mut g = [0u64; MAX_JIT_MEMBERS];
            for (k, s) in g.iter_mut().enumerate() {
                *s = u64::from_le_bytes(l[8 * k..8 * k + 8].try_into().unwrap_or([0; 8]));
            }
            g
        })
    } else {
        None
    };
    let total = match sharing {
        Sharing::Quarters => {
            if all_cp {
                dad_wire::jit::split(amount, &cands[..n], max_legs, &mut shares)
            } else {
                dad_wire::jit::split_any(
                    amount,
                    n,
                    max_legs,
                    |i, a| kernel_quote(&cands[i], &kernels[i], a, &bin_of),
                    &mut shares,
                )
            }
        }
        Sharing::Sixteenths => {
            let chosen = dad_wire::jit::choose(
                amount,
                &cands[..n],
                all_cp,
                max_legs,
                |i, a| kernel_quote(&cands[i], &kernels[i], a, &bin_of),
                given.as_ref(),
                &mut shares,
            );
            chosen.total
        }
    };
    if let Some(d) = detail.as_mut() {
        for (i, &sh) in shares.iter().enumerate().take(n) {
            let q = if sh == 0 {
                0
            } else {
                kernel_quote(&cands[i], &kernels[i], sh, &bin_of)
            };
            d.push((sh, q));
        }
    }
    Some(total)
}

/// **How the program shares a group's input among candidates that are not
/// all constant products**, by the build it runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sharing {
    /// The best candidate alone, or the best two at quarters
    /// ([`dad_wire::jit::split_any`]): the build `f0f88aed`.
    Quarters,
    /// By sixteenths and their halves ([`dad_wire::jit::split_fine`]): the
    /// builds after it.
    Sixteenths,
}

/// A candidate's kernel, read.
#[derive(Clone, Copy)]
enum Kernel {
    Cp,
    Curve(dad_wire::jit::Curve),
    Cl(ClRead),
    Bins(BinsRead),
    /// Unreadable: priced at nothing.
    Nothing,
}

/// A kernel 4 candidate's quote of an amount, its arrays read where the
/// group's instruction names them.
type BinsQuote<'a> = dyn Fn(
        &[Option<u8>; dad_wire::consts::JIT_BIN_ARRAYS],
        &dad_num::bins::Pair,
        u32,
        u64,
    ) -> Option<u64>
    + 'a;

#[derive(Clone, Copy)]
struct BinsRead {
    pair: dad_num::bins::Pair,
    arrays: [Option<u8>; dad_wire::consts::JIT_BIN_ARRAYS],
    most: u8,
}

#[derive(Clone, Copy)]
struct ClRead {
    sqrt: u128,
    liquidity: u128,
    a_to_b: bool,
    lower: u128,
    upper: u128,
    tracked_out: Option<u64>,
    crosses: [Option<dad_num::cl::Cross>; dad_wire::consts::JIT_WALK_TICKS],
}

/// Kernel 4's reads, as the program reads them ([`dad_num::bins`]).
fn bins_of<'a>(
    j: &JitSpec,
    word: &dyn Fn(u8, u16, usize) -> Option<&'a [u8]>,
    now: i64,
) -> Option<BinsRead> {
    let b = j.bins()?;
    let at = |t: &dad_wire::wire::JitTerm, rel: u16, len: usize| {
        word(t.acct_ix, t.off.checked_add(rel)?, len)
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

fn curve_of(j: &JitSpec, u64_at: &dyn Fn(u8, u16) -> Option<u64>) -> Option<dad_wire::jit::Curve> {
    let (mode, rates, rate_ppm) = j.curve()?;
    let mut sums = [0i128; 4];
    let mut capped = [false; 4];
    for t in j.terms() {
        let raw = u64_at(t.acct_ix, t.off)?;
        let v = if t.signed {
            i128::from(raw as i64)
        } else {
            i128::from(raw)
        };
        let at = usize::from(t.slot / 2);
        capped[at] = true;
        sums[at] += if t.neg { -v } else { v };
    }
    let u = |v: i128| u64::try_from(v).ok();
    let cap = |k: usize| {
        if capped[k] {
            u(sums[k])
        } else {
            Some(dad_wire::jit::NO_CAP)
        }
    };
    Some(dad_wire::jit::Curve {
        x: u(sums[0])?,
        in_cap: cap(1)?,
        y: u(sums[2])?,
        out_cap: cap(3)?,
        mode,
        rates,
        rate_ppm,
    })
}

fn cl_of(
    j: &JitSpec,
    lits: &[&[u8; 32]],
    u64_at: &dyn Fn(u8, u16) -> Option<u64>,
    u128_at: &dyn Fn(u8, u16) -> Option<u128>,
) -> Option<ClRead> {
    let (sqrt, liquidity, lit, a_to_b) = j.cl()?;
    let range = lits.get(usize::from(lit))?;
    let half = |at: usize| -> Option<u128> {
        Some(u128::from_le_bytes(
            range.get(at..at + 16)?.try_into().ok()?,
        ))
    };
    let tracked_out = match j.cl_position() {
        Some(t) => Some(u64_at(t.acct_ix, t.off)?),
        None => None,
    };
    let mut crosses = [None; dad_wire::consts::JIT_WALK_TICKS];
    for (n, (t, lit)) in j.cl_walk().enumerate() {
        let net = u128_at(t.acct_ix, t.off)? as i128;
        let r = lits.get(usize::from(lit))?;
        let half = |at: usize| -> Option<u128> {
            Some(u128::from_le_bytes(r.get(at..at + 16)?.try_into().ok()?))
        };
        crosses[n] = Some(dad_num::cl::Cross {
            net,
            lower: half(0)?,
            upper: half(16)?,
        });
    }
    Some(ClRead {
        crosses,
        sqrt: u128_at(sqrt.acct_ix, sqrt.off)?,
        liquidity: u128_at(liquidity.acct_ix, liquidity.off)?,
        a_to_b,
        lower: half(0)?,
        upper: half(16)?,
        tracked_out,
    })
}

fn kernel_quote(c: &Cand, k: &Kernel, a: u64, bin_of: &BinsQuote<'_>) -> u64 {
    match k {
        Kernel::Cp => dad_wire::jit::quote(c, a),
        Kernel::Nothing => 0,
        Kernel::Bins(b) => bin_of(&b.arrays, &b.pair, u32::from(b.most), a).unwrap_or(0),
        Kernel::Curve(curve) => dad_wire::jit::curve_quote(curve, a),
        Kernel::Cl(k) => match k.tracked_out {
            Some(tracked_out) => dad_num::cl::position_exact_in(
                &dad_num::cl::Position {
                    sqrt_price: k.sqrt,
                    liquidity: k.liquidity,
                    fee_numerator: u64::from(c.fee_in_ppm.max(c.fee_out_ppm)),
                    fee_on_input: c.fee_out_ppm == 0,
                    a_to_b: k.a_to_b,
                    min: k.lower,
                    max: k.upper,
                    tracked_out,
                },
                a,
            )
            .unwrap_or(0),
            None => {
                let crosses: Vec<dad_num::cl::Cross> =
                    k.crosses.iter().flatten().copied().collect();
                dad_num::cl::walk_exact_in(
                    &dad_num::cl::Turn {
                        sqrt_price: k.sqrt,
                        liquidity: k.liquidity,
                        fee_in: c.fee_in_ppm,
                        fee_out: c.fee_out_ppm,
                        a_to_b: k.a_to_b,
                        lower: k.lower,
                        upper: k.upper,
                    },
                    &crosses,
                    a,
                )
                .unwrap_or(0)
            }
        },
    }
}

/// Where `meta` is among `accounts`, added at the end where it is not,
/// with the privileges of both.
fn place(accounts: &mut Vec<AccountMeta>, meta: &AccountMeta) -> u8 {
    match accounts.iter().position(|m| m.pubkey == meta.pubkey) {
        Some(p) => {
            accounts[p].is_writable |= meta.is_writable;
            accounts[p].is_signer |= meta.is_signer;
            p as u8
        }
        None => {
            accounts.push(meta.clone());
            (accounts.len() - 1) as u8
        }
    }
}

/// The `JIT` predicate of a candidate: its fees and its reads as indexes
/// of the folded instruction, each among the step's own accounts.
fn spec(
    r: &JitReads,
    max_legs: u8,
    step: &StepSpec,
    accounts: &[AccountMeta],
    lit: u8,
    walk_lits: &[u8],
) -> Option<JitSpec> {
    let mut j = JitSpec {
        kernel: JIT_KERNEL_CP,
        max_legs,
        fee_in_ppm: r.fee_in_ppm,
        fee_out_ppm: r.fee_out_ppm,
        terms: [0; dad_wire::consts::JIT_TERMS * dad_wire::consts::JIT_TERM_BYTES],
    };
    let index = |t: &JitRead| -> Option<u8> {
        let p = accounts.iter().position(|m| m.pubkey == t.account)? as u8;
        step.metas[1..].iter().any(|m| m.index() == p).then_some(p)
    };
    if let Some(c) = &r.curve {
        j.set_curve(c.mode, c.rates, c.rate_ppm);
        for (at, terms) in [
            (0, &c.input),
            (2, &c.in_cap),
            (4, &c.output),
            (6, &c.out_cap),
        ] {
            if terms.len() > 2 {
                return None;
            }
            for (k, t) in terms.iter().enumerate() {
                if t.signed {
                    j.set_signed_term(at + k, index(t)?, t.neg, t.off);
                } else {
                    j.set_term(at + k, index(t)?, t.neg, t.off);
                }
            }
        }
        if c.input.is_empty() || c.output.is_empty() {
            return None;
        }
        return Some(j);
    }
    if let Some(b) = &r.bins {
        if b.arrays.is_empty() || b.arrays.len() > dad_wire::consts::JIT_BIN_ARRAYS {
            return None;
        }
        let term = |t: &JitRead| -> Option<dad_wire::wire::JitTerm> {
            Some(dad_wire::wire::JitTerm {
                slot: 0,
                out_side: false,
                acct_ix: index(t)?,
                neg: false,
                signed: false,
                off: t.off,
            })
        };
        let mut arrays = [None; dad_wire::consts::JIT_BIN_ARRAYS];
        for (n, key) in b.arrays.iter().enumerate() {
            arrays[n] = Some(index(&JitRead {
                account: *key,
                neg: false,
                off: 0,
                signed: false,
            })?);
        }
        j.set_bins(&dad_wire::wire::JitBins {
            active: term(&b.active)?,
            fees: term(&b.fees)?,
            arrays,
            swap_for_y: b.swap_for_y,
            fee_on_input: b.fee_on_input,
            orders: b.orders,
            most_bins: b.most_bins,
        });
        return Some(j);
    }
    if let Some(cl) = &r.cl {
        j.kernel = JIT_KERNEL_CL;
        let sqrt = (index(&cl.sqrt_price)?, cl.sqrt_price.off);
        let liquidity = (index(&cl.liquidity)?, cl.liquidity.off);
        j.set_cl(sqrt, liquidity, lit, cl.a_to_b);
        if let Some(t) = &cl.tracked_out {
            j.set_cl_position((index(t)?, t.off));
        }
        if !cl.crossings.is_empty() {
            if cl.tracked_out.is_some() || cl.crossings.len() > dad_wire::consts::JIT_WALK_TICKS {
                return None;
            }
            // A tick whose array the step does not name: the one turn.
            let ticks: Option<Vec<_>> = cl
                .crossings
                .iter()
                .zip(walk_lits)
                .map(|(x, &l)| Some(((index(&x.net)?, x.net.off), l)))
                .collect();
            if let Some(ticks) = ticks {
                j.set_cl_walk(&ticks);
            }
        }
        return Some(j);
    }
    if r.input.is_empty() || r.output.is_empty() || r.input.len() > 4 || r.output.len() > 4 {
        return None;
    }
    for (k, t) in r.input.iter().enumerate() {
        j.set_term(k, index(t)?, t.neg, t.off);
    }
    for (k, t) in r.output.iter().enumerate() {
        j.set_term(4 + k, index(t)?, t.neg, t.off);
    }
    Some(j)
}
