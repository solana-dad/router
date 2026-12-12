//! **The least input for an output, on one pool**: what a leg of an
//! exact-out route asks of the mint before it.
//!
//! - A pool whose module prices the venue's pinned-output instruction on
//!   that side ([`Pool::quotes_exact_out`](dad_venue::Pool::quotes_exact_out))
//!   is quoted once, in [`Mode::ExactOut`]: what that instruction takes.
//! - Any other pool is searched on its exact-in quotes, at the walk of the
//!   route, for **the smallest input whose quote reaches the output**:
//!   from the pool's spot answer for the output
//!   ([`Pool::at_spot`](dad_venue::Pool::at_spot), [`Mode::ExactOut`]),
//!   which by contract is what the output would cost if the swap did not
//!   move the price, a bracket around the answer, then a chord towards it
//!   with bisection as a safeguard. At most [`INVERT_QUOTES`] module calls,
//!   the spot answer among them; each is a unit of the ask's work
//!   ([`super::work`]), and a quote the ask already holds costs nothing.
//!
//! What the search answers is an input whose exact-in quote reaches the
//! output, and one atom less does not, where the calls close the bracket
//! to an atom; where they do not, the least input seen to reach it. An
//! output no input reaches within the calls is `no_depth`. A quote that
//! refuses for depth under an input that reaches is an input too small
//! (an output that rounds to nothing); over an input that pays something
//! short of the output, one too large.
//!
//! An inversion is kept for the ask by its pool, its output, the amount
//! and the walk ([`Inversions`]), as a quote is.

use dad_venue::{Address, Mode, Query, Refusal, Walk};

use super::gate;
use super::kept::Kept;
use super::price::{Key, Paid, Priced, Pricer, Refused};
use super::Unpriced;
use crate::market::{Market, MintId, Pinned, PoolId};

/// **The most module calls one inversion makes**: the spot answer, and the
/// exact-in quotes of the bracket and the chord.
pub const INVERT_QUOTES: u32 = 24;

/// **The inversions of one ask**, cleared for each and never freed: each
/// kept by its pool, its output, the amount and the walk, as a price is
/// by its input.
#[derive(Debug, Default)]
pub(super) struct Inversions {
    known: Kept<Key, Result<Priced, Refused>>,
}

impl Inversions {
    pub(super) fn clear(&mut self) {
        self.known.clear();
    }

    /// The bytes the table holds, at its capacity.
    pub(super) fn held(&self) -> usize {
        self.known.held()
    }
}

/// One unit of work: counted where the cap does not hold, taken where it
/// does.
fn take<M: Market>(p: &mut Pricer<'_, M>) -> bool {
    if p.capped {
        p.work.take()
    } else {
        p.work.spend();
        true
    }
}

/// **The least input `pool` takes for `amount` of `output`** (the mint
/// `out`), from the mint `from` of its other side, on the arrays `walk`
/// names: priced as a quote is ([`Priced`]), its `out` the input and its
/// `output` the input's mint, the fee and the turns those of the swap
/// that input makes. `None` where the work is spent.
#[expect(
    clippy::too_many_arguments,
    reason = "a leg's pool, its two mints, the amount and the walk, and where they are kept"
)]
pub(super) fn invert<M: Market>(
    p: &mut Pricer<'_, M>,
    memo: &mut Inversions,
    pool: PoolId,
    out: MintId,
    output: Address,
    from: MintId,
    amount: u64,
    walk: Walk,
) -> Option<Result<Priced, Refused>> {
    let key = Key {
        pool,
        input: out,
        amount,
        walk: walk.0,
    };
    if let Some(known) = memo.known.get(&key) {
        return Some(*known);
    }
    let answer = match solve(p, pool, (out, output), from, amount, walk)? {
        Ok(priced) => Ok(priced),
        Err(why) => Err(p.prices.refuse(why)),
    };
    memo.known.insert(key, answer);
    Some(answer)
}

/// What an inversion a run ahead tells is of, beside the exact-in price of
/// the same pool, mint, amount and walk: no walk names so many arrays.
const BACK: u8 = 0x80;

