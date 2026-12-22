//! **What a proof of a spot answer does**: the amounts it asks a pool
//! for, the contract's own check on them, a swap sent to the venue's
//! program at its quote, the same swap asked for more, and a rate worked
//! by another road.
//!
//! A module says what an amount is worth at its pool's price before a swap
//! moves it ([`Pool::at_spot`]). What it is held to here, on every pool of
//! every case:
//!
//! - the page of the contract ([`dad_venue::spot`]) on a ladder of amounts
//!   from an atom to the largest the pool fills ([`held`]);
//! - the venue's program: a swap small against the pool is run at its
//!   quote ([`paid`]), and the same swap asked for one atom more than its
//!   amount is worth at the spot rate is refused by the program
//!   ([`refuses_more`]): the program pays no more than the answer;
//! - the rate itself, from the numbers the program states or writes,
//!   multiplied out in 256 bits ([`is_the_rounding`]).

use std::sync::Arc;

use dad_num::U256;
use dad_token::fee::TransferFee;
use dad_venue::check::{self, SpotHeld};
use dad_venue::{Mode, Pool, Query, Quoted, Refusal, Role, Venue, Walk};
use solana_address::Address;

use crate::bench::Bench;
use crate::case::Case;
use crate::pairs::held_by;
use crate::proof::{self, Ran};

/// **The pools of `venue` a case holds, opened from the bench as it is
/// now**, each from its account, or from its mint where the venue derives
/// its pools from one. A pool the module does not open is its refusal.
pub fn pools(venue: &dyn Venue, case: &Case, bench: &Bench) -> Vec<Result<Arc<dyn Pool>, Refusal>> {
    let info = venue.info();
    case.accounts
        .iter()
        .filter(|(_, account)| info.role(&account.owner, &account.data) == Some(Role::Pool))
        .flat_map(|(key, _)| {
            let derived = case
                .accounts
                .keys()
                .flat_map(|mint| venue.derive(mint))
                .find(|candidate| candidate.pool == *key);
            derived.map_or_else(|| held_by(venue, case, key), |candidate| vec![candidate])
        })
        .map(|candidate| venue.open(&candidate, &bench.chain()))
        .collect()
}

/// **The amounts a pool is asked for**: 1, 2, 3, 5 and 7 times every
/// power of ten a u64 holds, from one atom to past any balance.
pub fn ladder() -> Vec<u64> {
    let mut amounts = Vec::new();
    let mut power = Some(1u64);
    while let Some(ten) = power {
        amounts.extend(
            [1u64, 2, 3, 5, 7]
                .iter()
                .filter_map(|d| ten.checked_mul(*d)),
        );
        power = ten.checked_mul(10);
    }
    amounts
}

fn query<'a>(
    chain: &'a crate::bench::Chain<'a>,
    clock: &'a dad_venue::Clock,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> Query<'a> {
    Query {
        accounts: chain,
        clock,
        input: *input,
        amount,
        mode,
        walk: Walk::WIDEST,
    }
}

/// What `pool` says `amount` is worth at its spot rate, on the bench's
/// chain and at its clock: of the input with [`Mode::ExactIn`], of the
/// output with [`Mode::ExactOut`].
pub fn at_spot(
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    mode: Mode,
) -> Result<u64, Refusal> {
    pool.at_spot(&query(&bench.chain(), &bench.clock(), input, amount, mode))
}

/// **What `pool` declares a swap of `amount` beats its answer by**
/// ([`Pool::small_trade_bound`]), on the bench's chain and at its clock:
/// over it for an amount of the input with [`Mode::ExactIn`], under it for
/// an amount of the output a pinned swap pays with [`Mode::ExactOut`].
pub fn beats(bench: &Bench, pool: &dyn Pool, input: &Address, amount: u64, mode: Mode) -> u64 {
    pool.small_trade_bound(&query(&bench.chain(), &bench.clock(), input, amount, mode))
}

/// **The largest amount of `input` the pool quotes**, to the atom: from
/// the last amount of the ladder it quotes, by halving, to the first it
/// does not. `None` where it quotes none of the ladder.
pub fn largest(bench: &Bench, pool: &dyn Pool, input: &Address) -> Option<u64> {
    let quotes =
        |amount: u64| proof::quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST).is_ok();
    let amounts = ladder();
    let last = amounts.iter().rposition(|amount| quotes(*amount))?;
    // Past the ladder's last amount there is the most a u64 holds.
    let (mut yes, mut no) = (
        amounts[last],
        amounts.get(last + 1).copied().unwrap_or(u64::MAX),
    );
    if quotes(no) {
        return Some(no);
    }
    while no - yes > 1 {
        let middle = yes + (no - yes) / 2;
        if quotes(middle) {
            yes = middle;
        } else {
            no = middle;
        }
    }
    Some(yes)
}

