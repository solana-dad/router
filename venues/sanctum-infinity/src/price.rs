//! **What a swap pays**: the input's worth in lamports, less the pool's fee,
//! in the output's own atoms. Each step is rounded as the programs round it.
//!
//! ```text
//! a stake pool's token   worth  = floor((tokens - ceil(tokens * fee)) * lamports / supply)
//! INF                    worth  = floor(tokens * due / supply)
//! input pinned           out    = tokens(floor(worth(in) * (1 - fees)))     the least of them
//! output pinned          in     = tokens(most x: floor(x * (1 - fees)) = worth(out))   the most
//! ```
//!
//! The program also counts what it holds of the two again, before and after,
//! and refuses a swap that leaves it with less ([`keeps`]): one of a few
//! atoms, whose roundings are more than its fee.
//!
//! No swap moves a rate: the pool holds every token at its own worth, and
//! has no curve. A stake pool's is the pool's own numbers, less the fee it
//! charges on a withdrawal of stake. INF's is what the pool owes its
//! holders: all it has, less what it earned and has not given yet
//! ([`Worth::share`]), so it rises with every slot.

use dad_num::U256;
use dad_venue_stake_pool::accounts::Fee;

use crate::accounts::{Fees, State};

/// A fee's whole: a billion billionths.
const WHOLE: u32 = 1_000_000_000;
/// One, in the program's fixed point.
const ONE: u64 = 1 << 63;

/// **What a token is worth**, in lamports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Worth {
    /// Wrapped SOL: itself.
    Sol,
    /// A stake pool's token: a part of the pool's lamports, less its fee.
    Staked {
        lamports: u64,
        supply: u64,
        fee: Fee,
    },
    /// INF: a part of what the pool owes its holders.
    Share { due: u64, supply: u64 },
}

/// Which of the amounts worth the same a conversion back answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    Least,
    Most,
}

/// `a * b / c`, and what is left. `None` for nothing to divide by.
fn divided(a: u64, b: u64, c: u64) -> Option<(u128, u128)> {
    let (product, c) = (u128::from(a) * u128::from(b), u128::from(c));
    Some((product.checked_div(c)?, product % c))
}

fn floor(a: u64, b: u64, c: u64) -> Option<u64> {
    u64::try_from(divided(a, b, c)?.0).ok()
}

fn ceil(a: u64, b: u64, c: u64) -> Option<u64> {
    let (whole, left) = divided(a, b, c)?;
    u64::try_from(whole + u128::from(left != 0)).ok()
}

/// **The program's own way back through `floor(x * n / d) = y`**, as the
/// calculators have it: the least `x` rounded down and the most rounded up,
/// each an atom wide of the exact one at most.
fn back(y: u64, n: u64, d: u64, end: End) -> Option<u64> {
    if n == 0 {
        return match (y, end) {
            (0, End::Least) => Some(0),
            (0, End::Most) => Some(u64::MAX),
            _ => None,
        };
    }
    let product = u128::from(d) * u128::from(y);
    let x = match end {
        End::Least => product / u128::from(n),
        End::Most => (product + u128::from(d)).div_ceil(u128::from(n)),
    };
    u64::try_from(x).ok()
}

/// The least and the most `x` with `floor(x * n / d) = y`, exact. The least
/// is over the most where there is none.
fn back_exact(y: u64, n: u64, d: u64) -> Option<(u64, u64)> {
    if n == 0 {
        return (y == 0).then_some((0, u64::MAX));
    }
    let (n, d) = (u128::from(n), u128::from(d));
    let product = d * u128::from(y);
    let least = u64::try_from(product.div_ceil(n)).ok()?;
    // Under `(product + d) / n`, not at it.
    let most = (product + d - 1) / n;
    Some((least, u64::try_from(most).unwrap_or(u64::MAX)))
}

/// `a * b`, both parts of [`ONE`], to the nearest.
fn times(a: u64, b: u64) -> u64 {
    ((u128::from(a) * u128::from(b) + (1 << 62)) >> 63) as u64
}

/// What is left of [`ONE`] after `slots` slots that each keep `kept` of it.
fn after(mut kept: u64, mut slots: u64) -> u64 {
    let mut left = ONE;
    while slots > 0 {
        if slots % 2 == 1 {
            left = times(left, kept);
        }
        kept = times(kept, kept);
        slots /= 2;
    }
    left
}