/// [`invert`], not kept. An exact-out quote told by a run ahead is spent
/// as one made.
fn solve<M: Market>(
    p: &mut Pricer<'_, M>,
    pool: PoolId,
    (out, output): (MintId, Address),
    from: MintId,
    amount: u64,
    walk: Walk,
) -> Option<Result<Priced, Unpriced>> {
    let key = Key {
        pool,
        input: out,
        amount,
        walk: walk.0 | BACK,
    };
    if let Some(told) = p.role.take(&key, &output) {
        if !take(p) {
            return None;
        }
        return Some(told.map(|(paid, order, cost)| Priced {
            pool,
            order,
            out: cost,
            at: p.prices.say(paid),
        }));
    }
    if p.role.left() {
        return None;
    }
    let m = p.m;
    let Some(pin) = m.pool(pool) else {
        return Some(Err(Unpriced::Refused(Refusal::Degenerate(
            "the market no longer holds the pool",
        ))));
    };
    let held = pin.held();
    if let Err(why) = gate::admits(held.status) {
        return Some(Err(why));
    }
    let Some(input) = held.pool.pair().other(&output).map(|side| side.mint) else {
        return Some(Err(Unpriced::Refused(Refusal::NotThePool)));
    };
    if amount == 0 {
        return Some(Err(Unpriced::Refused(Refusal::Degenerate(
            "an amount of zero",
        ))));
    }
    if !held.pool.quotes_exact_out(&input) {
        return search(p, pool, (from, input), out, amount, walk);
    }
    if !take(p) {
        return None;
    }
    let quoted = held.pool.quote(&Query {
        accounts: held.accounts,
        clock: p.clock,
        input,
        amount,
        mode: Mode::ExactOut,
        walk,
    });
    let told = match quoted {
        Ok(quoted) if quoted.amount > 0 => {
            let paid = Paid {
                output: input,
                key: held.key,
                fee_mint: quoted.fee_mint,
                fee_amount: quoted.fee_amount,
                state_slot: held.state_slot,
                from: out,
                walk_steps: quoted.walk_steps,
                venue: held.venue,
            };
            Ok((paid, held.order, quoted.amount))
        }
        Ok(_) => Err(Unpriced::Refused(Refusal::Degenerate(
            "a pinned output that costs nothing",
        ))),
        Err(refusal) => Err(Unpriced::Refused(refusal)),
    };
    p.role.tell(&key, &output, &told);
    Some(told.map(|(paid, order, cost)| Priced {
        pool,
        order,
        out: cost,
        at: p.prices.say(paid),
    }))
}

/// What one exact-in quote of the search says of an input.
enum Probe {
    /// It reaches the output, priced so.
    Reaches(Priced),
    /// It pays this much, short of the output.
    Short(u64),
    /// The pool refused it for depth: too small or too large, as the
    /// inputs around it say.
    NoDepth,
}

/// The search's state: what it knows of the inputs it quoted.
struct Bracket {
    /// The largest input known not to reach, and what it pays: zero for
    /// none, which pays nothing.
    lo: u64,
    paid_lo: u64,
    /// The least input known to reach, and its quote.
    hi: Option<(u64, Priced)>,
    /// The least input refused for depth over one that pays: no input
    /// from it on is filled.
    fence: Option<u64>,
    /// The module calls made.
    calls: u32,
}