/// **What the mint of `key` withholds on a transfer at the bench's
/// epoch**, as the chain has it: the schedule in force, or nothing for a
/// mint of the token program, a mint without the extension, or a
/// schedule that withholds nothing.
pub fn withheld(bench: &Bench, key: &Address) -> Option<TransferFee> {
    let mint = bench.account(key)?;
    if mint.owner != dad_token::address::TOKEN_2022_PROGRAM {
        return None;
    }
    dad_token::mint::transfer_fee_config(&mint.data)
        .ok()?
        .map(|fee| *fee.active(bench.clock().epoch))
        .filter(|schedule| schedule.charges())
}

/// **What a transfer leaves of `sent`** under `fee`, as the token program
/// charges it: all of it with no fee, nothing where the program has no
/// fee for the amount.
pub fn left(fee: Option<&TransferFee>, sent: u64) -> u64 {
    match fee {
        Some(fee) => fee.fee(sent).map_or(0, |fee| sent - fee),
        None => sent,
    }
}

/// **The pool held to the contract's page on its whole ladder**: every
/// amount of [`ladder`], and the largest the pool fills with the atom
/// past it. Where one of its mints withholds a part of a transfer the
/// page is held between the amounts the pool itself moves
/// ([`check::spot_net`]), with what each mint leaves read here from the
/// mint, by the token program's own arithmetic, and not from the module;
/// where none does, between the trader's ([`check::spot`]).
pub fn held(bench: &Bench, pool: &dyn Pool, input: &Address) -> Result<SpotHeld, String> {
    let mut amounts = ladder();
    if let Some(most) = largest(bench, pool, input) {
        amounts.extend([most, most.saturating_add(1)]);
        amounts.sort_unstable();
        amounts.dedup();
    }
    let output = pool.pair().other(input).map(|side| side.mint);
    let (fee_in, fee_out) = (
        withheld(bench, input),
        output.and_then(|mint| withheld(bench, &mint)),
    );
    let (arrives, received) = (
        |sent: u64| left(fee_in.as_ref(), sent),
        |sent: u64| left(fee_out.as_ref(), sent),
    );
    let kept = check::Kept {
        input: &arrives,
        output: &received,
    };
    check::spot_net(
        pool,
        input,
        &amounts,
        Walk::WIDEST,
        &bench.chain(),
        &bench.clock(),
        (fee_in.is_some() || fee_out.is_some()).then_some(&kept),
    )
}

/// What the venue's program did with a swap sent at its quote.
#[derive(Debug, Clone)]
pub struct Paid {
    /// What the module quoted.
    pub quoted: Quoted,
    /// What reached the trader's token account of the output: `None`
    /// where the output is native SOL, which reaches the wallet with
    /// everything else that moves its lamports.
    pub received: Option<u64>,
    pub ran: Ran,
}

/// **`amount` of `input` swapped by the venue's program at the module's
/// quote, with no slippage allowed**: the program pays the quote at
/// least, or the transaction fails. Everything a swap is held to holds
/// ([`proof::holds`]). The bench is left as the swap leaves it.
pub fn paid(
    bench: &mut Bench,
    case: &Case,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
) -> Result<Paid, String> {
    let quoted = proof::quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST)
        .map_err(|refusal| format!("no quote: {refusal}"))?;
    let mut req = proof::request(bench, pool, input, amount, quoted.amount, Mode::ExactIn);
    req.walk_steps = quoted.walk_steps;
    let ran = proof::swap(bench, pool, &req)
        .map_err(|decline| format!("no leg: {decline}"))?
        .ran()?;
    proof::holds(bench, case, pool, &req, &ran, (amount, quoted.amount))?;
    let native = pool
        .pair()
        .side(&req.output)
        .is_some_and(|side| side.native);
    let received = if native {
        None
    } else {
        let delta = ran.outcome.token_delta(&ran.leg.destination);
        Some(u64::try_from(delta).map_err(|_| format!("the destination moved by {delta}"))?)
    };
    if received.is_some_and(|received| received != quoted.amount) {
        return Err(format!("quoted {} and paid {received:?}", quoted.amount));
    }
    Ok(Paid {
        quoted,
        received,
        ran,
    })
}