impl Worth {
    /// **What INF is worth at `slot`**: the pool gives its holders what it
    /// earned a part a slot, then counts its wrapped SOL again (`holds`, of
    /// which it last counted `counted`), and what is left once Sanctum's
    /// part and what is still withheld are taken is theirs. The first
    /// thing a swap has the program do, in that order.
    ///
    /// `None` where the state's numbers are not ones the program can have.
    pub fn share(state: &State, counted: u64, holds: u64, supply: u64, slot: u64) -> Option<Worth> {
        let kept = after(
            ONE.checked_sub(state.release)?,
            slot.saturating_sub(state.released),
        );
        let withheld = ceil(state.withheld, kept, ONE)?;
        let given = state.withheld.checked_sub(withheld)?;
        let owed = state
            .owed
            .checked_add(ceil(given, u64::from(state.fee), u64::from(WHOLE))?)?;

        let total = state.total.checked_sub(counted)?.checked_add(holds)?;
        // A gain is withheld; a loss is taken from what is, then from
        // Sanctum's part.
        let (withheld, owed) = match total.checked_sub(state.total) {
            Some(gained) => (withheld.checked_add(gained)?, owed),
            None => {
                let lost = state.total - total;
                let over = lost.saturating_sub(withheld);
                (withheld.saturating_sub(lost), owed.saturating_sub(over))
            }
        };
        // The two are never more than there is.
        let over = (u128::from(withheld) + u128::from(owed)).saturating_sub(u128::from(total));
        let over = u64::try_from(over).unwrap_or(u64::MAX);
        let more = over.saturating_sub(withheld);
        let (withheld, owed) = (withheld.saturating_sub(over), owed.saturating_sub(more));

        let due = total.checked_sub(withheld)?.checked_sub(owed)?;
        // One for one where there is no INF, or nothing at all behind it.
        Some(match supply == 0 || (due == 0 && withheld == 0) {
            true => Worth::Share { due: 1, supply: 1 },
            false => Worth::Share { due, supply },
        })
    }

    /// The fee as a part of its whole, none where either is zero. `None`
    /// for one over its whole.
    fn fee(fee: Fee) -> Option<(u64, u64)> {
        match fee.numerator == 0 || fee.denominator == 0 {
            true => Some((0, 1)),
            false => (fee.numerator <= fee.denominator).then_some((fee.numerator, fee.denominator)),
        }
    }

    /// What `amount` of it is worth.
    fn lamports(&self, amount: u64) -> Option<u64> {
        match *self {
            Worth::Sol => Some(amount),
            Worth::Staked {
                lamports,
                supply,
                fee,
            } => {
                let (part, whole) = Worth::fee(fee)?;
                let left = amount.checked_sub(ceil(amount, part, whole)?)?;
                floor(left, lamports, supply)
            }
            Worth::Share { due, supply } => floor(amount, due, supply),
        }
    }

    /// How much of it is worth `lamports`.
    fn tokens(&self, lamports: u64, end: End) -> Option<u64> {
        match *self {
            Worth::Sol => Some(lamports),
            Worth::Staked {
                lamports: all,
                supply,
                fee,
            } => {
                let left = back(lamports, all, supply, end)?;
                match Worth::fee(fee)? {
                    (0, _) => Some(left),
                    (part, whole) => back(left, whole - part, whole, end),
                }
            }
            Worth::Share { due, supply } => {
                let (least, most) = back_exact(lamports, due, supply)?;
                Some(match end {
                    End::Least => least.min(most),
                    End::Most => least.max(most),
                })
            }
        }
    }

    /// The lamports of an atom, whole: a numerator and a denominator.
    fn rate(&self) -> Option<(u128, u128)> {
        let (up, down) = match *self {
            Worth::Sol => (1, 1),
            Worth::Staked {
                lamports,
                supply,
                fee,
            } => {
                let (part, whole) = Worth::fee(fee)?;
                (
                    u128::from(lamports) * u128::from(whole - part),
                    u128::from(supply) * u128::from(whole),
                )
            }
            Worth::Share { due, supply } => (u128::from(due), u128::from(supply)),
        };
        (up != 0 && down != 0).then_some((up, down))
    }
}