/// **The smallest input of `input` (the mint `from`) whose exact-in quote
/// on `pool` reaches `amount`**: see the [module](self).
fn search<M: Market>(
    p: &mut Pricer<'_, M>,
    pool: PoolId,
    (from, input): (MintId, Address),
    out: MintId,
    amount: u64,
    walk: Walk,
) -> Option<Result<Priced, Unpriced>> {
    let spot = match p.at_spot(pool, from, input, amount, Mode::ExactOut)? {
        Ok(spot) => spot,
        Err(refusal) => return Some(Err(Unpriced::Refused(refusal))),
    };
    let mut b = Bracket {
        lo: 0,
        paid_lo: 0,
        hi: None,
        fence: None,
        calls: 1,
    };
    // One quote of `x`: what it says, or why the inversion stops.
    let mut probe = |b: &mut Bracket, x: u64| -> Option<Result<Probe, Unpriced>> {
        b.calls += 1;
        Some(match p.quote(pool, from, input, x, walk)? {
            Ok(priced) if priced.out >= amount => Ok(Probe::Reaches(priced)),
            Ok(priced) => Ok(Probe::Short(priced.out)),
            Err(why) => match p.prices.why(why) {
                Unpriced::Refused(Refusal::NoDepth) => Ok(Probe::NoDepth),
                why => Err(why.clone()),
            },
        })
    };
    let no_depth = || Some(Err(Unpriced::Refused(Refusal::NoDepth)));

    // The first input is the spot answer. Refused for depth with nothing
    // known around it, twice as much is read: an input over it that pays
    // says it was too small. Refused again, the inputs under it are read,
    // halving, until one pays: under an input that pays, it was too large;
    // where none pays, both were too small.
    let first = spot.max(1);
    match probe(&mut b, first)? {
        Err(why) => return Some(Err(why)),
        Ok(Probe::Reaches(priced)) => b.hi = Some((first, priced)),
        Ok(Probe::Short(paid)) => (b.lo, b.paid_lo) = (first, paid),
        Ok(Probe::NoDepth) => {
            let twice = first.saturating_mul(2);
            match probe(&mut b, twice)? {
                Err(why) => return Some(Err(why)),
                Ok(Probe::Reaches(priced)) => {
                    b.lo = first;
                    b.hi = Some((twice, priced));
                }
                Ok(Probe::Short(paid)) => (b.lo, b.paid_lo) = (twice, paid),
                Ok(Probe::NoDepth) => {
                    let mut x = first / 2;
                    loop {
                        if x == 0 {
                            b.lo = twice;
                            break;
                        }
                        if b.calls >= INVERT_QUOTES {
                            return no_depth();
                        }
                        match probe(&mut b, x)? {
                            Err(why) => return Some(Err(why)),
                            Ok(Probe::Reaches(priced)) => {
                                b.hi = Some((x, priced));
                                break;
                            }
                            Ok(Probe::Short(paid)) => {
                                (b.lo, b.paid_lo) = (x, paid);
                                if paid > 0 {
                                    b.fence = Some(first);
                                }
                                break;
                            }
                            Ok(Probe::NoDepth) => x /= 2,
                        }
                    }
                }
            }
        }
    }

    // Up, until an input reaches: from what the largest short input pays,
    // twice the step its own rate says is left, and twice again after each
    // input that falls short, so that the steps pass the answer however
    // concave the pool; doubling where it paid nothing; never to the
    // fence.
    let mut boost: u128 = 2;
    while b.hi.is_none() {
        if b.calls >= INVERT_QUOTES {
            return no_depth();
        }
        let step = if b.paid_lo > 0 {
            let wanted = (u128::from(b.lo) * u128::from(amount)).div_ceil(u128::from(b.paid_lo));
            wanted
                .saturating_sub(u128::from(b.lo))
                .saturating_mul(boost)
                .max(1)
        } else {
            u128::from(b.lo).max(1)
        };
        let mut x = u64::try_from(u128::from(b.lo).saturating_add(step)).unwrap_or(u64::MAX);
        if let Some(fence) = b.fence {
            if fence - b.lo <= 1 {
                return no_depth();
            }
            x = x.min(b.lo + (fence - b.lo) / 2);
        }
        if x <= b.lo {
            return no_depth();
        }
        match probe(&mut b, x)? {
            Err(why) => return Some(Err(why)),
            Ok(Probe::Reaches(priced)) => b.hi = Some((x, priced)),
            Ok(Probe::Short(paid)) => {
                (b.lo, b.paid_lo) = (x, paid);
                boost = boost.saturating_mul(2);
            }
            Ok(Probe::NoDepth) if b.paid_lo > 0 => b.fence = Some(x),
            Ok(Probe::NoDepth) => (b.lo, b.paid_lo) = (x, 0),
        }
    }

    // Down, to the least: the chord between the two ends towards the
    // output less half an atom, an end that stays twice drawn half way to
    // the output, and bisection where the chord is flat or lands on an
    // end's step.
    let Some((mut hi, mut best)) = b.hi else {
        return no_depth();
    };
    let target = u128::from(amount);
    let (mut paid_lo, mut paid_hi) = (u128::from(b.paid_lo), u128::from(best.out));
    let (mut a, mut c) = (paid_lo, paid_hi);
    let mut lo = b.lo;
    let mut moved_hi: Option<bool> = None;
    let mut flat = false;
    while hi - lo > 1 && b.calls < INVERT_QUOTES {
        let width = hi - lo;
        let half = lo + width / 2;
        let x = if flat || paid_hi - paid_lo <= 2 || c <= a {
            half
        } else {
            (2 * target - 1 - 2 * a)
                .checked_mul(u128::from(width))
                .map_or(half, |n| {
                    let at = u128::from(lo) + n.div_ceil(2 * (c - a));
                    u64::try_from(at).unwrap_or(hi).clamp(lo + 1, hi - 1)
                })
        };
        let (was_lo, was_hi) = (paid_lo, paid_hi);
        let paid = match probe(&mut b, x)? {
            Err(why) => return Some(Err(why)),
            Ok(Probe::Reaches(priced)) => {
                (hi, best) = (x, priced);
                paid_hi = u128::from(priced.out);
                c = paid_hi;
                if moved_hi == Some(true) {
                    a = target - (target - a).div_ceil(2);
                }
                moved_hi = Some(true);
                paid_hi
            }
            // Under an input that reaches, a refusal for depth is an
            // output that rounds to nothing.
            Ok(short) => {
                paid_lo = match short {
                    Probe::Short(paid) => u128::from(paid),
                    _ => 0,
                };
                lo = x;
                a = paid_lo;
                if moved_hi == Some(false) {
                    c = target + (c - target) / 2;
                }
                moved_hi = Some(false);
                paid_lo
            }
        };
        flat = paid == was_lo || paid == was_hi;
    }
    // The swap of the least input, as the leg walked back says it.
    let paid = Paid {
        output: input,
        from: out,
        ..*p.prices.paid(&best)
    };
    Some(Ok(Priced {
        out: hi,
        at: p.prices.say(paid),
        ..best
    }))
}