/// **The same swap of `amount`, asked for `asked` of the output at least,
/// is refused by the venue's own program**: it does not pay that much.
/// The answer is the program's error. `Err` where the program ran the
/// swap, or where the transaction failed for another reason than an error
/// of the venue's program. The bench is left as it was.
pub fn refuses_more(
    bench: &Bench,
    pool: &dyn Pool,
    input: &Address,
    amount: u64,
    asked: u64,
) -> Result<String, String> {
    let mut bench = bench.clone();
    let quoted = proof::quote(&bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST)
        .map_err(|refusal| format!("no quote: {refusal}"))?;
    let mut req = proof::request(&bench, pool, input, amount, asked, Mode::ExactIn);
    req.walk_steps = quoted.walk_steps;
    let sent =
        proof::swap(&mut bench, pool, &req).map_err(|decline| format!("no leg: {decline}"))?;
    match sent.outcome {
        Err(why) if proof::is_an_error_of(&why, &pool.info().program) => Ok(why),
        Err(why) => Err(format!("refused, and not by the venue's program: {why}")),
        Ok(_) => Err(format!("the program paid {asked} for {amount}")),
    }
}

/// **Whether `answer` is the one rounding of `amount · n / d`**, up or
/// down: the two sides of what a rounding is, multiplied out in 256 bits,
/// with no division. `amount` and `answer` each come with the factor that
/// stands beside them (a fee's kept part with the amount, its whole with
/// the answer), and `n` and `d` are each a product of two.
///
/// Rounded up, `answer` is the least whole number with `answer · d ≥
/// amount · n`; rounded down, the greatest with `answer · d ≤ amount ·
/// n`. `None` where a side does not fit 256 bits.
pub fn is_the_rounding(
    answer: (u64, u128),
    amount: (u64, u128),
    n: (u128, u128),
    d: (u128, u128),
    up: bool,
) -> Option<bool> {
    let side =
        |x: u64, by: u128, (p, q): (u128, u128)| U256::mul3(u128::from(x).checked_mul(by)?, p, q);
    let exact = side(amount.0, amount.1, n)?;
    let at = |whole: u64| side(whole, answer.1, d);
    let here = at(answer.0)?;
    if up {
        // The least that reaches it: one less does not.
        let under = match answer.0.checked_sub(1) {
            Some(under) => at(under)? < exact,
            None => true,
        };
        Some(here >= exact && under)
    } else {
        // The greatest that does not pass it: one more does.
        let over = match answer.0.checked_add(1) {
            Some(over) => at(over)? > exact,
            None => true,
        };
        Some(here <= exact && over)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The ladder is 1, 2, 3, 5 and 7 at every power of ten, in order,
    /// and ends where a u64 does.
    #[test]
    fn the_ladder_is_every_power_of_ten_five_times() {
        let amounts = ladder();
        assert_eq!(amounts[..7], [1, 2, 3, 5, 7, 10, 20]);
        assert_eq!(amounts.len(), 96);
        assert_eq!(amounts.last(), Some(&10_000_000_000_000_000_000));
        assert!(amounts.windows(2).all(|pair| pair[0] < pair[1]));
    }

    /// A rounding is held from both sides, and only the one number passes.
    #[test]
    fn a_rounding_is_one_number() {
        // 10 · 7 / (3 · 5) = 4.67.
        let of = |answer: u64, up: bool| is_the_rounding((answer, 1), (10, 1), (7, 1), (3, 5), up);
        assert_eq!(of(5, true), Some(true));
        assert_eq!(of(4, true), Some(false));
        assert_eq!(of(6, true), Some(false));
        assert_eq!(of(4, false), Some(true));
        assert_eq!(of(5, false), Some(false));
        assert_eq!(of(3, false), Some(false));
        // Exact: the same number both ways. 10 · 6 / (3 · 5) = 4.
        for up in [true, false] {
            assert_eq!(
                is_the_rounding((4, 1), (10, 1), (6, 1), (3, 5), up),
                Some(true)
            );
            assert_eq!(
                is_the_rounding((5, 1), (10, 1), (6, 1), (3, 5), up),
                Some(false)
            );
        }
        // The factors beside the amount and the answer: 1,000 · 9,975 /
        // 10,000 at a rate of 2 for 1 is 1,995.
        assert_eq!(
            is_the_rounding((1_995, 10_000), (1_000, 9_975), (2, 1), (1, 1), true),
            Some(true)
        );
        // Nothing is worth nothing, and the largest numbers are held.
        assert_eq!(
            is_the_rounding((0, 1), (0, 1), (7, 1), (3, 5), true),
            Some(true)
        );
        assert_eq!(
            is_the_rounding((u64::MAX, 1), (u64::MAX, 1), (9, 9), (9, 9), false),
            Some(true)
        );
        // A side past 256 bits is not held.
        assert_eq!(
            is_the_rounding((1, 1), (u64::MAX, u128::MAX), (2, 2), (1, 1), true),
            None
        );
        assert_eq!(
            is_the_rounding((1, 1), (u64::MAX, 1), (u128::MAX, u128::MAX), (1, 1), true),
            None
        );
    }
}