/// **What the pool keeps of a swap**, in billionths of what it is worth:
/// the two tokens' fees together. `None` where they are less than nothing,
/// which the pool refuses, or more than the whole.
pub fn kept(input: Fees, output: Fees) -> Option<u32> {
    let fee = i64::from(input.input) + i64::from(output.output);
    u32::try_from(fee).ok().filter(|fee| *fee <= WHOLE)
}

/// A swap, worked out: what goes in, what comes out, and the lamports the
/// pool kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swapped {
    pub input: u64,
    pub out: u64,
    pub fee: u64,
}

/// **What `amount` of the input pays.** `None` where it is worth nothing or
/// pays nothing.
pub fn exact_in(from: &Worth, to: &Worth, kept: u32, amount: u64) -> Option<Swapped> {
    let worth = from.lamports(amount).filter(|worth| *worth != 0)?;
    let paid = floor(worth, u64::from(WHOLE - kept), u64::from(WHOLE))?;
    let out = to.tokens(paid, End::Least).filter(|out| *out != 0)?;
    Some(Swapped {
        input: amount,
        out,
        fee: worth - paid,
    })
}

/// **What `out` of the output costs.** `None` where it is worth nothing or
/// costs nothing.
pub fn exact_out(from: &Worth, to: &Worth, kept: u32, out: u64) -> Option<Swapped> {
    let worth = to.lamports(out).filter(|worth| *worth != 0)?;
    let (_, asked) = back_exact(worth, u64::from(WHOLE - kept), u64::from(WHOLE))?;
    let input = from.tokens(asked, End::Most).filter(|input| *input != 0)?;
    Some(Swapped {
        input,
        out,
        fee: asked.checked_sub(worth)?,
    })
}

/// **Whether the pool is worth no less once it has traded** a token it
/// holds `holds` of against wrapped SOL, `token` of it for `sol`: the
/// program counts the whole of what it holds of each before and after, and
/// refuses the swap where the roundings cost it more than its fee. An
/// amount of a few atoms can.
pub fn keeps(worth: &Worth, holds: u64, token: u64, sol: u64, sol_in: bool) -> Option<bool> {
    let before = worth.lamports(holds)?;
    Some(match sol_in {
        true => before.checked_sub(worth.lamports(holds.checked_sub(token)?)?)? <= sol,
        false => {
            worth
                .lamports(holds.checked_add(token)?)?
                .checked_sub(before)?
                >= sol
        }
    })
}

/// **The rate for `amount`**, the fees taken, rounded once: up where the
/// input is `given`, down where the output is. `None` where a token is
/// worth nothing or the fee is all of it.
pub fn at_spot(from: &Worth, to: &Worth, kept: u32, amount: u64, given: bool) -> Option<u64> {
    let ((up_in, down_in), (up_out, down_out)) = (from.rate()?, to.rate()?);
    let (left, whole) = (u128::from(WHOLE - kept), u128::from(WHOLE));
    if left == 0 {
        return None;
    }
    // One of the two is wrapped SOL, whose rate is one: each product but
    // the last fits.
    let (up, down) = (up_in.checked_mul(down_out)?, down_in.checked_mul(up_out)?);
    let amount = u128::from(amount);
    let worth = match given {
        true => U256::mul(amount * left, up).div_round(&U256::mul(whole, down), true)?,
        false => U256::mul(amount * whole, down).div_round(&U256::mul(left, up), false)?,
    };
    let most = u128::from(u64::MAX);
    // At most `u64::MAX`: it fits.
    Some(worth.try_u128().unwrap_or(most).min(most) as u64)
}