#[cfg(test)]
mod tests {
    use super::super::quote::kit::{self, mint, Kit};
    use super::*;

    use dad_testkit::curve::CurveState;
    use dad_testkit::CLOCK;

    use crate::market::memory::MemoryMarket;
    use crate::route::work::Work;
    use crate::route::{price::Prices, Ask};

    const E12: u64 = 1_000_000_000_000;

    /// What `amount` of `input` pays on `pool`, exact in, at `walk`.
    fn pays(market: &MemoryMarket, pool: PoolId, input: Address, amount: u64, walk: Walk) -> u64 {
        let pin = market.pool(pool).unwrap();
        let held = pin.held();
        held.pool
            .quote(&Query {
                accounts: held.accounts,
                clock: &CLOCK,
                input,
                amount,
                mode: Mode::ExactIn,
                walk,
            })
            .map_or(0, |quoted| quoted.amount)
    }

    /// The inversion of `pool` for `amount` of `output`, from `input`,
    /// and the work it spent.
    fn inverted(
        market: &MemoryMarket,
        pool: Address,
        input: Address,
        output: Address,
        amount: u64,
        walk: Walk,
    ) -> (Result<(Priced, Address), Unpriced>, u32) {
        let ask: Ask = kit::ask(input, output, amount, 1);
        let mut work = Work::new(&ask);
        let mut prices = Prices::default();
        let mut p = Pricer {
            m: market,
            clock: &CLOCK,
            prices: &mut prices,
            work: &mut work,
            capped: false,
            role: super::super::ahead::Role::Alone,
        };
        let answer = invert(
            &mut p,
            &mut Inversions::default(),
            kit::pool_id(market, pool),
            kit::id(market, output),
            output,
            kit::id(market, input),
            amount,
            walk,
        )
        .unwrap();
        let answer = match answer {
            Ok(priced) => Ok((priced, p.prices.paid(&priced).output)),
            Err(why) => Err(p.prices.why(why).clone()),
        };
        drop(p);
        (answer, work.spent())
    }