/// **The atoms by which a swap that pins its output can cost less than the
/// rate says**: a stake pool's fee is rounded up to an atom of its token
/// before the token is valued, so that atom is not paid for.
pub fn beats_spot_by(from: &Worth, to: &Worth, kept: u32) -> u64 {
    match to {
        Worth::Staked { fee, .. } if !matches!(Worth::fee(*fee), Some((0, _)) | None) => {
            at_spot(from, to, kept, 1, false).map_or(0, |atom| atom.saturating_add(1))
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stake pool whose token is worth `lamports / supply`, with a fee of
    /// a thousandth.
    const STAKED: Worth = Worth::Staked {
        lamports: 1_234_567_890,
        supply: 1_000_000_007,
        fee: Fee {
            numerator: 1,
            denominator: 1_000,
        },
    };
    const SHARE: Worth = Worth::Share {
        due: 1_754_321_987_654_321,
        supply: 1_234_567_890_123_457,
    };
    const KEPT: u32 = 600_000;

    /// Every amount up to `n`, thinned as it grows.
    fn amounts() -> impl Iterator<Item = u64> {
        (1..2_000).chain((0..40).map(|bits| 3_001 << bits))
    }

    /// **An output pinned at what an input paid costs no more than it
    /// did, but for the atoms of the ways back**, and no swap is paid more
    /// than the rate.
    #[test]
    fn a_swap_is_never_paid_more_than_the_rate() {
        for (from, to) in [
            (Worth::Sol, STAKED),
            (STAKED, Worth::Sol),
            (Worth::Sol, SHARE),
            (SHARE, Worth::Sol),
        ] {
            let bound = beats_spot_by(&from, &to, KEPT);
            let mut nearest = u64::MAX;
            for amount in amounts() {
                if let Some(swapped) = exact_in(&from, &to, KEPT, amount) {
                    let rate = at_spot(&from, &to, KEPT, amount, true).unwrap();
                    assert!(
                        swapped.out <= rate,
                        "{from:?} {amount}: {swapped:?} over {rate}"
                    );
                }
                if let Some(swapped) = exact_out(&from, &to, KEPT, amount) {
                    let rate = at_spot(&from, &to, KEPT, amount, false).unwrap();
                    assert!(
                        swapped.input + bound >= rate,
                        "{to:?} {amount}: {swapped:?} under {rate}"
                    );
                    nearest = nearest.min(swapped.input + bound - rate);
                }
            }
            assert!(
                bound == 0 || nearest <= 1,
                "{to:?}: the bound is {nearest} wide"
            );
        }
    }

    /// What the pool earned is given a part a slot: none at the slot it
    /// last was, all of it but Sanctum's part in the end.
    #[test]
    fn what_was_earned_is_given_slot_by_slot() {
        let state = State {
            total: 1_000_000,
            withheld: 100_000,
            owed: 10_000,
            fee: 100_000_000,
            release: ONE / 1_000,
            released: 50,
            disabled: false,
            rebalancing: false,
        };
        let due = |state: &State, holds, slot| match Worth::share(state, 400, holds, 9, slot) {
            Some(Worth::Share { due, .. }) => due,
            other => panic!("{other:?}"),
        };
        assert_eq!(due(&state, 400, 50), 890_000);
        // A thousandth of 100,000, rounded for the pool to 99, of which a
        // tenth, rounded up, is Sanctum's.
        assert_eq!(due(&state, 400, 51), 890_089);
        assert_eq!(due(&state, 400, 1_000_000), 980_000);
        // What it holds over its count is withheld; under it, what is
        // withheld pays first, then Sanctum's part, then the holders.
        assert_eq!(due(&state, 900, 50), 890_000);
        assert_eq!(due(&state, 0, 50), 890_000);
        let bare = State {
            withheld: 100,
            owed: 200,
            ..state
        };
        assert_eq!(due(&bare, 0, 50), 999_600);
        assert_eq!(due(&bare, 150, 50), 999_700);
        // No INF, or nothing behind it: one for one.
        let one = Some(Worth::Share { due: 1, supply: 1 });
        assert_eq!(Worth::share(&state, 400, 400, 0, 50), one);
        assert_eq!(Worth::share(&state, 1_000_001, 0, 9, 50), None);
    }

    /// A fee under nothing or over the whole is not one.
    #[test]
    fn the_two_fees_are_a_part_of_the_swap() {
        let fees = |input, output| Fees { input, output };
        assert_eq!(kept(fees(600_000, 9), fees(9, -100_000)), Some(500_000));
        assert_eq!(kept(fees(5, 0), fees(0, -6)), None);
        assert_eq!(kept(fees(WHOLE as i32, 0), fees(0, 0)), Some(WHOLE));
        assert_eq!(kept(fees(WHOLE as i32, 0), fees(0, 1)), None);
    }
}