    /// **The least input that reaches the output**, on a pool searched on
    /// its exact-in quotes (a curve's sale, a walking pool) and on a pool
    /// that pins its output (its own exact-out quote): it reaches, an atom
    /// less does not, it is never under the pool's spot answer for the
    /// output, and a search spends at most its calls.
    #[test]
    fn an_inversion_is_the_least_input_that_reaches_the_output() {
        let s = kit::hubs()[0];
        let (coin, x) = (mint("coin"), mint("x"));
        let mut kit = Kit::default();
        let curve = kit.curve(
            coin,
            CurveState {
                real_quote: 20_000_000_000,
                virtual_quote: 45_000_000_000,
                ..CurveState::LAUNCH
            },
        );
        let walking = kit.walk(x, s);
        let vaults = kit.pool(x, coin, [E12, 3 * E12], 30);
        let market = kit.market();
        let cases = [
            // A sale on the curve, searched.
            (curve, coin, s, 1_234_567_891, Walk(20), false),
            (curve, coin, s, 1, Walk(20), false),
            (curve, coin, s, 15_000_000_000, Walk(20), false),
            // A walking pool both ways, searched.
            (walking, x, s, 3_000_000, Walk(12), false),
            (walking, s, x, 3_000_000, Walk(12), false),
            // A pool that pins its output: its own quote.
            (vaults, x, coin, 777_777_777, Walk(12), true),
        ];
        for (pool, input, output, amount, walk, pins) in cases {
            let (answer, spent) = inverted(&market, pool, input, output, amount, walk);
            let (priced, pays_in) = answer.unwrap_or_else(|why| panic!("{pool} {amount}: {why:?}"));
            let need = priced.out;
            assert_eq!(pays_in, input);
            let id = kit::pool_id(&market, pool);
            if pins {
                assert_eq!(spent, 1);
                continue;
            }
            assert!(spent <= INVERT_QUOTES, "{spent}");
            // The least, by a bisection with no limit.
            let (mut lo, mut hi) = (0u64, need);
            while hi - lo > 1 {
                let mid = lo + (hi - lo) / 2;
                if pays(&market, id, input, mid, walk) >= amount {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            let least = hi;
            assert!(
                pays(&market, id, input, need, walk) >= amount,
                "{pool} {amount}"
            );
            if spent < INVERT_QUOTES {
                assert_eq!(need, least, "{pool} {amount}");
            } else {
                // The calls ran out inside one atom of the output: no more
                // over the least than what an atom of the output costs.
                assert!(
                    need - least <= least / amount,
                    "{pool} {amount}: {need} {least}"
                );
            }
            let pin = market.pool(id).unwrap();
            let held = pin.held();
            let spot = held
                .pool
                .at_spot(&Query {
                    accounts: held.accounts,
                    clock: &CLOCK,
                    input,
                    amount,
                    mode: Mode::ExactOut,
                    walk: Walk::WIDEST,
                })
                .unwrap();
            assert!(need >= spot, "{pool}: {need} under the spot answer {spot}");
        }
        // An output past what the curve holds: no input reaches it.
        let (answer, spent) = inverted(&market, curve, coin, s, 30_000_000_000, Walk(20));
        assert_eq!(answer, Err(Unpriced::Refused(Refusal::NoDepth)));
        assert!(spent <= INVERT_QUOTES);
    }

    /// **An output deep into a pool's reserve is found**: a sale on a curve
    /// for 70 to 95 % of the SOL it is priced on, where each input short of
    /// the answer pays less per unit than the one before by more than half.
    /// The search passes the answer and comes back to the least, within an
    /// atom of the output's cost where its calls run out, never `no_depth`.
    #[test]
    fn an_output_deep_into_the_reserve_finds_its_input() {
        let s = kit::hubs()[0];
        let coin = mint("coin");
        let mut kit = Kit::default();
        let curve = kit.curve(
            coin,
            CurveState {
                real_quote: 44_000_000_000,
                virtual_quote: 45_000_000_000,
                ..CurveState::LAUNCH
            },
        );
        let market = kit.market();
        let id = kit::pool_id(&market, curve);
        let walk = Walk(20);
        for share in [70u64, 75, 80, 85, 90, 95] {
            let amount = 45_000_000_000 * share / 100;
            let (answer, spent) = inverted(&market, curve, coin, s, amount, walk);
            let need = answer
                .unwrap_or_else(|why| panic!("{share} %: {why:?}"))
                .0
                .out;
            assert!(spent <= INVERT_QUOTES);
            assert!(pays(&market, id, coin, need, walk) >= amount, "{share} %");
            // The least, by doubling and a bisection with no limit.
            let mut hi = 1u64;
            while pays(&market, id, coin, hi, walk) < amount {
                hi *= 2;
            }
            let mut lo = 0;
            while hi - lo > 1 {
                let mid = lo + (hi - lo) / 2;
                if pays(&market, id, coin, mid, walk) >= amount {
                    hi = mid;
                } else {
                    lo = mid;
                }
            }
            assert!(
                need >= hi && need - hi <= hi / amount,
                "{share} %: {need} {hi}"
            );
        }
    }
}
