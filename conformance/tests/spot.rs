//! **What every module says an amount is worth before a swap moves its
//! pool, against the venue's own program.**
//!
//! A module's spot answer ([`Pool::at_spot`]) is the reference a trade's
//! price impact is measured against. On every pool of every recorded
//! case, each way, it is held here to four things:
//!
//! 1. **the contract's page**, on a ladder of amounts from an atom to
//!    the largest the pool fills, and the atom past it: no quote pays
//!    more than the answer and no pinned quote takes less, twice the
//!    amount is twice the answer, one rate both ways, one answer or one
//!    refusal whatever the amount and the mode
//!    (`dad_venue::check::spot`);
//! 2. **a small swap, on the program**: a millionth of what the pool
//!    holds of the input at its price is quoted the answer less a
//!    millionth of it and the atoms of a swap, the program pays that
//!    quote, and the same swap asked for one atom more than the answer
//!    is refused by the program;
//! 3. **the program's own numbers**: the rate is the one of the
//!    reserves, the price and the fees the program logs for that swap or
//!    writes into the pool, multiplied out with no division;
//! 4. **where a venue's price can rise with the size of a swap**, the
//!    swap that is paid more than the answer, run on the program, and
//!    what it is never paid more than.
//!
//! Each proof counts what it held, and the counts are pinned.

use std::sync::Arc;

use dad_conformance::proof::{quote, recorded};
use dad_conformance::spot::{
    at_spot, beats, held, is_the_rounding, ladder, paid, pools, refuses_more,
};
use dad_conformance::{Bench, Case};
use dad_venue::{Address, Mode, Pool, Venue, Walk};

/// A pool of a recorded case, opened, on the bench of its case.
struct Opened {
    name: String,
    case: Case,
    bench: Bench,
    pool: Arc<dyn Pool>,
}

/// Every pool of the cases named `prefix…` that `venue` opens, and how
/// many it does not: a curve that completed is still a pool, and is
/// opened.
fn opened(prefix: &str, venue: &dyn Venue) -> Vec<Opened> {
    let mut found = Vec::new();
    for (name, case, bench) in recorded(prefix) {
        for pool in pools(venue, &case, &bench) {
            let pool = pool.unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
            found.push(Opened {
                name: name.clone(),
                case: case.clone(),
                bench: bench.clone(),
                pool,
            });
        }
    }
    assert!(!found.is_empty(), "no pool of {prefix}…");
    found
}

/// **No module refuses a spot answer for the amount**, on any of its
/// recorded pools, either way (`dad_venue::check::spot_ends`): the search
/// asks a pool that refuses once a request, and would lose one that
/// answers the other amounts. Every folder of `venues/` is walked, by the
/// list the proofs of a build are run from: a new module is held here with
/// no line of its own.
#[test]
fn no_module_refuses_a_spot_answer_for_the_amount() {
    let mut wrong = Vec::new();
    for (folder, venue) in dad_conformance::prove::modules() {
        let mut held = 0;
        for (name, case, bench) in dad_conformance::proof::each_recorded(&format!("{folder}-")) {
            for pool in pools(venue, &case, &bench).into_iter().flatten() {
                let pair = pool.pair();
                for input in [pair.base.mint, pair.quote.mint] {
                    let (chain, clock) = (bench.chain(), bench.clock());
                    held += 1;
                    if let Err(why) =
                        dad_venue::check::spot_ends(&*pool, &input, Walk::WIDEST, &chain, &clock)
                    {
                        wrong.push(format!("{name}: {why}"));
                    }
                }
            }
        }
        if held == 0 {
            wrong.push(format!("{folder}: no recorded pool of it opens"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// The pool of `opened` at the state `bench` has it in now: opened again
/// by itself where its module does that, by its venue otherwise.
fn again(venue: &dyn Venue, opened: &Opened, bench: &Bench) -> Arc<dyn Pool> {
    let key = opened.pool.key();
    let pool = match opened.pool.reopen(&bench.chain()) {
        Some(pool) => pool,
        None => pools(venue, &opened.case, bench)
            .into_iter()
            .find(|pool| pool.as_ref().map_or(true, |pool| pool.key() == key))
            .expect("the case's pool"),
    };
    pool.unwrap_or_else(|refusal| panic!("{}: opened again: {refusal}", opened.name))
}

/// The bench with both schedules of the transfer fee of `mint` written
/// to `bps` basis points and a maximum of `maximum` atoms.
fn rewritten(bench: &Bench, mint: &Address, bps: u16, maximum: u64) -> Bench {
    let mut account = bench.account(mint).unwrap();
    let mut at = 166;
    loop {
        let kind = u16::from_le_bytes(account.data[at..at + 2].try_into().unwrap());
        let len = u16::from_le_bytes(account.data[at + 2..at + 4].try_into().unwrap());
        if kind == 1 {
            for schedule in 0..2 {
                let terms = at + 4 + 72 + schedule * 18 + 8;
                account.data[terms..terms + 8].copy_from_slice(&maximum.to_le_bytes());
                account.data[terms + 8..terms + 10].copy_from_slice(&bps.to_le_bytes());
            }
            break;
        }
        at += 4 + usize::from(len);
    }
    let mut bench = bench.clone();
    bench.svm.set_account(*mint, account).unwrap();
    bench
}

/// The two ways across a pool, by the mint that goes in: the quote's (a
/// buy), then the base's (a sale).
fn ways(pool: &dyn Pool) -> [Address; 2] {
    let pair = pool.pair();
    [pair.quote.mint, pair.base.mint]
}

/// What the ladders of a module's pools held, together.
#[derive(Debug, Default, PartialEq, Eq)]
struct Ladders {
    /// The ways across a pool that were asked: two a pool.
    ways: u32,
    /// The amounts answered, and the amounts refused for the pool's
    /// state.
    answered: u32,
    refused: u32,
    /// The exact-in quotes held to the answer, and the pinned ones.
    quoted: u32,
    pinned: u32,
    /// The ways with a quote within ten parts per million of its answer
    /// somewhere on the ladder, and within a hundred.
    within_10_ppm: u32,
    within_100_ppm: u32,
    /// The ways deep enough for the pool's own quotes to tell the rate,
    /// where they pointed to the answer: on the others the check holds
    /// nothing of the rate, and the small swap on the program does.
    told: u32,
}

/// **Every pool of `venue`'s cases, each way, held to the contract's page
/// on its whole ladder.** Any amount whose quote pays more than its
/// answer, any answer that is not linear, any refusal that depends on the
/// amount, fails here with the case's name.
fn ladders(prefix: &str, venue: &dyn Venue) -> Ladders {
    ladders_but(prefix, venue, &[])
}

/// **[`ladders`], but for the ways of `thin`**, a case and the mint that
/// goes in: those where a few atoms trade at the pool's price and the rest
/// past it, so that the quotes point elsewhere and the answer is right (the
/// check's page names such a state). There every quote of the ladder is
/// held under the answer and a pinned one over it, and the module's own
/// proofs hold the answer by its numbers. They are those ways and no other.
fn ladders_but(prefix: &str, venue: &dyn Venue, thin: &[(&str, &str)]) -> Ladders {
    let mut all = Ladders::default();
    let mut by_own_numbers = Vec::new();
    for Opened {
        name, bench, pool, ..
    } in opened(prefix, venue)
    {
        for input in ways(&*pool) {
            let held = match held(&bench, &*pool, &input) {
                Ok(held) => held,
                Err(why) if why.contains("of four times as much point to") => {
                    never_worse_than_a_swap(&name, &bench, &*pool, &input);
                    by_own_numbers.push((name.clone(), input.to_string()));
                    continue;
                }
                Err(why) => panic!("{name}, {input} in: {why}"),
            };
            all.ways += 1;
            all.answered += held.answered;
            all.refused += held.refused;
            all.quoted += held.quoted;
            all.pinned += held.pinned;
            all.within_10_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 10));
            all.within_100_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 100));
            all.told += u32::from(held.pointed != 0);
        }
    }
    let named: Vec<(String, String)> = thin
        .iter()
        .map(|(name, input)| (name.to_string(), input.to_string()))
        .collect();
    assert_eq!(
        by_own_numbers, named,
        "the ways held by the module's own numbers"
    );
    all
}

/// **A swap of `amount`, small for each pool of `prefix…`, is paid by the
/// program what the module quoted, no more than the spot answer and the
/// bound the pool declares, and no less than that by a part in `within`
/// and two atoms.** Where the pool's instruction carries the least the
/// trader takes, the program refuses the swap asked for an atom more than
/// the answer and the bound; where the rate never moves and no instruction
/// carries one, the module declines the leg. What it ran, and the ways that quote no such
/// swap.
fn small_swaps(prefix: &str, venue: &dyn Venue, amount: u64, within: u64) -> (u32, u32) {
    let (mut swaps, mut none) = (0, 0);
    for opened in opened(prefix, venue) {
        for input in ways(&*opened.pool) {
            let (bench, pool) = (&opened.bench, &*opened.pool);
            let what = format!("{}: {input}", opened.name);
            let Ok(quoted) = quote(bench, pool, &input, amount, Mode::ExactIn, Walk::WIDEST) else {
                none += 1;
                continue;
            };
            let worth = at_spot(bench, pool, &input, amount, Mode::ExactIn)
                .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
            let bound = beats(bench, pool, &input, amount, Mode::ExactIn);
            let most = worth + bound;
            assert!(
                quoted.amount <= most && most - quoted.amount <= worth / within + bound + 2,
                "{what}: {amount} quoted {} and worth {worth} and {bound}",
                quoted.amount
            );
            paid(&mut bench.clone(), &opened.case, pool, &input, amount)
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            if !pool.requires_swap_program(&input, Mode::ExactIn) {
                let refused = refuses_more(bench, pool, &input, amount, most + 1);
                assert!(
                    refused
                        .as_ref()
                        .map_or_else(|why| why.starts_with("no leg"), |_| true),
                    "{what}: {refused:?}"
                );
            }
            swaps += 1;
        }
    }
    (swaps, none)
}

/// No quote of the ladder pays more than the spot answer, and none that
/// pins its output takes less.
fn never_worse_than_a_swap(name: &str, bench: &Bench, pool: &dyn Pool, input: &Address) {
    for amount in ladder() {
        let worth = at_spot(bench, pool, input, amount, Mode::ExactIn).unwrap();
        if let Ok(q) = quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST) {
            assert!(
                q.amount <= worth,
                "{name}, {input}: {amount} pays {} over {worth}",
                q.amount
            );
        }
        let cost = at_spot(bench, pool, input, amount, Mode::ExactOut).unwrap();
        if let Ok(q) = quote(bench, pool, input, amount, Mode::ExactOut, Walk::WIDEST) {
            assert!(
                q.amount >= cost,
                "{name}, {input}: {amount} takes {} under {cost}",
                q.amount
            );
        }
    }
}

/// What a small swap did on the program.
struct Small {
    /// What was swapped, and what it is worth at the spot rate.
    amount: u64,
    worth: u64,
    /// The bench as the swap left it, and what ran.
    after: Bench,
    paid: dad_conformance::spot::Paid,
}

/// **A swap small against the pool, held to the spot answer on the
/// venue's program.** `depth` is what the pool holds of the input at its
/// price, and `atoms` what the roundings of one swap can take of its
/// output: the swap is a millionth of the depth.
///
/// - the module quotes it the answer less a millionth of it and those
///   atoms, and no less;
/// - the program pays that quote, with no slippage allowed, and
///   everything a swap is held to holds;
/// - asked for one atom more than the answer, the program refuses the
///   swap with an error of its own.
///
/// `None` where a millionth of the depth is under a thousand atoms, or is
/// an amount the pool does not quote: there is no such swap on this
/// pool.
fn small_swap(opened: &Opened, input: &Address, depth: u128, atoms: u128) -> Option<Small> {
    let Opened {
        name,
        case,
        bench,
        pool,
    } = opened;
    let amount = u64::try_from(depth / 1_000_000)
        .ok()
        .filter(|a| *a >= 1_000)?;
    let quoted = quote(bench, &**pool, input, amount, Mode::ExactIn, Walk::WIDEST).ok()?;
    let what = format!("{name}: {amount} of {input}");
    let worth = at_spot(bench, &**pool, input, amount, Mode::ExactIn)
        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
    let bound = u128::from(worth.div_ceil(1_000_000)) + atoms;
    assert!(
        quoted.amount <= worth && u128::from(worth - quoted.amount) <= bound,
        "{what}: quoted {} and worth {worth}, past {bound}",
        quoted.amount
    );
    let mut after = bench.clone();
    let paid = paid(&mut after, case, &**pool, input, amount)
        .unwrap_or_else(|why| panic!("{what}: {why}"));
    assert_eq!(paid.quoted, quoted, "{what}");
    refuses_more(bench, &**pool, input, amount, worth + 1)
        .unwrap_or_else(|why| panic!("{what}: asked {} : {why}", worth + 1));
    Some(Small {
        amount,
        worth,
        after,
        paid,
    })
}

/// `⌈n / d⌉`, in whole numbers.
fn ceil(n: u128, d: u128) -> u128 {
    n.div_ceil(d)
}

mod boop_fun {
    use dad_venue_boop_fun::MODULE;

    use super::*;

    const CASES: &str = "boop-fun-";

    /// **No trade on a recorded curve is quoted more than its amount is
    /// worth at the spot rate and the bound the curve declares for it**
    /// (`Pool::small_trade_bound`: the program's floors of the tokens
    /// and lamports a curve holds, and of its fee), each way, from an atom to the largest the
    /// curve fills; and the answer is linear, one rate both ways, and
    /// refused for the curve's state alone. The module's own tests hold
    /// the bound under its page's; the small trades on the program are
    /// its own proof on its bench.
    #[test]
    fn no_trade_is_quoted_more_than_the_spot_answer_and_its_declared_bound() {
        let mut all = Ladders::default();
        let mut beaten = 0;
        for Opened {
            name, bench, pool, ..
        } in opened(CASES, &MODULE)
        {
            for input in ways(&*pool) {
                let held = held(&bench, &*pool, &input)
                    .unwrap_or_else(|why| panic!("{name}, {input} in: {why}"));
                all.ways += 1;
                all.answered += held.answered;
                all.refused += held.refused;
                all.quoted += held.quoted;
                all.pinned += held.pinned;
                all.within_10_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 10));
                all.within_100_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 100));
                all.told += u32::from(held.pointed != 0);
                beaten += held.beaten;
            }
        }
        assert_eq!(
            (all, beaten),
            (
                Ladders {
                    ways: 10,
                    answered: 686,
                    refused: 288,
                    quoted: 425,
                    pinned: 0,
                    within_10_ppm: 7,
                    within_100_ppm: 7,
                    told: 7,
                },
                54
            ),
            "the ladders, and the quotes that beat their answer within the bound"
        );
    }
}

mod virtuals {
    use dad_venue_virtuals::MODULE;

    use super::*;

    const CASES: &str = "virtuals-";

    /// **No trade on a recorded curve is quoted more than its amount is
    /// worth at the spot rate and the bound the curve declares for it**
    /// (`Pool::small_trade_bound`: its program's roundings), each way, from
    /// an atom to the largest it fills; and the answer is linear, one rate
    /// both ways, and refused for the curve's state alone. The module's own tests hold
    /// the bound under its page's; the small trades on the program are
    /// its own proof on its bench.
    #[test]
    fn no_trade_is_quoted_more_than_the_spot_answer_and_its_declared_bound() {
        let mut all = Ladders::default();
        let mut beaten = 0;
        for Opened {
            name, bench, pool, ..
        } in opened(CASES, &MODULE)
        {
            for input in ways(&*pool) {
                let held = held(&bench, &*pool, &input)
                    .unwrap_or_else(|why| panic!("{name}, {input} in: {why}"));
                all.ways += 1;
                all.answered += held.answered;
                all.refused += held.refused;
                all.quoted += held.quoted;
                all.pinned += held.pinned;
                all.within_10_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 10));
                all.within_100_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 100));
                all.told += u32::from(held.pointed != 0);
                beaten += held.beaten;
            }
        }
        assert_eq!(
            (all, beaten),
            (
                Ladders {
                    ways: 10,
                    answered: 585,
                    refused: 384,
                    quoted: 494,
                    pinned: 194,
                    within_10_ppm: 6,
                    within_100_ppm: 6,
                    told: 6,
                },
                160
            ),
            "the ladders, and the quotes that beat their answer within the bound"
        );
    }
}

mod metadao {
    use dad_venue_metadao::MODULE;

    use super::*;

    const CASES: &str = "metadao-";

    /// **No swap on a recorded pool is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest it
    /// pays, a proposal's markets' gain in it: the rate is the better of
    /// the spot market's and the lesser conditional one's, after the fee,
    /// so it declares no bound; and the answer is linear, one rate both
    /// ways, and refused for the pool's state alone.
    #[test]
    fn no_trade_is_quoted_more_than_the_spot_answer_and_its_declared_bound() {
        let mut all = Ladders::default();
        let mut beaten = 0;
        for Opened {
            name, bench, pool, ..
        } in opened(CASES, &MODULE)
        {
            for input in ways(&*pool) {
                let held = held(&bench, &*pool, &input)
                    .unwrap_or_else(|why| panic!("{name}, {input} in: {why}"));
                all.ways += 1;
                all.answered += held.answered;
                all.refused += held.refused;
                all.quoted += held.quoted;
                all.pinned += held.pinned;
                all.within_10_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 10));
                all.within_100_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 100));
                all.told += u32::from(held.pointed != 0);
                beaten += held.beaten;
            }
        }
        assert_eq!(
            (all, beaten),
            (
                Ladders {
                    ways: 10,
                    answered: 776,
                    refused: 192,
                    quoted: 707,
                    pinned: 0,
                    within_10_ppm: 3,
                    within_100_ppm: 4,
                    told: 4,
                },
                0
            ),
            "the ladders, and the quotes that beat their answer within the bound"
        );
    }
}

mod rise {
    use dad_venue_rise::MODULE;

    use super::*;

    const CASES: &str = "rise-";

    /// The market that stands at the end of its ramp, three thousandths of
    /// its coins wide: a sale the quotes can tell a rate from is past it.
    const PAST_THE_RAMP: [(&str, &str); 1] =
        [("rise-ramp", "GYmcee8a2P7ExzJpuPYYb6hcJbNGPqzSVyFeNDTSrise")];

    /// **No trade on a recorded market is quoted more than its amount is
    /// worth at the spot rate**, each way, from the market's least to the
    /// largest it pays: its price never falls as its supply grows, its fees
    /// round up and its amounts down, so it declares no bound; and the
    /// answer is linear, one rate both ways, and refused for the market's
    /// state alone.
    #[test]
    fn no_trade_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders_but(CASES, &MODULE, &PAST_THE_RAMP),
            Ladders {
                ways: 13,
                answered: 1_267,
                refused: 0,
                quoted: 662,
                pinned: 0,
                within_10_ppm: 7,
                within_100_ppm: 12,
                told: 11,
            }
        );
    }
}

mod sendfun_amm {
    use dad_venue_sendfun_amm::MODULE;

    use super::*;

    const CASES: &str = "sendfun-amm-";

    /// **No trade on a recorded pool is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest it
    /// pays: its fees round up and its product down, so it declares no
    /// bound; and the answer is linear, one rate both ways, and refused
    /// for the pool's state alone.
    #[test]
    fn no_trade_is_quoted_more_than_the_spot_answer_and_its_declared_bound() {
        let mut all = Ladders::default();
        let mut beaten = 0;
        for Opened {
            name, bench, pool, ..
        } in opened(CASES, &MODULE)
        {
            for input in ways(&*pool) {
                let held = held(&bench, &*pool, &input)
                    .unwrap_or_else(|why| panic!("{name}, {input} in: {why}"));
                all.ways += 1;
                all.answered += held.answered;
                all.refused += held.refused;
                all.quoted += held.quoted;
                all.pinned += held.pinned;
                all.within_10_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 10));
                all.within_100_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 100));
                all.told += u32::from(held.pointed != 0);
                beaten += held.beaten;
            }
        }
        assert_eq!(
            (all, beaten),
            (
                Ladders {
                    ways: 4,
                    answered: 388,
                    refused: 0,
                    quoted: 352,
                    pinned: 0,
                    within_10_ppm: 4,
                    within_100_ppm: 4,
                    told: 4,
                },
                0
            ),
            "the ladders, and the quotes that beat their answer within the bound"
        );
    }
}

mod sendfun_launchpad {
    use dad_venue_sendfun_launchpad::MODULE;

    use super::*;

    const CASES: &str = "sendfun-launchpad-";

    /// **No trade on a recorded curve is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest it
    /// pays: its fees round up and its product down, so it declares no
    /// bound; and the answer is linear, one rate both ways, and refused
    /// for the curve's state alone.
    #[test]
    fn no_trade_is_quoted_more_than_the_spot_answer_and_its_declared_bound() {
        let mut all = Ladders::default();
        let mut beaten = 0;
        for Opened {
            name, bench, pool, ..
        } in opened(CASES, &MODULE)
        {
            for input in ways(&*pool) {
                let held = held(&bench, &*pool, &input)
                    .unwrap_or_else(|why| panic!("{name}, {input} in: {why}"));
                all.ways += 1;
                all.answered += held.answered;
                all.refused += held.refused;
                all.quoted += held.quoted;
                all.pinned += held.pinned;
                all.within_10_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 10));
                all.within_100_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 100));
                all.told += u32::from(held.pointed != 0);
                beaten += held.beaten;
            }
        }
        assert_eq!(
            (all, beaten),
            (
                Ladders {
                    ways: 6,
                    answered: 490,
                    refused: 96,
                    quoted: 269,
                    pinned: 0,
                    within_10_ppm: 5,
                    within_100_ppm: 5,
                    told: 5,
                },
                0
            ),
            "the ladders, and the quotes that beat their answer within the bound"
        );
    }
}

mod trends {
    use dad_venue_trends::MODULE;

    use super::*;

    const CASES: &str = "trends-";

    /// **No trade on a recorded curve is quoted more than its amount is
    /// worth at the spot rate and the bound the curve declares for it**
    /// (`Pool::small_trade_bound`: its
    /// program's roundings), each way, from an atom to the largest it fills; and the answer is linear, one rate both ways, and
    /// refused for the curve's state alone. The module's own tests hold
    /// the bound under its page's; the small trades on the program are
    /// its own proof on its bench.
    #[test]
    fn no_trade_is_quoted_more_than_the_spot_answer_and_its_declared_bound() {
        let mut all = Ladders::default();
        let mut beaten = 0;
        for Opened {
            name, bench, pool, ..
        } in opened(CASES, &MODULE)
        {
            for input in ways(&*pool) {
                let held = held(&bench, &*pool, &input)
                    .unwrap_or_else(|why| panic!("{name}, {input} in: {why}"));
                all.ways += 1;
                all.answered += held.answered;
                all.refused += held.refused;
                all.quoted += held.quoted;
                all.pinned += held.pinned;
                all.within_10_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 10));
                all.within_100_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 100));
                all.told += u32::from(held.pointed != 0);
                beaten += held.beaten;
            }
        }
        assert_eq!(
            (all, beaten),
            (
                Ladders {
                    ways: 8,
                    answered: 490,
                    refused: 288,
                    quoted: 265,
                    pinned: 0,
                    within_10_ppm: 5,
                    within_100_ppm: 5,
                    told: 5,
                },
                40
            ),
            "the ladders, and the quotes that beat their answer within the bound"
        );
    }
}

mod memefun {
    use dad_venue_memefun::MODULE;

    use super::*;

    const CASES: &str = "memefun-";

    /// **No trade on a recorded curve is quoted more than its amount is
    /// worth at the spot rate and the bound the curve declares for it**
    /// (`Pool::small_trade_bound`: its program's roundings, and on the
    /// linear shape the better rate past the point where its drain stops),
    /// each way, from an atom to the largest it fills; and the answer is
    /// linear, one rate both ways, and refused for the curve's state alone.
    /// The small trades on the program are its own proof on its bench.
    #[test]
    fn no_trade_is_quoted_more_than_the_spot_answer_and_its_declared_bound() {
        let mut all = Ladders::default();
        let mut beaten = 0;
        for Opened {
            name, bench, pool, ..
        } in opened(CASES, &MODULE)
        {
            for input in ways(&*pool) {
                let held = held(&bench, &*pool, &input)
                    .unwrap_or_else(|why| panic!("{name}, {input} in: {why}"));
                all.ways += 1;
                all.answered += held.answered;
                all.refused += held.refused;
                all.quoted += held.quoted;
                all.pinned += held.pinned;
                all.within_10_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 10));
                all.within_100_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 100));
                all.told += u32::from(held.pointed != 0);
                beaten += held.beaten;
            }
        }
        assert_eq!(
            (all, beaten),
            (
                Ladders {
                    ways: 8,
                    answered: 682,
                    refused: 96,
                    quoted: 545,
                    pinned: 0,
                    within_10_ppm: 7,
                    within_100_ppm: 7,
                    told: 7
                },
                24
            ),
            "the ladders, and the quotes that beat their answer within the bound"
        );
    }
}

mod byreal {
    use dad_venue_byreal::MODULE;

    use super::*;

    const CASES: &str = "byreal-";

    /// **No swap on a recorded pool is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest
    /// it fills; and the answer is linear, one rate both ways, and
    /// refused for the pool's state alone. The swaps on the program are
    /// held to the answer by the module's own proofs on its bench.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 4,
                answered: 392,
                refused: 0,
                quoted: 161,
                pinned: 179,
                within_10_ppm: 2,
                within_100_ppm: 3,
                told: 2,
            }
        );
    }
}

mod dlmm_pro {
    use dad_venue_dlmm_pro::MODULE;

    use super::*;

    const CASES: &str = "dlmm-pro-";

    /// The ways whose price holds a few atoms of liquidity and the limit
    /// orders past it the rest.
    const A_FEW_ATOMS_AT_THE_PRICE: [(&str, &str); 0] = [];

    /// **No swap on a recorded pool is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest
    /// it fills; and the answer is linear, one rate both ways, and
    /// refused for the pool's state alone. The swaps on the program are
    /// held to the answer by the module's own proofs on its bench.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders_but(CASES, &MODULE, &A_FEW_ATOMS_AT_THE_PRICE),
            Ladders {
                ways: 18,
                answered: 1_665,
                refused: 96,
                quoted: 722,
                pinned: 0,
                within_10_ppm: 13,
                within_100_ppm: 15,
                told: 13
            }
        );
    }
}

mod juplend {
    use dad_venue_juplend::MODULE;

    use super::*;

    const CASES: &str = "juplend-";

    /// **No swap on a recorded pool is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest
    /// it fills; and the answer is linear, one rate both ways, and
    /// refused for the pool's state alone. The swaps on the program are
    /// held to the answer by the module's own proofs on its bench.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 8,
                answered: 784,
                refused: 0,
                quoted: 329,
                pinned: 321,
                within_10_ppm: 8,
                within_100_ppm: 8,
                told: 8
            }
        );
    }
}

mod pancakeswap {
    use dad_venue_pancakeswap::MODULE;

    use super::*;

    const CASES: &str = "pancakeswap-";

    /// **No swap on a recorded pool is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest
    /// it fills; and the answer is linear, one rate both ways, and
    /// refused for the pool's state alone. The swaps on the program are
    /// held to the answer by the module's own proofs on its bench.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 6,
                answered: 586,
                refused: 0,
                quoted: 408,
                pinned: 288,
                within_10_ppm: 6,
                within_100_ppm: 6,
                told: 6
            }
        );
    }
}

mod saros_dlmm {
    use dad_venue_saros_dlmm::MODULE;

    use super::*;

    const CASES: &str = "saros-dlmm-";

    /// The ways whose active bin holds a few atoms of what goes out and
    /// the bins past it the rest.
    const A_FEW_ATOMS_AT_THE_PRICE: [(&str, &str); 1] = [(
        "saros-dlmm-usdc-usdt",
        "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
    )];

    /// **No swap on a recorded pair is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest
    /// it fills. The swaps on the program are held to the answer by the
    /// module's own proofs on its bench.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders_but(CASES, &MODULE, &A_FEW_ATOMS_AT_THE_PRICE),
            Ladders {
                ways: 13,
                answered: 1_076,
                refused: 192,
                quoted: 370,
                pinned: 425,
                within_10_ppm: 7,
                within_100_ppm: 7,
                told: 4
            }
        );
    }
}

mod stabble_clmm {
    use dad_venue_stabble_clmm::MODULE;

    use super::*;

    const CASES: &str = "stabble-clmm-";

    /// **No swap on a recorded pool is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest
    /// it fills; and the answer is linear, one rate both ways, and
    /// refused for the pool's state alone. The swaps on the program are
    /// held to the answer by the module's own proofs on its bench.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 10,
                answered: 980,
                refused: 0,
                quoted: 215,
                pinned: 286,
                within_10_ppm: 1,
                within_100_ppm: 1,
                told: 2
            }
        );
    }
}

mod pumpfun {
    use dad_conformance::proof::{request, swap};
    use dad_conformance::spot::ladder;
    use dad_num::U256;
    use dad_venue_pumpfun::accounts::{BondingCurve, Global};
    use dad_venue_pumpfun::MODULE;

    use super::*;

    const CASES: &str = "pumpfun-";

    /// The curve's account, as the program has it on `bench`.
    fn curve(bench: &Bench, pool: &dyn Pool) -> BondingCurve {
        BondingCurve::decode(&bench.account(&pool.key()).unwrap().data).unwrap()
    }

    /// **The rates the program charges a trade on this curve, together, in
    /// basis points**, from what a buy of a thousandth of the curve's
    /// virtual quote did to the curve's account: what entered the virtual
    /// reserve is the buy's net, the rest of the spend its fees, and each
    /// share is rounded up by under an atom. `None` where the curve fills
    /// no such buy.
    fn rates_charged(opened: &Opened) -> Option<u64> {
        let Opened {
            name,
            case,
            bench,
            pool,
        } = opened;
        let before = curve(bench, &**pool);
        let quote_mint = pool.pair().quote.mint;
        let spend = before.virtual_quote_reserves / 1_000;
        let bought = quote(
            bench,
            &**pool,
            &quote_mint,
            spend,
            Mode::ExactIn,
            Walk::WIDEST,
        )
        .ok()?;
        if spend < 1_000_000 || bought.amount > before.real_token_reserves {
            return None;
        }
        let mut after = bench.clone();
        paid(&mut after, case, &**pool, &quote_mint, spend)
            .unwrap_or_else(|why| panic!("{name}: a buy of {spend}: {why}"));
        let net = curve(&after, &**pool).virtual_quote_reserves - before.virtual_quote_reserves;
        // The fees are the rates of the net and three atoms at most, and
        // the program leaves the trader an atom of the spend at most.
        let bps = (spend - net) * 10_000 / net;
        assert!((spend - net) * 10_000 - bps * net < 4 * 10_000, "{name}");
        Some(bps)
    }

    /// **No trade on a recorded curve is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest
    /// the curve fills, the buys past its last token among them; and the
    /// answer is linear, one rate both ways, and refused for the curve's
    /// state alone: the complete curve refuses every amount as its
    /// quotes do. A sale has its cost though the program pins no output
    /// of one.
    #[test]
    fn no_trade_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 24,
                answered: 2_143,
                refused: 192,
                quoted: 1_192,
                pinned: 831,
                within_10_ppm: 6,
                within_100_ppm: 18,
                told: 18,
            }
        );
    }

    /// **A small trade is paid the spot answer by the program, and the
    /// answer is the rate of the virtual reserves in the curve's account
    /// at the rates the program charges.** A millionth of the virtual
    /// reserve the trade pays into is quoted the answer less a millionth
    /// of it and the atoms of a trade: for a buy what four atoms of quote
    /// are worth and a token atom, for a sale four atoms of quote. The
    /// program pays the quote, and refuses the trade asked for an atom
    /// more than the answer. The rates are the ones the program charged a
    /// buy on the same curve, read off the curve's account: the answer is
    /// `amount · vt · 10⁴ / (vq · (10⁴ + bps))` for a buy and `amount · vq
    /// · (10⁴ − bps) / (vt · 10⁴)` for a sale, rounded up, multiplied
    /// out; and so is the answer of the curve the trade leaves, on the
    /// reserves the program wrote.
    #[test]
    fn a_small_trade_is_paid_the_spot_answer_by_the_program() {
        let (mut trades, mut shallow, mut rated) = (0, 0, 0);
        for opened in opened(CASES, &MODULE) {
            let before = curve(&opened.bench, &*opened.pool);
            if before.complete {
                continue;
            }
            let bps = rates_charged(&opened);
            let (vt, vq) = (before.virtual_token_reserves, before.virtual_quote_reserves);
            for input in ways(&*opened.pool) {
                let buy = input == opened.pool.pair().quote.mint;
                let (depth, atoms) = if buy {
                    (vq, 4 * ceil(vt.into(), vq.into()) + 1)
                } else {
                    (vt, 4)
                };
                let Some(small) = small_swap(&opened, &input, depth.into(), atoms) else {
                    shallow += 1;
                    continue;
                };
                trades += 1;
                // A buy the curve itself fills: not one that goes on past
                // its last token.
                assert!(!buy || small.paid.quoted.amount <= before.real_token_reserves);
                let Some(bps) = bps else {
                    continue;
                };
                let rate = |worth: u64, vt: u64, vq: u64| {
                    if buy {
                        is_the_rounding(
                            (worth, u128::from(10_000 + bps)),
                            (small.amount, 10_000),
                            (vt.into(), 1),
                            (vq.into(), 1),
                            true,
                        )
                    } else {
                        is_the_rounding(
                            (worth, 10_000),
                            (small.amount, u128::from(10_000 - bps)),
                            (vq.into(), 1),
                            (vt.into(), 1),
                            true,
                        )
                    }
                };
                assert_eq!(
                    rate(small.worth, vt, vq),
                    Some(true),
                    "{}: {} of {input} is worth {} at {bps} basis points",
                    opened.name,
                    small.amount,
                    small.worth
                );
                // The curve the trade left, as the program wrote it.
                let left = curve(&small.after, &*opened.pool);
                let pool = again(&MODULE, &opened, &small.after);
                let after =
                    at_spot(&small.after, &*pool, &input, small.amount, Mode::ExactIn).unwrap();
                assert!(after <= small.worth, "the trade moved the price down");
                assert_eq!(
                    rate(
                        after,
                        left.virtual_token_reserves,
                        left.virtual_quote_reserves
                    ),
                    Some(true),
                    "{}: after the trade",
                    opened.name
                );
                rated += 1;
            }
        }
        assert_eq!(
            (trades, shallow, rated),
            (18, 4, 18),
            "trades run, ways too shallow for one, answers held to the program's rates"
        );
    }

    /// The two prices a buy past the last token is paid at, from what the
    /// program holds: the curve's virtual reserves, and the pool its
    /// migration would open, which is what the curve's token account
    /// holds beyond its real tokens against the curve's real quote less
    /// the migration's fee on a curve quoted in SOL. `(vt, vq, pool
    /// tokens, pool quote)`. The pool's quote is taken before the last
    /// tokens are paid for: with them it is more, and the pool's price
    /// less.
    fn two_prices(bench: &Bench, pool: &dyn Pool) -> (u128, u128, u128, u128) {
        let state = curve(bench, pool);
        let base = pool.pair().base;
        let vault = dad_token::pda::ata(&pool.key(), &base.token_program, &base.mint).unwrap();
        let held = bench.account(&vault).unwrap();
        let held = u64::from_le_bytes(held.data[64..72].try_into().unwrap());
        let fee = if pool.pair().quote.native {
            let global = bench.account(&dad_venue_pumpfun::program::GLOBAL).unwrap();
            Global::decode(&global.data)
                .and_then(|global| global.pool_migration_fee)
                .unwrap()
        } else {
            0
        };
        (
            state.virtual_token_reserves.into(),
            state.virtual_quote_reserves.into(),
            (held - state.real_token_reserves).into(),
            (state.real_quote_reserves - fee).into(),
        )
    }

    /// How far the pool's price is over the curve's, in parts per million
    /// rounded up: what a buy past the last token can be paid over the
    /// curve's rate, at most.
    fn pool_over_curve_ppm((vt, vq, tokens, quote): (u128, u128, u128, u128)) -> u128 {
        let (pool, curve) = (U256::mul(tokens, vq), U256::mul(quote, vt));
        match pool.checked_sub(&curve) {
            Some(over) => over
                .scale(1_000_000)
                .and_then(|over| over.div_round(&curve, true))
                .and_then(|ppm| ppm.try_u128())
                .unwrap(),
            None => 0,
        }
    }

    /// The buys of a fine ladder (a twentieth more each time) quoted over
    /// their spot answer on `bench`: how many, and the one furthest over
    /// with its answer and by how many parts per million. Every one is
    /// held to the two prices: it goes past the curve's last token, and
    /// it is paid no more than its answer times the pool's price over
    /// the curve's.
    fn quoted_over(what: &str, bench: &Bench, pool: &dyn Pool) -> (u32, (u64, u64, u64)) {
        let quote_mint = pool.pair().quote.mint;
        let left = curve(bench, pool).real_token_reserves;
        let (vt, vq, tokens, pool_quote) = two_prices(bench, pool);
        let (mut over, mut furthest) = (0, (0u64, 0u64, 0u64));
        let mut amount = 1_000u64;
        while amount < 2_000_000_000_000 {
            if let Ok(bought) = quote(
                bench,
                pool,
                &quote_mint,
                amount,
                Mode::ExactIn,
                Walk::WIDEST,
            ) {
                let worth = at_spot(bench, pool, &quote_mint, amount, Mode::ExactIn).unwrap();
                if bought.amount > worth {
                    assert!(bought.amount > left, "{what}: {amount}");
                    // `bought · pool quote · vt ≤ worth · pool tokens · vq`.
                    assert!(
                        U256::mul3(bought.amount.into(), pool_quote, vt).unwrap()
                            <= U256::mul3(worth.into(), tokens, vq).unwrap(),
                        "{what}: {amount}: quoted {} and worth {worth}",
                        bought.amount
                    );
                    over += 1;
                    let ppm = u128::from(bought.amount - worth) * 1_000_000 / u128::from(worth);
                    if ppm as u64 >= furthest.2 {
                        furthest = (amount, worth, ppm as u64);
                    }
                }
            }
            amount += amount / 20 + 1;
        }
        (over, furthest)
    }

    /// **A buy past the curve's last token is paid at two prices, and no
    /// more than at the better, on the program.** What the curve does not
    /// fill is bought on the pool its migration opens. The pool is opened
    /// with what the curve's token account holds beyond its real tokens,
    /// against the curve's real quote less the migration's fee: its price
    /// is not the curve's, and the answer is the curve's.
    ///
    /// On three curves the program is first asked for all but one token of
    /// what the curve has left, which it sells. On the curve it leaves:
    ///
    /// - the pool's price is over the curve's by 245 parts per million on
    ///   the two curves quoted in SOL and by 68 on the one quoted in a
    ///   token, from the program's own accounts;
    /// - every buy quoted over its answer goes past the last token and is
    ///   paid no more than its answer times that; the furthest is 233 and
    ///   66 parts per million over, and the program pays it to the atom
    ///   and refuses it asked for an atom more;
    /// - no sale is over its answer, nor the buy of the curve's own last
    ///   token.
    ///
    /// **Tokens sent to the curve's token account raise the pool's price
    /// without limit**: anyone can send them, and the migration deposits
    /// them. With a hundredth, a tenth, as many again and nine times as
    /// many tokens as the pool would have, written into the account of
    /// the first curve, the pool's price is that much over the curve's,
    /// and a buy is quoted that much over its answer: the program pays
    /// each to the atom, twice its answer and ten times its answer among
    /// them, and refuses an atom more. Each is still paid no more than
    /// its answer times the pool's price over the curve's.
    #[test]
    fn a_buy_past_the_last_token_is_paid_at_the_better_of_two_prices() {
        let mut found = Vec::new();
        let mut sent = Vec::new();
        for name in ["pumpfun-sol", "pumpfun-sol-late", "pumpfun-token-quote"] {
            let opened = opened(name, &MODULE)
                .into_iter()
                .find(|opened| opened.name == name)
                .unwrap();
            let Opened {
                case, bench, pool, ..
            } = &opened;
            let [quote_mint, mint] = ways(&**pool);
            // All but a token of what the curve has left, bought by the
            // program at the module's quote.
            let left = curve(bench, &**pool).real_token_reserves - 1_000_000;
            let cost = quote(
                bench,
                &**pool,
                &quote_mint,
                left,
                Mode::ExactOut,
                Walk::WIDEST,
            )
            .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
            let mut bench = bench.clone();
            let req = request(
                &bench,
                &**pool,
                &quote_mint,
                cost.amount,
                left,
                Mode::ExactOut,
            );
            let ran = swap(&mut bench, &**pool, &req).unwrap().ran().unwrap();
            assert_eq!(
                ran.outcome.token_delta(&ran.leg.destination),
                i128::from(left)
            );
            let after = curve(&bench, &**pool);
            assert_eq!(
                (after.real_token_reserves, after.complete),
                (1_000_000, false)
            );
            let pool = again(&MODULE, &opened, &bench);
            let between = pool_over_curve_ppm(two_prices(&bench, &*pool));
            let (over, (amount, worth, ppm)) = quoted_over(name, &bench, &*pool);
            assert!(u128::from(ppm) <= between, "{name}: {ppm} {between}");
            // No sale is over its answer, nor the curve's own last token.
            for amount in ladder() {
                if let Ok(sold) = quote(&bench, &*pool, &mint, amount, Mode::ExactIn, Walk::WIDEST)
                {
                    assert!(
                        sold.amount
                            <= at_spot(&bench, &*pool, &mint, amount, Mode::ExactIn).unwrap()
                    );
                }
            }
            let last = quote(
                &bench,
                &*pool,
                &quote_mint,
                1_000_000,
                Mode::ExactOut,
                Walk::WIDEST,
            )
            .unwrap();
            assert!(
                last.amount
                    >= at_spot(&bench, &*pool, &quote_mint, 1_000_000, Mode::ExactOut).unwrap()
            );
            // The program pays the buy furthest over its rate, and no
            // atom more.
            let on_the_program = |bench: &Bench, pool: &dyn Pool, amount: u64, worth: u64| {
                let mut after = bench.clone();
                let paid = paid(&mut after, case, pool, &quote_mint, amount)
                    .unwrap_or_else(|why| panic!("{name}: {amount}: {why}"));
                let received = paid.received.unwrap();
                assert!(received > worth, "{name}: {received} {worth}");
                refuses_more(bench, pool, &quote_mint, amount, received + 1)
                    .unwrap_or_else(|why| panic!("{name}: {amount}: {why}"));
                received
            };
            on_the_program(&bench, &*pool, amount, worth);
            found.push((over, between as u64, ppm));

            // Tokens sent to the curve's own token account.
            if name != "pumpfun-sol" {
                continue;
            }
            let base = pool.pair().base;
            let vault = dad_token::pda::ata(&pool.key(), &base.token_program, &base.mint).unwrap();
            let (_, _, tokens, _) = two_prices(&bench, &*pool);
            for hundredths in [1u128, 10, 100, 900] {
                let mut richer = bench.clone();
                let mut account = richer.account(&vault).unwrap();
                let held = u64::from_le_bytes(account.data[64..72].try_into().unwrap());
                let more = held + u64::try_from(tokens * hundredths / 100).unwrap();
                account.data[64..72].copy_from_slice(&more.to_le_bytes());
                richer.svm.set_account(vault, account).unwrap();
                let pool = again(&MODULE, &opened, &richer);
                // The curve's rate is as it was.
                assert_eq!(
                    at_spot(&richer, &*pool, &quote_mint, amount, Mode::ExactIn).unwrap(),
                    worth
                );
                let between = pool_over_curve_ppm(two_prices(&richer, &*pool));
                let what = format!("{name}, {hundredths} hundredths more");
                let (_, (amount, worth, ppm)) = quoted_over(&what, &richer, &*pool);
                assert!(u128::from(ppm) <= between, "{what}: {ppm} {between}");
                let received = on_the_program(&richer, &*pool, amount, worth);
                sent.push((
                    hundredths as u64,
                    between as u64,
                    ppm,
                    u128::from(received) * 100 / u128::from(worth),
                ));
            }
        }
        assert_eq!(
            found,
            [(153, 245, 233), (153, 245, 233), (194, 68, 66)],
            "on each curve: the buys of the fine ladder quoted over the rate, the pool's price \
             over the curve's in parts per million, and the furthest a buy is over"
        );
        assert_eq!(
            sent,
            [
                (1, 10_247, 10_228, 101),
                (10, 100_269, 100_220, 110),
                (100, 1_000_489, 1_000_289, 200),
                (900, 9_002_442, 9_001_117, 1_000)
            ],
            "with tokens sent to the curve's account, in hundredths of the pool's: the pool's \
             price over the curve's, the furthest a buy is over, both in parts per million, and \
             what the program paid it in hundredths of its answer"
        );
    }
}

mod pumpswap {
    use dad_venue_pumpswap::accounts::PoolState;
    use dad_venue_pumpswap::{PumpSwapPool, MODULE};

    use super::*;

    const CASES: &str = "pumpswap-";

    /// **What the program says it priced a swap on**, read from the event
    /// it logs for the one swap of a transaction: the pool's base vault
    /// and quote vault before the swap, and the rates of its four shares
    /// together, in basis points (the liquidity providers', the
    /// protocol's, the creator's, and the cashback's on a coin that pays
    /// it).
    fn priced_on(logs: &[String]) -> (u64, u64, u64) {
        const BUY: [u8; 8] = [103, 244, 82, 31, 44, 245, 119, 119];
        const SELL: [u8; 8] = [62, 47, 55, 10, 165, 3, 220, 42];
        let mut events = logs
            .iter()
            .filter_map(|line| line.strip_prefix("Program data: "))
            .filter_map(dad_conformance::rpc::unbase64)
            .filter(|data| data.len() > 8 && (data[..8] == BUY || data[..8] == SELL));
        let data = events.next().expect("no event of a swap in the logs");
        assert!(events.next().is_none(), "two swaps in one transaction");
        let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
        // The cashback's rate is the word before its fee: after the
        // instruction's name on a buy, at a fixed place on a sale.
        let cashback = if data[..8] == BUY {
            let name = 401;
            let len = u32::from_le_bytes(data[name..name + 4].try_into().unwrap()) as usize;
            name + 4 + len
        } else {
            360
        };
        (
            word(48),
            word(56),
            word(72) + word(88) + word(344) + word(cashback),
        )
    }

    /// **No swap on a recorded pool is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest
    /// the pool fills; and the answer is linear, one rate both ways, and
    /// the same whatever the amount. A sale has its cost though the
    /// program pins no output of one.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 28,
                answered: 2_742,
                refused: 0,
                quoted: 2_081,
                pinned: 827,
                within_10_ppm: 9,
                within_100_ppm: 21,
                told: 22,
            }
        );
    }

    /// **A small swap is paid the spot answer by the program, and the
    /// answer is the rate of the vaults and the rates the program's event
    /// states.** A millionth of the reserve the swap pays into (the
    /// effective quote reserve for a buy, the base vault for a sale) is
    /// quoted the answer less a millionth of it and the atoms of a swap:
    /// for a buy what four atoms of quote are worth and an atom of base,
    /// for a sale four atoms of quote. The program pays the quote, and
    /// refuses the swap asked for an atom more than the answer. Its event
    /// for that swap states the two vaults and the four rates: with the
    /// virtual reserve the pool's account carries, the answer is `amount ·
    /// B · 10⁴ / (Q · (10⁴ + bps))` for a buy and `amount · Q · (10⁴ −
    /// bps) / (B · 10⁴)` for a sale, rounded up, multiplied out. The pool
    /// the swap leaves answers the same rate of its vaults as they are
    /// then.
    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        let (mut swaps, mut shallow) = (0, 0);
        for opened in opened(CASES, &MODULE) {
            let key = opened.pool.key();
            let reserves = |bench: &Bench| {
                PumpSwapPool::at(key, &bench.chain())
                    .unwrap()
                    .tracked_reserves(&bench.chain())
                    .unwrap()
            };
            let before = reserves(&opened.bench);
            if before.base == 0 || before.quote == 0 {
                continue;
            }
            let state = PoolState::decode(&opened.bench.account(&key).unwrap().data).unwrap();
            let virtual_quote = state.virtual_quote_reserves.unwrap_or(0);
            for input in ways(&*opened.pool) {
                let buy = input == opened.pool.pair().quote.mint;
                let (depth, atoms) = if buy {
                    (
                        before.quote,
                        4 * ceil(before.base.into(), before.quote.into()) + 1,
                    )
                } else {
                    (before.base, 4)
                };
                let Some(small) = small_swap(&opened, &input, depth.into(), atoms) else {
                    shallow += 1;
                    continue;
                };
                // The vaults and the rates the program priced that swap
                // on: the reserves the pool tells, and its whole fee.
                let (base, quote_vault, bps) = priced_on(&small.paid.ran.outcome.logs);
                let quote = u64::try_from(i128::from(quote_vault) + virtual_quote).unwrap();
                assert_eq!(
                    (base, quote),
                    (before.base, before.quote),
                    "{}",
                    opened.name
                );
                let rate = |worth: u64, base: u64, quote: u64| {
                    if buy {
                        is_the_rounding(
                            (worth, u128::from(10_000 + bps)),
                            (small.amount, 10_000),
                            (base.into(), 1),
                            (quote.into(), 1),
                            true,
                        )
                    } else {
                        is_the_rounding(
                            (worth, 10_000),
                            (small.amount, u128::from(10_000 - bps)),
                            (quote.into(), 1),
                            (base.into(), 1),
                            true,
                        )
                    }
                };
                assert_eq!(
                    rate(small.worth, base, quote),
                    Some(true),
                    "{}: {} of {input} is worth {} at {bps} basis points",
                    opened.name,
                    small.amount,
                    small.worth
                );
                // The pool the swap left: its vaults as the program wrote
                // them, at the same rates.
                let left = reserves(&small.after);
                let pool = again(&MODULE, &opened, &small.after);
                let after =
                    at_spot(&small.after, &*pool, &input, small.amount, Mode::ExactIn).unwrap();
                assert!(after <= small.worth, "the swap moved the price down");
                assert_eq!(
                    rate(after, left.base, left.quote),
                    Some(true),
                    "{}: after the swap",
                    opened.name
                );
                swaps += 1;
            }
        }
        assert_eq!(
            (swaps, shallow),
            (21, 7),
            "swaps run, ways too shallow for one"
        );
    }
}

mod raydium_clmm {
    use dad_conformance::spot::{ladder, left, withheld};
    use dad_num::U256;
    use dad_venue_raydium_clmm::accounts::{AmmConfig, PoolState, TickArray, TICKS_PER_ARRAY};
    use dad_venue_raydium_clmm::price::Next;
    use dad_venue_raydium_clmm::tick::sqrt_price_at_tick;
    use dad_venue_raydium_clmm::{program, MODULE};

    use super::*;

    const CASES: &str = "raydium-clmm-";
    const Q64: u128 = 1 << 64;

    /// The pool's account, as the program has it on `bench`.
    fn state(bench: &Bench, pool: &dyn Pool) -> PoolState {
        PoolState::decode(&bench.account(&pool.key()).unwrap().data).unwrap()
    }

    /// The rate of the pool's fee config, in millionths.
    fn config_rate(bench: &Bench, state: &PoolState) -> u32 {
        AmmConfig::decode(&bench.account(&state.amm_config).unwrap().data)
            .unwrap()
            .trade_fee_rate
    }

    /// **The price the program says a swap left**, read from the event it
    /// logs for the one swap of a transaction: `√P` in Q64.64, after the
    /// event's eight bytes, the pool, the signer, the two token accounts,
    /// the two amounts with their transfer fees and the direction.
    fn left_at(logs: &[String]) -> u128 {
        const SWAP_EVENT: [u8; 8] = [64, 198, 205, 232, 38, 8, 113, 226];
        let mut events = logs
            .iter()
            .filter_map(|line| line.strip_prefix("Program data: "))
            .filter_map(dad_conformance::rpc::unbase64)
            .filter(|data| data.len() > 8 && data[..8] == SWAP_EVENT);
        let data = events.next().expect("no event of a swap in the logs");
        assert!(events.next().is_none(), "two swaps in one transaction");
        assert_eq!(
            data.len(),
            221,
            "the event of a swap, as this build logs it"
        );
        u128::from_le_bytes(data[169..185].try_into().unwrap())
    }

    /// `⌈n / d⌉` of two 256-bit numbers, as a u128 that saturates.
    fn wide_ceil(n: U256, d: U256) -> u128 {
        n.div_round(&d, true)
            .and_then(|q| q.try_u128())
            .unwrap_or(u128::MAX)
    }

    /// **What a range with `liquidity` holds of the input at `sqrt_price`,
    /// and the atoms one turn can take of its output**: `L · 2⁶⁴ / √P` of
    /// token 0 or `L · √P / 2⁶⁴` of token 1; and what an atom of the input
    /// is worth (the fee leaves a whole number), what a unit of `√P` is
    /// worth in the output (the price lands on one), and two atoms of the
    /// output.
    fn depth(liquidity: u128, sqrt_price: u128, zero_for_one: bool) -> (u128, u128) {
        let square = U256::mul(sqrt_price, sqrt_price);
        let one = U256::from_parts(1, 0);
        if zero_for_one {
            (
                wide_ceil(U256::mul(liquidity, Q64), U256::from(sqrt_price)),
                wide_ceil(square, one) + liquidity.div_ceil(Q64) + 2,
            )
        } else {
            (
                U256::mul(liquidity, sqrt_price).shr(64).try_u128().unwrap(),
                wide_ceil(one, square) + wide_ceil(U256::mul(liquidity, Q64), square) + 2,
            )
        }
    }

    /// Whether `worth` is `amount` at the square of `sqrt_price`, less
    /// `rate` millionths, rounded up, multiplied out.
    fn is_the_rate(
        worth: u64,
        amount: u64,
        sqrt_price: u128,
        rate: u32,
        zero_for_one: bool,
    ) -> Option<bool> {
        let (price, one) = ((sqrt_price, sqrt_price), (Q64, Q64));
        let (n, d) = if zero_for_one {
            (price, one)
        } else {
            (one, price)
        };
        is_the_rounding(
            (worth, 1_000_000),
            (amount, u128::from(1_000_000 - rate)),
            n,
            d,
            true,
        )
    }

    /// **No swap on a recorded pool is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest
    /// the arrays hold; and the answer is linear, one rate both ways, and
    /// the same whatever the amount: an amount whose quote walks past the
    /// arrays the case holds has its answer from the first. Where the
    /// pool takes its fee from the output a pinned swap has no quote, and
    /// has its cost.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 10,
                answered: 980,
                refused: 0,
                quoted: 559,
                pinned: 425,
                within_10_ppm: 8,
                within_100_ppm: 9,
                told: 8,
            }
        );
    }

    /// **A small swap is paid the spot answer by the program, and the
    /// answer is the square of the price the program states.** A
    /// millionth of what the range the price is in holds of the input is
    /// quoted the answer less a millionth of it and the atoms of a turn,
    /// in one turn on every pool but one, whose range ends inside that
    /// millionth; the program pays the quote, and refuses the swap
    /// asked for an atom more than the answer. The event of that swap
    /// states the `√P` it left, which is the one in the pool's account:
    /// on the pool as it is then, each way, the answer is `amount · √P² /
    /// 2¹²⁸` or its inverse, less the config's rate, rounded up,
    /// multiplied out. On the pool with a dynamic fee the rate is the
    /// first turn's, which the small swap is held to and no account
    /// states. Across a mint that withholds, the answer is what the
    /// output's mint leaves of the same pool's with its mints withholding
    /// nothing, for what arrives of the amount; that one is held to the
    /// price, or, past a u64, is the most one holds where the price puts
    /// it past one.
    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        let (mut swaps, mut shallow, mut rated, mut turns, mut past) = (0, 0, 0, 0, 0);
        for opened in opened(CASES, &MODULE) {
            let before = state(&opened.bench, &*opened.pool);
            let rate = config_rate(&opened.bench, &before);
            for input in ways(&*opened.pool) {
                let zero_for_one = input == opened.pool.pair().base.mint;
                if before.liquidity == 0 {
                    shallow += 1;
                    continue;
                }
                let (in_range, atoms) = depth(before.liquidity, before.sqrt_price, zero_for_one);
                let Some(small) = small_swap(&opened, &input, in_range, atoms) else {
                    shallow += 1;
                    continue;
                };
                // In one turn, but where the range ends within that
                // millionth: the bound held there all the same.
                turns += u32::from(small.paid.quoted.walk_steps.unwrap());
                swaps += 1;
                // The price the program says the swap left, and wrote.
                let sqrt_price = left_at(&small.paid.ran.outcome.logs);
                let after = state(&small.after, &*opened.pool);
                assert_eq!(sqrt_price, after.sqrt_price, "{}", opened.name);
                assert_ne!(sqrt_price, before.sqrt_price, "{}", opened.name);
                if after.dynamic_fee.is_some() {
                    continue;
                }
                let pool = again(&MODULE, &opened, &small.after);
                // Across a mint that withholds, the pool's own answer is
                // the same pool's with its mints withholding nothing, for
                // what arrives of the amount; the answer is what the
                // output's mint leaves of it.
                let pair = opened.pool.pair();
                let free = [pair.base.mint, pair.quote.mint]
                    .into_iter()
                    .filter(|mint| withheld(&small.after, mint).is_some())
                    .fold(small.after.clone(), |bench, mint| {
                        rewritten(&bench, &mint, 0, 0)
                    });
                let own = again(&MODULE, &opened, &free);
                for (way, output, zero_for_one) in [
                    (pair.base.mint, pair.quote.mint, true),
                    (pair.quote.mint, pair.base.mint, false),
                ] {
                    let what = format!("{}: {} of {way}", opened.name, small.amount);
                    let (fee_in, fee_out) = (
                        withheld(&small.after, &way),
                        withheld(&small.after, &output),
                    );
                    let worth =
                        at_spot(&small.after, &*pool, &way, small.amount, Mode::ExactIn).unwrap();
                    let arrived = left(fee_in.as_ref(), small.amount);
                    let own_worth = at_spot(&free, &*own, &way, arrived, Mode::ExactIn).unwrap();
                    let by_hand = match own_worth {
                        u64::MAX => u64::MAX,
                        sent => left(fee_out.as_ref(), sent),
                    };
                    assert_eq!(worth, by_hand, "{what}: across what the mints withhold");
                    if own_worth == u64::MAX {
                        // Past a u64: so is the price the program states.
                        let at_price = arrived as f64 * f64::from(1_000_000 - rate) / 1e6
                            * (sqrt_price as f64 / Q64 as f64).powi(if zero_for_one {
                                2
                            } else {
                                -2
                            });
                        assert!(at_price > u64::MAX as f64, "{what}: {at_price}");
                        past += 1;
                        continue;
                    }
                    assert_eq!(
                        is_the_rate(own_worth, arrived, sqrt_price, rate, zero_for_one),
                        Some(true),
                        "{what} is worth {own_worth} after the swap"
                    );
                    rated += 1;
                }
            }
        }
        assert_eq!(
            (swaps, shallow, rated, turns, past),
            (9, 1, 15, 10, 1),
            "swaps run, ways too shallow for one, answers held to the price the program states, \
             the turns of the swaps together, and answers past a u64"
        );
    }

    /// **With no liquidity at the pool's price, the program trades the
    /// next atom at the edge of the next range, and the answer is that
    /// price.** On the pool of SOL and USDC the liquidity in range is
    /// written to nothing, and the first initialized tick each way is
    /// written as the edge of a position that begins there. Each way the
    /// answer is the square of that tick's `√P`, not of the price the
    /// account stores, which lies between the two; a small swap is quoted
    /// it in two turns, the jump and the trade; the program pays the
    /// quote, and refuses the swap asked for an atom more than the
    /// answer.
    #[test]
    fn with_no_liquidity_at_the_price_the_program_trades_at_the_next_range() {
        let opened = opened("raydium-clmm-sol-usdc", &MODULE).remove(0);
        let recorded = state(&opened.bench, &*opened.pool);
        let rate = config_rate(&opened.bench, &recorded);
        let key = opened.pool.key();
        // The array the price is in, and the first initialized tick each
        // way in it.
        let span = recorded.array_span();
        let start = recorded.tick_current.div_euclid(span) * span;
        let array_key = program::tick_array(&key, start).unwrap();
        let mut array = opened.bench.account(&array_key).unwrap();
        let ticks: Vec<(usize, i32)> = {
            let read = TickArray::decode(&array.data).unwrap();
            (0..TICKS_PER_ARRAY as usize)
                .filter_map(|i| {
                    read.tick(i)
                        .filter(|tick| tick.is_initialized())
                        .map(|tick| (i, tick.tick))
                })
                .collect()
        };
        let down = *ticks
            .iter()
            .rfind(|(_, tick)| *tick <= recorded.tick_current)
            .unwrap();
        let up = *ticks
            .iter()
            .find(|(_, tick)| *tick > recorded.tick_current)
            .unwrap();
        let liquidity = recorded.liquidity as i128;
        for ((place, _), net) in [(down, -liquidity), (up, liquidity)] {
            let slot = 44 + place * 168;
            array.data[slot + 4..slot + 20].copy_from_slice(&net.to_le_bytes());
        }
        let mut pool_account = opened.bench.account(&key).unwrap();
        pool_account.data[237..253].fill(0);
        let mut bench = opened.bench.clone();
        bench.svm.set_account(array_key, array).unwrap();
        bench.svm.set_account(key, pool_account).unwrap();
        let written = Opened {
            pool: again(&MODULE, &opened, &bench),
            bench,
            name: format!("{}, emptied", opened.name),
            case: opened.case.clone(),
        };
        assert_eq!(state(&written.bench, &*written.pool).liquidity, 0);

        let mut swaps = 0;
        for (input, zero_for_one, (_, tick)) in [
            (written.pool.pair().base.mint, true, down),
            (written.pool.pair().quote.mint, false, up),
        ] {
            let edge = sqrt_price_at_tick(tick).unwrap();
            assert_ne!(edge, recorded.sqrt_price);
            let (in_range, atoms) = depth(recorded.liquidity, edge, zero_for_one);
            let small = small_swap(&written, &input, in_range, atoms).expect("a swap");
            assert_eq!(
                small.paid.quoted.walk_steps,
                Some(2),
                "the jump, and the trade"
            );
            assert_eq!(
                is_the_rate(small.worth, small.amount, edge, rate, zero_for_one),
                Some(true),
                "{input}: at the edge of the next range"
            );
            assert_eq!(
                is_the_rate(
                    small.worth,
                    small.amount,
                    recorded.sqrt_price,
                    rate,
                    zero_for_one
                ),
                Some(false),
                "{input}: not at the price the account stores"
            );
            // The stored price would say more than the program pays: an
            // atom over the answer is already refused.
            let stored = Next::Range {
                sqrt_price: recorded.sqrt_price,
                rate,
            }
            .at(small.amount, zero_for_one, true)
            .unwrap();
            assert!(stored > small.worth, "{input}: {stored} {}", small.worth);
            // The price the program left is past the edge, in the range.
            let left = left_at(&small.paid.ran.outcome.logs);
            assert!(if zero_for_one {
                left < edge
            } else {
                left > edge
            });
            let ladder = held(&written.bench, &*written.pool, &input)
                .unwrap_or_else(|why| panic!("{input}: {why}"));
            assert!(ladder.answered > 90 && ladder.quoted > 20, "{ladder:?}");
            swaps += 1;
        }
        assert_eq!(swaps, 2);
    }

    /// **A fee that falls along the walk is paid more than the first
    /// turn's rate says, on the program.** The dynamic fee counts the
    /// groups of ticks between the price and its reference. On the
    /// recorded pool the program first sells the base twice, which walks
    /// the price down and away from the reference; five seconds later,
    /// inside the filter period, the reference is where it was, and a swap
    /// back walks toward it: each group it enters is charged less than
    /// the one before. A ladder of swaps back is quoted on that pool: the
    /// ones that end in their first turn are under the answer, and two
    /// that walk on are over it, by 0.4 and 1.5 thousandths. The program
    /// pays the larger, to the atom. None is quoted more than its amount
    /// is worth at the pool's price less the config's rate alone, which no
    /// turn is charged under.
    #[test]
    fn a_fee_that_falls_along_the_walk_is_paid_more_than_the_first_turns_rate() {
        let opened = opened("raydium-clmm-dynamic-fee", &MODULE).remove(0);
        let [quote_mint, base_mint] = ways(&*opened.pool);
        let mut bench = opened.bench.clone();
        for sold in [6_000_000_000_000u64, 12_000_000_000_000] {
            let pool = again(&MODULE, &opened, &bench);
            paid(&mut bench, &opened.case, &*pool, &base_mint, sold)
                .unwrap_or_else(|why| panic!("a sale of {sold}: {why}"));
        }
        bench.advance(5);
        let pool = again(&MODULE, &opened, &bench);
        let now = state(&bench, &*pool);
        let fee = now.dynamic_fee.unwrap();
        assert!(fee.volatility_accumulator > 0 && now.liquidity > 0);
        let config = config_rate(&bench, &now);
        let at_config = Next::Range {
            sqrt_price: now.sqrt_price,
            rate: config,
        };

        let (mut quoted, mut over, mut one_turn) = (0, Vec::new(), 0);
        for amount in ladder() {
            let Ok(back) = quote(
                &bench,
                &*pool,
                &quote_mint,
                amount,
                Mode::ExactIn,
                Walk::WIDEST,
            ) else {
                continue;
            };
            quoted += 1;
            let worth = at_spot(&bench, &*pool, &quote_mint, amount, Mode::ExactIn).unwrap();
            // At the config's rate alone: more than the answer, and no
            // quote passes it.
            let most = at_config.at(amount, false, true).unwrap();
            assert!(worth <= most && back.amount <= most, "{amount}");
            if back.walk_steps == Some(1) {
                assert!(
                    back.amount <= worth,
                    "{amount}: one turn, at the first turn's rate"
                );
                one_turn += 1;
            }
            if back.amount > worth {
                assert!(back.walk_steps > Some(1), "{amount}");
                let ppm = u128::from(back.amount - worth) * 1_000_000 / u128::from(worth);
                over.push((amount, back.walk_steps.unwrap(), ppm as u64));
            }
        }
        assert_eq!(
            (quoted, one_turn, over.as_slice()),
            (
                65,
                62,
                &[
                    (700_000_000_000_000_000, 2, 413),
                    (1_000_000_000_000_000_000, 3, 1_504)
                ][..]
            ),
            "swaps back quoted, those of one turn, and those quoted over the answer: the amount, \
             its turns, and by how many parts per million"
        );
        // The program pays the one furthest over.
        let (amount, ..) = *over.last().unwrap();
        let worth = at_spot(&bench, &*pool, &quote_mint, amount, Mode::ExactIn).unwrap();
        let paid = paid(&mut bench, &opened.case, &*pool, &quote_mint, amount)
            .unwrap_or_else(|why| panic!("{amount} back: {why}"));
        assert!(paid.received.unwrap() > worth);
        // On, away from the reference, the fee rises with the walk: no
        // swap is quoted more than the answer.
        let pool = again(&MODULE, &opened, &bench);
        let ladder = held(&bench, &*pool, &base_mint).unwrap();
        assert!(ladder.quoted > 50, "{ladder:?}");
    }
}

mod meteora_damm_v2 {
    use dad_conformance::spot::{ladder, left, withheld};
    use dad_num::U256;
    use dad_token::fee::TransferFee;
    use dad_venue_meteora_damm_v2::price::{Curve, FEE_DENOMINATOR};
    use dad_venue_meteora_damm_v2::{DammV2Pool, MODULE};

    use super::*;

    const CASES: &str = "meteora-damm-v2-";
    const Q64: u128 = 1 << 64;

    /// `⌈n / d⌉` of two 256-bit numbers, as a u128 that saturates.
    fn wide_ceil(n: U256, d: U256) -> u128 {
        n.div_round(&d, true)
            .and_then(|q| q.try_u128())
            .unwrap_or(u128::MAX)
    }

    /// The rate of a pool as it is on `bench`, for a swap that gives
    /// `input`: the fee it is charged at the clock over 10⁹, the curve,
    /// and what the two mints withhold on a transfer.
    struct Rate {
        a_to_b: bool,
        curve: Curve,
        fee: u64,
        withheld_in: Option<TransferFee>,
        withheld_out: Option<TransferFee>,
    }

    impl Rate {
        fn of(bench: &Bench, pool: &dyn Pool, input: &Address) -> Rate {
            let typed = DammV2Pool::at(pool.key(), &bench.chain()).unwrap();
            let pair = pool.pair();
            let output = pair.other(input).unwrap().mint;
            Rate {
                a_to_b: *input == pair.base.mint,
                curve: typed.tracked_reserves().unwrap().curve,
                fee: typed.fee_numerator(input, &bench.clock()).unwrap(),
                withheld_in: withheld(bench, input),
                withheld_out: withheld(bench, &output),
            }
        }

        /// Whether `worth` is what `amount` is worth at this rate: of
        /// the amount sent, what its mint leaves; of that, the square of
        /// `√P` over 2¹²⁸ or its inverse on a position, the amounts
        /// tracked on a constant product, and `(10⁹ − fee) / 10⁹`,
        /// rounded up once and multiplied out; and of what the pool
        /// sends, what the other mint leaves. `worth` is left of the
        /// least the pool can send for it or of an atom more: one of the
        /// two is that rounding.
        fn is_it(&self, worth: u64, amount: u64) -> Option<bool> {
            let arrived = left(self.withheld_in.as_ref(), amount);
            let least = match &self.withheld_out {
                Some(fee) => fee.pre_fee_amount(worth)?,
                None => worth,
            };
            let kept = u128::from(FEE_DENOMINATOR - self.fee);
            let whole = u128::from(FEE_DENOMINATOR);
            let (n, d) = match self.curve {
                Curve::Concentrated { sqrt_price, .. } if self.a_to_b => {
                    ((sqrt_price, sqrt_price), (Q64, Q64))
                }
                Curve::Concentrated { sqrt_price, .. } => ((Q64, Q64), (sqrt_price, sqrt_price)),
                Curve::Compounding { a, b } if self.a_to_b => ((b.into(), 1), (a.into(), 1)),
                Curve::Compounding { a, b } => ((a.into(), 1), (b.into(), 1)),
            };
            let mut any = Some(false);
            for sent in [Some(least), least.checked_add(1)].into_iter().flatten() {
                if left(self.withheld_out.as_ref(), sent) == worth {
                    let is = is_the_rounding((sent, whole), (arrived, kept), n, d, true)?;
                    any = Some(any? || is);
                }
            }
            any
        }

        /// **What the pool holds of the input at its price, and the atoms
        /// one swap can take of its output**: `L / √P` of token a or `L ·
        /// √P / 2¹²⁸` of token b on a position, the amount tracked on a
        /// constant product; and what an atom of the input is worth (the
        /// fee leaves a whole number), once more where the mint withholds
        /// on the way in, what a unit of `√P` is worth in the output, two
        /// atoms of the output, and one more where the mint withholds on
        /// the way out.
        fn depth(&self) -> (u128, u128) {
            let (held, atom, unit) = match self.curve {
                Curve::Concentrated {
                    sqrt_price,
                    liquidity,
                    ..
                } => {
                    let square = U256::mul(sqrt_price, sqrt_price);
                    let one = U256::from_parts(1, 0);
                    if self.a_to_b {
                        (liquidity / sqrt_price, wide_ceil(square, one), 1)
                    } else {
                        (
                            U256::mul(liquidity, sqrt_price).parts().0,
                            wide_ceil(one, square),
                            wide_ceil(U256::from(liquidity), square),
                        )
                    }
                }
                Curve::Compounding { a, b } => {
                    let (reserve_in, reserve_out) = if self.a_to_b { (a, b) } else { (b, a) };
                    (
                        reserve_in.into(),
                        ceil(reserve_out.into(), u128::from(reserve_in.max(1))),
                        0,
                    )
                }
            };
            let taxed = |fee: &Option<TransferFee>| u128::from(fee.is_some());
            (
                held,
                atom * (1 + taxed(&self.withheld_in)) + unit + 2 + taxed(&self.withheld_out),
            )
        }
    }

    /// **No swap on a recorded pool is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest
    /// the pool fills, on positions and on constant products, at every
    /// fee mode the cases have, across the two mints that withhold a fee;
    /// and the answer is linear, one rate both ways, and the same
    /// whatever the amount.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 32,
                answered: 3_121,
                refused: 0,
                quoted: 2_621,
                pinned: 1_928,
                within_10_ppm: 16,
                within_100_ppm: 25,
                told: 28,
            }
        );
    }

    /// **A small swap is paid the spot answer by the program, and the
    /// answer is the rate of what the program wrote in the pool.** A
    /// millionth of what the pool holds of the input at its price is
    /// quoted the answer less a millionth of it and the atoms of a swap;
    /// the program pays the quote, and refuses the swap asked for an atom
    /// more than the answer. Before the swap and on the pool the swap
    /// left, whose price and tracked amounts the program wrote, the
    /// answer is the rate multiplied out: the square of `√P` over 2¹²⁸
    /// or its inverse on a position, the amounts tracked on a constant
    /// product, the fee the pool tells at the clock, and what each mint
    /// withholds.
    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        let (mut swaps, mut shallow, mut products, mut across_a_fee) = (0, 0, 0, 0);
        for opened in opened(CASES, &MODULE) {
            for input in ways(&*opened.pool) {
                let before = Rate::of(&opened.bench, &*opened.pool, &input);
                let (held, atoms) = before.depth();
                let Some(small) = small_swap(&opened, &input, held, atoms) else {
                    shallow += 1;
                    continue;
                };
                assert_eq!(
                    before.is_it(small.worth, small.amount),
                    Some(true),
                    "{}: {} of {input} is worth {}",
                    opened.name,
                    small.amount,
                    small.worth
                );
                let pool = again(&MODULE, &opened, &small.after);
                let after = Rate::of(&small.after, &*pool, &input);
                assert_ne!(after.curve, before.curve, "{}", opened.name);
                let worth =
                    at_spot(&small.after, &*pool, &input, small.amount, Mode::ExactIn).unwrap();
                assert_eq!(
                    after.is_it(worth, small.amount),
                    Some(true),
                    "{}: after the swap",
                    opened.name
                );
                swaps += 1;
                products += u32::from(matches!(before.curve, Curve::Compounding { .. }));
                across_a_fee +=
                    u32::from(before.withheld_in.is_some() || before.withheld_out.is_some());
            }
        }
        assert_eq!(
            (swaps, shallow, products, across_a_fee),
            (27, 5, 6, 3),
            "swaps run, ways too shallow for one; those on a constant product, and those across \
             a mint that withholds"
        );
    }

    /// **What a mint withholds is taken as it is charged at the amount,
    /// whatever its maximum, on the program.** The recorded mint withholds
    /// 1 % up to a maximum no swap reaches. Its two schedules are written
    /// to six others: a tenth, a half and all but a ten-thousandth of a
    /// transfer, each up to a few atoms, where taken at its basis points
    /// the fee put the answer far under what the program pays; all of a
    /// transfer up to a thousand atoms and up to half a billion, where it
    /// left no answer at all; and 1 % up to ten million atoms, whose
    /// maximum is reached at a billion.
    ///
    /// At each, each way, on the ladder and on the amounts either side of
    /// where the maximum is reached and of the maximum itself:
    ///
    /// - what an amount is worth is the pool's own answer for what arrives
    ///   of it, less what the mint withholds of what the pool sends: the
    ///   pool's own answer is the same pool's across a mint that
    ///   withholds nothing, and the fee is the token program's
    ///   arithmetic, worked here;
    /// - what an amount costs is the least sent that leaves the pool the
    ///   cost of the least it can send for the amount to be left;
    /// - no quote pays more than its answer and no pinned quote takes
    ///   less than its cost, and the ladder is held to the contract's
    ///   page between the amounts the pool moves;
    /// - the program pays the quote of fourteen swaps to the atom, the
    ///   four of a billion atoms 13,981 each, and refuses each asked for
    ///   an atom more than its amount is worth.
    ///
    /// A mint that withholds all of a transfer with no maximum lets
    /// nothing through: no answer, either way, either mode, and no quote.
    #[test]
    fn a_transfer_fee_is_taken_as_charged_whatever_its_maximum() {
        let opened = opened("meteora-damm-v2-transfer-fee", &MODULE).remove(0);
        let pair = opened.pool.pair();
        let (taxed, plain) = (pair.base.mint, pair.quote.mint);
        assert!(withheld(&opened.bench, &plain).is_none());
        // The pool's own rate: the same pool, its mint withholding nothing.
        let free = rewritten(&opened.bench, &taxed, 0, 0);
        assert!(withheld(&free, &taxed).is_none());
        let own = again(&MODULE, &opened, &free);
        let own_says = |input: &Address, amount: u64, mode: Mode| {
            at_spot(&free, &*own, input, amount, mode).unwrap()
        };
        let billion = 1_000_000_000u64;
        let states: [(u16, u64); 6] = [
            (1_000, 1_000),
            (5_000, 1),
            (9_999, 1),
            (10_000, 1_000),
            (10_000, 500_000_000),
            (100, 10_000_000),
        ];
        let (mut worth_by_hand, mut cost_by_hand, mut quoted_under, mut pinned_over) = (0, 0, 0, 0);
        let (mut ran, mut for_13_981) = (0, 0);
        for (bps, maximum) in states {
            let bench = rewritten(&opened.bench, &taxed, bps, maximum);
            let pool = again(&MODULE, &opened, &bench);
            let fee = withheld(&bench, &taxed).unwrap();
            assert_eq!(
                (fee.transfer_fee_basis_points, fee.maximum_fee),
                (bps, maximum)
            );
            let what = format!("{bps} bps up to {maximum}");
            // Where the fee reaches its maximum, and the maximum itself,
            // with the atom either side of each.
            let reached = u64::try_from(u128::from(maximum) * 10_000 / u128::from(bps)).unwrap();
            let mut amounts = ladder();
            for edge in [reached, maximum, billion] {
                amounts.extend([edge.saturating_sub(1).max(1), edge, edge + 1]);
            }
            for input in [taxed, plain] {
                let (fee_in, fee_out) = if input == taxed {
                    (Some(&fee), None)
                } else {
                    (None, Some(&fee))
                };
                for &amount in &amounts {
                    // Worth.
                    let worth = at_spot(&bench, &*pool, &input, amount, Mode::ExactIn)
                        .unwrap_or_else(|why| panic!("{what}: {amount} of {input}: {why}"));
                    let arrived = left(fee_in, amount);
                    let by_hand = match arrived {
                        0 => 0,
                        _ => match own_says(&input, arrived, Mode::ExactIn) {
                            u64::MAX => u64::MAX,
                            sent => left(fee_out, sent),
                        },
                    };
                    assert_eq!(worth, by_hand, "{what}: {amount} of {input}");
                    worth_by_hand += 1;
                    if let Ok(quoted) =
                        quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    {
                        assert!(
                            quoted.amount <= worth,
                            "{what}: {amount} of {input}: quoted {} and worth {worth}",
                            quoted.amount
                        );
                        quoted_under += 1;
                    }
                    // Cost.
                    let cost = at_spot(&bench, &*pool, &input, amount, Mode::ExactOut).unwrap();
                    let sent = match fee_out {
                        Some(fee) => fee.pre_fee_amount(amount),
                        None => Some(amount),
                    };
                    let by_hand = sent
                        .map(|sent| own_says(&input, sent, Mode::ExactOut))
                        .filter(|takes| *takes != u64::MAX)
                        .and_then(|takes| match fee_in {
                            Some(fee) => fee.pre_fee_amount(takes),
                            None => Some(takes),
                        })
                        .unwrap_or(u64::MAX);
                    assert_eq!(cost, by_hand, "{what}: {amount} of the output of {input}");
                    cost_by_hand += 1;
                    if let Ok(pinned) =
                        quote(&bench, &*pool, &input, amount, Mode::ExactOut, Walk::WIDEST)
                    {
                        assert!(pinned.amount >= cost, "{what}: {amount}: {}", pinned.amount);
                        pinned_over += 1;
                    }
                }
                held(&bench, &*pool, &input)
                    .unwrap_or_else(|why| panic!("{what}, {input} in: {why}"));
            }
            // On the program: a billion atoms of the mint in, and the
            // amounts either side of where its maximum is reached; and the
            // other way, a swap that is paid across it.
            let mut swaps = vec![(taxed, billion), (plain, 1_000_000)];
            if reached == billion {
                swaps.extend([(taxed, billion - 1), (taxed, billion + 1)]);
            }
            for (input, amount) in swaps {
                let worth = at_spot(&bench, &*pool, &input, amount, Mode::ExactIn).unwrap();
                let mut after = bench.clone();
                let paid = paid(&mut after, &opened.case, &*pool, &input, amount)
                    .unwrap_or_else(|why| panic!("{what}: {amount} of {input}: {why}"));
                assert!(paid.quoted.amount <= worth && paid.quoted.amount != 0);
                refuses_more(&bench, &*pool, &input, amount, worth + 1)
                    .unwrap_or_else(|why| panic!("{what}: {amount} of {input}: {why}"));
                ran += 1;
                for_13_981 += u32::from(input == taxed && paid.quoted.amount == 13_981);
            }
        }
        assert_eq!(
            (
                worth_by_hand,
                cost_by_hand,
                quoted_under,
                pinned_over,
                ran,
                for_13_981
            ),
            (1_260, 1_260, 1_027, 723, 14, 4),
            "answers and costs worked by hand; quotes held under the answer and pinned quotes \
             over the cost; swaps run on the program, and those paid 13,981"
        );

        // All of every transfer: nothing trades across the mint.
        let none = rewritten(&opened.bench, &taxed, 10_000, u64::MAX);
        let pool = again(&MODULE, &opened, &none);
        for input in [taxed, plain] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                for amount in [1, billion, u64::MAX] {
                    assert_eq!(
                        at_spot(&none, &*pool, &input, amount, mode),
                        Err(dad_venue::Refusal::NoDepth)
                    );
                    assert!(quote(&none, &*pool, &input, amount, mode, Walk::WIDEST).is_err());
                }
            }
        }
    }
}

mod fluxbeam {
    use dad_venue_fluxbeam::{price, FluxBeamPool, MODULE};

    use super::*;

    const CASES: &str = "fluxbeam-";

    fn gcd(mut a: u128, mut b: u128) -> u128 {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    }

    /// **No swap on a recorded pool is quoted more than its amount is
    /// worth at the spot rate and the bound the pool declares**, each way,
    /// from an atom to the largest the pool fills; and the answer is
    /// linear, one rate both ways, and refused for the pool's state alone.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 22,
                answered: 1_762,
                refused: 384,
                quoted: 1_425,
                pinned: 0,
                within_10_ppm: 9,
                within_100_ppm: 13,
                told: 14,
            }
        );
    }

    /// **A small swap is paid the spot answer by the program, and the
    /// answer is the rate of the two vaults and the two fees.** A
    /// millionth of the reserve the swap pays into is quoted the answer
    /// less a millionth of it, what an atom of each fee rounded down is
    /// worth, and the atom its output is rounded down by; the program pays
    /// the quote, and refuses the swap asked for an atom more than the
    /// answer. The vaults' balances before the swap and the fees' two
    /// fractions in the pool's account are the rate: the answer is
    /// `amount · R_out · kept / (R_in · whole)` rounded up, multiplied out.
    ///
    /// A way with no such swap is counted by why: a millionth of its
    /// reserve is under a thousand atoms, or a mint of the pool withholds
    /// on a transfer, where the rate is the module's page's and the
    /// ladder holds it.
    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        let (mut swaps, mut shallow, mut taxed) = (0, 0, 0);
        for opened in opened(CASES, &MODULE) {
            let chain = opened.bench.chain();
            let typed = FluxBeamPool::at(opened.pool.key(), &chain).unwrap();
            let Ok(reserves) = typed.tracked_reserves(&chain) else {
                continue;
            };
            let state = dad_venue_fluxbeam::accounts::PoolState::decode(
                &opened.bench.account(&opened.pool.key()).unwrap().data,
            )
            .unwrap();
            // A curve the module does not price answers nothing here.
            if state.curve != 0 {
                continue;
            }
            let (kept, whole) = price::left(&state.fees).unwrap();
            let withholds = [opened.pool.pair().base, opened.pool.pair().quote]
                .iter()
                .any(|side| {
                    dad_token::mint::transfer_fee(&chain, &side.mint, &side.token_program)
                        .unwrap()
                        .is_some()
                });
            for input in ways(&*opened.pool) {
                let a_in = input == opened.pool.pair().base.mint;
                let (reserve_in, reserve_out) = if a_in {
                    (reserves.a, reserves.b)
                } else {
                    (reserves.b, reserves.a)
                };
                if reserve_in == 0 || reserve_out == 0 {
                    continue;
                }
                if withholds {
                    taxed += 1;
                    continue;
                }
                let atoms = ceil(reserve_out.into(), reserve_in.into()) + 1;
                // A millionth of the reserve, down to a whole number of
                // each fee's denominator: the fees are their fractions to
                // the atom, and the floors leave the swap nothing over
                // the answer (the bound the pool declares is nothing).
                let denominator = |fee: dad_venue_fluxbeam::accounts::Fraction| {
                    let d = u128::from(fee.denominator.max(1));
                    d / gcd(u128::from(fee.numerator), d)
                };
                let a = denominator(state.fees.trade);
                let b = denominator(state.fees.owner_trade);
                let whole_fees = a / gcd(a, b) * b;
                let depth =
                    u128::from(reserve_in) / 1_000_000 / whole_fees * whole_fees * 1_000_000;
                let Some(small) = small_swap(&opened, &input, depth, atoms) else {
                    match at_spot(&opened.bench, &*opened.pool, &input, 1, Mode::ExactIn) {
                        Ok(_) => {
                            assert!(depth / 1_000_000 < 1_000, "{}", opened.name);
                            shallow += 1;
                        }
                        Err(refusal) => panic!("{}: {refusal}", opened.name),
                    }
                    continue;
                };
                assert_eq!(
                    is_the_rounding(
                        (small.worth, whole),
                        (small.amount, kept),
                        (reserve_out.into(), 1),
                        (reserve_in.into(), 1),
                        true
                    ),
                    Some(true),
                    "{}: {} of {input} is worth {}",
                    opened.name,
                    small.amount,
                    small.worth
                );
                let pool = again(&MODULE, &opened, &small.after);
                let after =
                    at_spot(&small.after, &*pool, &input, small.amount, Mode::ExactIn).unwrap();
                assert!(after <= small.worth, "the swap moved the price down");
                swaps += 1;
            }
        }
        assert_eq!(
            (swaps, shallow, taxed),
            (6, 4, 8),
            "swaps run, ways too shallow for one, ways across a mint that withholds"
        );
    }
}

mod raydium_v4 {
    use dad_venue::Refusal;
    use dad_venue_raydium_v4::{V4Pool, MODULE};

    use super::*;

    const CASES: &str = "raydium-v4-";

    /// What the program says it priced a swap on, read from the line it
    /// logs: the pool's coin and pc reserves before the swap.
    fn logged(logs: &[String]) -> (u64, u64) {
        let mut lines = logs
            .iter()
            .filter_map(|line| line.strip_prefix("Program log: ray_log: "))
            .filter_map(dad_conformance::rpc::unbase64);
        let data = lines.next().expect("no line of a swap in the logs");
        assert!(lines.next().is_none(), "two swaps in one transaction");
        assert_eq!(
            (data.len(), data[0]),
            (57, 3),
            "a swap with its input pinned"
        );
        let word = |at: usize| u64::from_le_bytes(data[at..at + 8].try_into().unwrap());
        (word(33), word(41))
    }

    /// **No swap on a recorded pool is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest
    /// the pool fills; and the answer is linear, one rate both ways, and
    /// refused for the pool's state alone: the two pools that do not
    /// trade (a frozen vault, not open yet) refuse every amount as their
    /// quotes do.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 18,
                answered: 1_368,
                refused: 384,
                quoted: 1_083,
                pinned: 756,
                within_10_ppm: 10,
                within_100_ppm: 12,
                told: 12,
            }
        );
    }

    /// **A small swap is paid the spot answer by the program, and the
    /// answer is the rate of the reserves the program says it priced
    /// on.** A millionth of the reserve the swap pays into is quoted the
    /// answer less a millionth of it, what the atom its fee is rounded up
    /// by is worth, and the atom its output is rounded down by; the
    /// program pays the quote, and refuses the swap asked for an atom
    /// more than the answer. The two reserves it logs for that swap and
    /// the fee's fraction in the pool's account are the rate: the answer
    /// is `amount · R_out · (d − n) / (R_in · d)` rounded up, multiplied
    /// out.
    ///
    /// A way with no such swap is counted by why: a millionth of its
    /// reserve is under a thousand atoms, or its pool does not trade and
    /// refuses the answer as it refuses a quote. A pool the module tells
    /// no reserves of, one with a frozen vault, is left out.
    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        let (mut swaps, mut shallow, mut shut) = (0, 0, 0);
        for opened in opened(CASES, &MODULE) {
            let typed = V4Pool::at(opened.pool.key(), &opened.bench.chain()).unwrap();
            let Ok(reserves) = typed.tracked_reserves(&opened.bench.chain()) else {
                continue;
            };
            let fee = typed.fee();
            for input in ways(&*opened.pool) {
                let coin_in = input == opened.pool.pair().base.mint;
                let (reserve_in, reserve_out) = if coin_in {
                    (reserves.coin, reserves.pc)
                } else {
                    (reserves.pc, reserves.coin)
                };
                if reserve_in == 0 {
                    continue;
                }
                let atoms = ceil(reserve_out.into(), reserve_in.into()) + 1;
                let Some(small) = small_swap(&opened, &input, reserve_in.into(), atoms) else {
                    match at_spot(&opened.bench, &*opened.pool, &input, 1, Mode::ExactIn) {
                        Ok(_) => {
                            assert!(reserve_in / 1_000_000 < 1_000, "{}", opened.name);
                            shallow += 1;
                        }
                        Err(Refusal::Inactive(_)) => shut += 1,
                        Err(refusal) => panic!("{}: {refusal}", opened.name),
                    }
                    continue;
                };
                // The reserves the program priced that swap on.
                let (coin, pc) = logged(&small.paid.ran.outcome.logs);
                let (logged_in, logged_out) = if coin_in { (coin, pc) } else { (pc, coin) };
                assert_eq!(
                    is_the_rounding(
                        (small.worth, fee.denominator.into()),
                        (small.amount, (fee.denominator - fee.numerator).into()),
                        (logged_out.into(), 1),
                        (logged_in.into(), 1),
                        true
                    ),
                    Some(true),
                    "{}: {} of {input} is worth {}",
                    opened.name,
                    small.amount,
                    small.worth
                );
                // And the pool the swap left answers the rate of the
                // vaults the program wrote, less the fees the pool owes.
                let left = V4Pool::at(opened.pool.key(), &small.after.chain())
                    .unwrap()
                    .tracked_reserves(&small.after.chain())
                    .unwrap();
                let (left_in, left_out) = if coin_in {
                    (left.coin, left.pc)
                } else {
                    (left.pc, left.coin)
                };
                assert!(left_in > reserve_in && left_out < reserve_out);
                let pool = again(&MODULE, &opened, &small.after);
                let after =
                    at_spot(&small.after, &*pool, &input, small.amount, Mode::ExactIn).unwrap();
                assert!(after <= small.worth, "the swap moved the price down");
                assert_eq!(
                    is_the_rounding(
                        (after, fee.denominator.into()),
                        (small.amount, (fee.denominator - fee.numerator).into()),
                        (left_out.into(), 1),
                        (left_in.into(), 1),
                        true
                    ),
                    Some(true),
                    "{}: after the swap",
                    opened.name
                );
                swaps += 1;
            }
        }
        assert_eq!(
            (swaps, shallow, shut),
            (11, 3, 2),
            "swaps run, ways too shallow for one, ways of a pool that does not trade"
        );
    }
    /// The amount a token account holds written to `amount`, and its
    /// lamports with it where it is wrapped SOL.
    fn holds(bench: &mut Bench, account: &Address, amount: u64) {
        let mut written = bench.account(account).unwrap();
        let held = u64::from_le_bytes(written.data[64..72].try_into().unwrap());
        written.data[64..72].copy_from_slice(&amount.to_le_bytes());
        if written.data[109..113] == [1, 0, 0, 0] {
            written.lamports = written.lamports - held + amount;
        }
        bench.svm.set_account(*account, written).unwrap();
    }

    /// **A sale worth more than a u64 holds is read by what its output
    /// costs, and declined, on the program.** The pool of SOL and USDC is
    /// written to price one SOL against 1.8 · 10¹⁹ atoms of USDC, nearly
    /// all a balance can be, and a hundred SOL are sold to it: a hundred
    /// times the pool. The program pays the quote to the atom, 99
    /// hundredths of the vault, and refuses the sale asked for an atom
    /// more.
    ///
    /// What the hundred SOL are worth at the spot rate is a hundred times
    /// the vault, past a u64: the answer is the most one holds. Taken for
    /// a number it reads the sale at 339 bps, and the guard served it. It
    /// is no number: forward the sale is not read, and backward what it
    /// was paid costs 0.99 SOL of the hundred it gave. It reads 9,900 bps,
    /// which is what it lost, and is declined.
    #[test]
    fn a_sale_worth_more_than_a_u64_is_read_by_what_its_output_costs() {
        use dad_search::guard::{
            check, impact_bps, Against, Amounts, AtSpot, Declined, FeeSide, Limits, Reference, Step,
        };
        use dad_venue_raydium_v4::accounts::AmmInfo;

        let opened = opened("raydium-v4-sol-usdc", &MODULE).remove(0);
        let pair = opened.pool.pair();
        let (sol, usdc) = (pair.base.mint, pair.quote.mint);
        assert_eq!(sol, dad_token::address::WRAPPED_SOL_MINT);
        let state =
            AmmInfo::decode(&opened.bench.account(&opened.pool.key()).unwrap().data).unwrap();
        // One SOL the pool's own, and 1.8 · 10¹⁹ atoms of USDC.
        let mut bench = opened.bench.clone();
        let one_sol = 1_000_000_000u64;
        holds(
            &mut bench,
            &state.coin_vault,
            state.need_take_pnl_coin + one_sol,
        );
        holds(&mut bench, &state.pc_vault, 18_000_000_000_000_000_000);
        let pool = again(&MODULE, &opened, &bench);
        let amount = 100 * one_sol;
        let quoted = quote(&bench, &*pool, &sol, amount, Mode::ExactIn, Walk::WIDEST).unwrap();
        let trade = Amounts {
            amount_in: amount,
            amount_out: quoted.amount,
        };
        // The answers, each way.
        let worth = at_spot(&bench, &*pool, &sol, amount, Mode::ExactIn).unwrap();
        let cost = at_spot(&bench, &*pool, &sol, quoted.amount, Mode::ExactOut).unwrap();
        assert_eq!(worth, u64::MAX);
        // Taken for a number, the cut answer serves the sale.
        let step = Step {
            amount_in: amount,
            amount_out: quoted.amount,
            fee: quoted.fee_amount,
            fee_side: if quoted.fee_mint == sol {
                FeeSide::Input
            } else {
                FeeSide::Output
            },
        };
        let as_a_number = Reference {
            against: Against::Own,
            price: Amounts {
                amount_in: amount,
                amount_out: worth,
            },
        };
        let served = check(&[&[step]], trade, &[as_a_number], Limits::DEFAULT).unwrap();
        // As the guard's page says to build it.
        // SOL and USDC withhold nothing of a transfer.
        let own = Reference::own(&[AtSpot {
            route: trade,
            worth: &[worth],
            cost: &[cost],
            proportional: true,
        }]);
        let verdict = check(&[&[step]], trade, &[own], Limits::DEFAULT);
        assert_eq!(
            (
                quoted.amount,
                cost,
                served.impact.map(|impact| impact.bps),
                impact_bps(trade, own.price),
                verdict
            ),
            (
                17_821_339_950_372_208_436,
                992_555_831,
                Some(339),
                Some(9_900),
                Err(Declined::Impact {
                    bps: 9_900,
                    limit: 1_000,
                    against: Against::Own
                })
            ),
            "what the sale is quoted, what that costs at the spot rate, how it read against a \
             cut answer, how it reads, and the guard's verdict"
        );
        // The program pays the quote, and no atom more.
        let mut after = bench.clone();
        let paid = paid(&mut after, &opened.case, &*pool, &sol, amount).unwrap();
        assert_eq!(paid.received, Some(quoted.amount));
        refuses_more(&bench, &*pool, &sol, amount, quoted.amount + 1).unwrap();
        let _ = usdc;
    }
}

mod raydium_cpmm {
    use dad_venue_raydium_cpmm::MODULE;

    use super::*;

    const CASES: &str = "raydium-cpmm-";

    /// **No swap on a recorded pool is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest
    /// it fills; and the answer is linear, one rate both ways, and
    /// refused for the pool's state alone. The swaps on the program are
    /// held to the answer by the module's own proofs on its bench.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 52,
                answered: 5_088,
                refused: 0,
                quoted: 4_547,
                pinned: 2_455,
                within_10_ppm: 16,
                within_100_ppm: 28,
                told: 31,
            }
        );
    }
}

mod gavel {
    use dad_conformance::proof::{request, swap};
    use dad_venue_gavel::program::PROGRAM;
    use dad_venue_gavel::{GavelPool, MODULE};

    use super::*;

    const CASES: &str = "gavel-";

    fn gcd(mut a: u64, mut b: u64) -> u64 {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    }

    /// **A Plasma pool's curve pays no swap more than the answer at its
    /// spot rate and the bound it declares**, each way and pinned, from an
    /// atom to the largest the pool fills: the rate is the reserves' less
    /// the fee, and a pool with no shares or no reserve is refused for its
    /// state alone.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 12,
                answered: 977,
                refused: 192,
                quoted: 856,
                pinned: 621,
                within_10_ppm: 9,
                within_100_ppm: 10,
                told: 10,
            }
        );
    }

    /// **A small swap is paid the spot answer by the program, and the
    /// answer is the rate of the two reserves the pool's account tracks
    /// and its fee.** A millionth of the reserve the swap pays into, a
    /// whole number of the fee's denominator so that a buy's fee leaves no
    /// part of an atom, is quoted the answer less a millionth of it and the atom its
    /// output is rounded down by; the program pays the quote, and refuses
    /// the swap asked for an atom more than the answer for its limit (its
    /// builtin `InvalidArgument`, where other programs have an error of
    /// their own). The recorded snapshots are of windows long past: a swap
    /// now finds no order, and the answer is `amount · R_out · (10⁴ − f) /
    /// (R_in · 10⁴)` rounded up, multiplied out.
    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        let (mut swaps, mut shallow, mut empty) = (0, 0, 0);
        for opened in opened(CASES, &MODULE) {
            let Opened {
                name,
                case,
                bench,
                pool,
            } = &opened;
            let amm = *GavelPool::at(pool.key(), &bench.chain()).unwrap().amm();
            if amm.total_lp_shares == 0 {
                empty += 1;
                continue;
            }
            let kept = 10_000 - u128::from(amm.fee_bps);
            for input in ways(&**pool) {
                let buy = input == pool.pair().quote.mint;
                let (reserve_in, reserve_out) = if buy {
                    (amm.quote, amm.base)
                } else {
                    (amm.base, amm.quote)
                };
                let atoms = ceil(reserve_out.into(), reserve_in.into()) + 1;
                // A whole number of the fee's denominator: a buy's fee is then
                // whole atoms, and leaves the swap nothing over the answer.
                let whole = 10_000 / gcd(10_000, u64::from(amm.fee_bps).max(1));
                let amount = reserve_in / 1_000_000 / whole * whole;
                if amount < 1_000 {
                    shallow += 1;
                    continue;
                }
                let what = format!("{name}: {amount} of {input}");
                let quoted = quote(bench, &**pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                let worth = at_spot(bench, &**pool, &input, amount, Mode::ExactIn)
                    .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                let bound = u128::from(worth.div_ceil(1_000_000)) + atoms;
                assert!(
                    quoted.amount <= worth && u128::from(worth - quoted.amount) <= bound,
                    "{what}: quoted {} and worth {worth}, past {bound}",
                    quoted.amount
                );
                assert_eq!(
                    is_the_rounding(
                        (worth, 10_000),
                        (amount, kept),
                        (reserve_out.into(), 1),
                        (reserve_in.into(), 1),
                        true
                    ),
                    Some(true),
                    "{what}: worth {worth}"
                );
                let mut after = bench.clone();
                let paid = paid(&mut after, case, &**pool, &input, amount)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(paid.quoted, quoted, "{what}");
                let mut more = bench.clone();
                let req = request(&more, &**pool, &input, amount, worth + 1, Mode::ExactIn);
                let why = swap(&mut more, &**pool, &req)
                    .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                    .outcome
                    .expect_err("the program paid an atom over the answer");
                assert!(
                    why.starts_with("InstructionError(")
                        && why.contains(", InvalidArgument) | ")
                        && why.contains(&format!("Program {PROGRAM} failed")),
                    "{what}: asked {}: {why}",
                    worth + 1
                );
                swaps += 1;
            }
        }
        assert_eq!(
            (swaps, shallow, empty),
            (8, 2, 1),
            "swaps run, ways too shallow for one, pools with no LP shares"
        );
    }
}

mod heaven {
    use dad_conformance::spot::ladder;
    use dad_venue_heaven::accounts::PoolState;
    use dad_venue_heaven::MODULE;

    use super::*;

    const CASES: &str = "heaven-";

    /// The groups of fees a swap can be charged by: the most atoms its
    /// fees can round off.
    const CHARGED: u128 = 4;

    /// **The least amount the curve's own impact covers the fees'
    /// rounding at**: past it, a swap loses more to its size than the
    /// floors of its fees leave it, `k · R_in · (R_in + n) ≤ n²` with `n`
    /// what enters the curve, so no swap is quoted over the answer. Under
    /// it a swap is paid over the answer by less than the bound the
    /// module's page states.
    fn covered(pool: &dyn Pool, bench: &Bench, input: &Address) -> u64 {
        let state = PoolState::decode(&bench.account(&pool.key()).unwrap().data).unwrap();
        let buy = *input == pool.pair().quote.mint;
        let (reserve_in, reserve_out) = if buy {
            (state.quote_reserve, state.base_reserve)
        } else {
            (state.base_reserve, state.quote_reserve)
        };
        let (r_in, r_out) = (u128::from(reserve_in), u128::from(reserve_out));
        // A buy's floors leave at most k lamports more in the curve; a
        // sale's at most k lamports more out of it, which is `k · R_in /
        // R_out` of the coin at the price.
        let atoms = if buy {
            CHARGED
        } else {
            (CHARGED * r_in).div_ceil(r_out.max(1))
        };
        let mut n: u128 = 1;
        while n * n < atoms * r_in * 2 {
            n *= 2;
        }
        // A fee of 10⁴ bps at most takes the rest: twice what enters.
        u64::try_from(n * 2).unwrap_or(u64::MAX)
    }

    /// **No swap on a recorded pool is quoted more than its amount is
    /// worth at the spot rate and the bound the pool declares for it**
    /// (`Pool::small_trade_bound`), each way, on the whole ladder from an
    /// atom to the largest it fills; and the answer is linear, one rate
    /// both ways, and refused for the pool's state alone. The bound is
    /// nothing from where the curve covers the fees' rounding, and under
    /// that **less than the bound the module's page states** with every
    /// group charging: `4 · B / Q` of the coin on a buy, four lamports on
    /// a sale.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer_and_its_declared_bound() {
        let mut all = Ladders::default();
        let (mut beaten, mut declared) = (0u32, 0u32);
        let mut deep_lamport = None;
        for Opened {
            name, bench, pool, ..
        } in opened(CASES, &MODULE)
        {
            let state = PoolState::decode(&bench.account(&pool.key()).unwrap().data).unwrap();
            // A lamport into the deep pool: its fees all floored away.
            if name == "heaven-deep" {
                let sol = pool.pair().quote.mint;
                deep_lamport = Some((
                    at_spot(&bench, &*pool, &sol, 1, Mode::ExactIn).unwrap(),
                    beats(&bench, &*pool, &sol, 1, Mode::ExactIn),
                    quote(&bench, &*pool, &sol, 1, Mode::ExactIn, Walk::WIDEST)
                        .unwrap()
                        .amount,
                ));
            }
            for input in ways(&*pool) {
                let held = held(&bench, &*pool, &input)
                    .unwrap_or_else(|why| panic!("{name}, {input} in: {why}"));
                all.ways += 1;
                all.answered += held.answered;
                all.refused += held.refused;
                all.quoted += held.quoted;
                all.pinned += held.pinned;
                all.within_10_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 10));
                all.within_100_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 100));
                all.told += u32::from(held.pointed != 0);
                beaten += held.beaten;
                let page = if input == pool.pair().quote.mint {
                    (CHARGED * u128::from(state.base_reserve))
                        .div_ceil(u128::from(state.quote_reserve))
                } else {
                    CHARGED
                };
                for amount in ladder() {
                    let bound = beats(&bench, &*pool, &input, amount, Mode::ExactIn);
                    assert!(
                        u128::from(bound) < page,
                        "{name}, {amount} of {input}: declares {bound}, the page {page}"
                    );
                    declared += u32::from(bound != 0);
                }
            }
        }
        assert_eq!(
            (all, beaten, declared),
            (
                Ladders {
                    ways: 10,
                    answered: 975,
                    refused: 0,
                    quoted: 780,
                    pinned: 0,
                    within_10_ppm: 10,
                    within_100_ppm: 10,
                    told: 8,
                },
                81,
                314
            ),
            "the ladders, the quotes over their answer within the bound, and the amounts of the \
             ladder with a bound"
        );
        // Its answer, its bound, and what it is paid: an atom under the
        // two, which a trade's own price reads as no loss (bps).
        let (answer, bound, paid) = deep_lamport.expect("the deep pool");
        let read = dad_search::guard::impact_bps(
            dad_search::guard::Amounts {
                amount_in: 1,
                amount_out: paid,
            },
            dad_search::guard::Amounts {
                amount_in: 1,
                amount_out: answer + bound,
            },
        );
        assert_eq!(
            (answer, bound, paid, read),
            (117_401, 1_788, 119_188, Some(0)),
            "a lamport into the deep pool"
        );
    }

    /// **A small swap on the program**: on every recorded pool, each way,
    /// a swap of the least amount whose curve covers its fees' rounding,
    /// or of a ten-thousandth of what the pool holds of the input where
    /// that is more, is quoted no more than its answer and the bound the
    /// pool declares, the program pays the quote, and the same swap asked
    /// for an atom more than those is refused by the program. So is the
    /// least amount of the ladder whose quote beats its answer, where a
    /// way has one: the program pays it over the answer, and no more
    /// than the bound.
    #[test]
    fn a_small_swap_is_paid_no_more_than_its_answer_on_the_program() {
        let (mut swaps, mut over) = (0, 0);
        let mut nearest_ppm = u64::MAX;
        for Opened {
            name,
            case,
            bench,
            pool,
        } in opened(CASES, &MODULE)
        {
            let state = PoolState::decode(&bench.account(&pool.key()).unwrap().data).unwrap();
            for input in ways(&*pool) {
                let buy = input == pool.pair().quote.mint;
                let reserve = if buy {
                    state.quote_reserve
                } else {
                    state.base_reserve
                };
                let amount = covered(&*pool, &bench, &input).max(reserve / 10_000);
                let answer = at_spot(&bench, &*pool, &input, amount, Mode::ExactIn).unwrap();
                let bound = beats(&bench, &*pool, &input, amount, Mode::ExactIn);
                let mut after = bench.clone();
                let done = paid(&mut after, &case, &*pool, &input, amount)
                    .unwrap_or_else(|why| panic!("{name}, {amount} of {input}: {why}"));
                assert!(done.quoted.amount <= answer + bound, "{name}: {amount}");
                refuses_more(&bench, &*pool, &input, amount, answer + bound + 1)
                    .unwrap_or_else(|why| panic!("{name}, {amount} of {input}: {why}"));
                let short = u128::from(answer.saturating_sub(done.quoted.amount)) * 1_000_000;
                nearest_ppm = nearest_ppm.min(
                    u64::try_from(short.div_ceil(u128::from(answer.max(1)))).unwrap_or(u64::MAX),
                );
                swaps += 1;
                // The least amount of the ladder whose quote beats its
                // answer.
                let beating = ladder().into_iter().find(|&amount| {
                    let answer = at_spot(&bench, &*pool, &input, amount, Mode::ExactIn);
                    quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                        .is_ok_and(|quoted| answer.is_ok_and(|answer| quoted.amount > answer))
                });
                if let Some(amount) = beating {
                    let answer = at_spot(&bench, &*pool, &input, amount, Mode::ExactIn).unwrap();
                    let bound = beats(&bench, &*pool, &input, amount, Mode::ExactIn);
                    let mut after = bench.clone();
                    let done = paid(&mut after, &case, &*pool, &input, amount)
                        .unwrap_or_else(|why| panic!("{name}, {amount} of {input}: {why}"));
                    assert!(
                        done.quoted.amount > answer && done.quoted.amount <= answer + bound,
                        "{name}: {amount}"
                    );
                    refuses_more(&bench, &*pool, &input, amount, answer + bound + 1)
                        .unwrap_or_else(|why| panic!("{name}, {amount} of {input}: {why}"));
                    over += 1;
                }
            }
        }
        assert_eq!(
            (swaps, nearest_ppm, over),
            (10, 98, 8),
            "small swaps, the nearest of them to its answer, swaps paid over it on the program"
        );
    }
}

mod meteora_dbc {
    use dad_venue_meteora_dbc::MODULE;

    use super::*;

    const CASES: &str = "meteora-dbc-";

    /// **No swap on a recorded curve is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest
    /// it fills; and the answer is linear, one rate both ways, and
    /// refused for the curve's state alone. The swaps on the program are
    /// held to the answer by the module's own proofs on its bench.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 36,
                answered: 2_738,
                refused: 768,
                quoted: 1_195,
                pinned: 1_532,
                within_10_ppm: 13,
                within_100_ppm: 24,
                told: 23,
            }
        );
    }
}

mod meteora_dlmm {
    use dad_venue_meteora_dlmm::MODULE;

    use super::*;

    const CASES: &str = "meteora-dlmm-";

    /// **The ways whose first bin holds a few atoms and the next ones the
    /// rest**: a pair and the mint that goes in. There every amount of the
    /// ladder that can tell walks past the first bin into bins of fees
    /// that rise with the square of the bins crossed, and the three quotes
    /// the check asks point past the first bin's price, which no swap of
    /// those amounts sees whole (the check's page names such a state). The
    /// answer is held there by the module's own numbers: every quote of
    /// the ladder is under it, a pinned one over it, and on the bench of
    /// the module a swap within the first bin is paid it, less its atoms,
    /// by the program.
    const FIRST_BIN_OF_A_FEW_ATOMS: [(&str, &str); 4] = [
        (
            "meteora-dlmm-extension-over",
            "cbbtcf3aa214zXHbiAZQwf4122FBYbraNdFqgw4iMij",
        ),
        (
            "meteora-dlmm-holes",
            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
        ),
        (
            "meteora-dlmm-limit-orders",
            "So11111111111111111111111111111111111111112",
        ),
        (
            "meteora-dlmm-sol-usdc",
            "So11111111111111111111111111111111111111112",
        ),
    ];

    /// **No swap on a recorded pair is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest
    /// it fills; and the answer is linear, one rate both ways, and
    /// refused for the pair's state alone. The swaps on the program are
    /// held to the answer by the module's own proofs on its bench.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders_but(CASES, &MODULE, &FIRST_BIN_OF_A_FEW_ATOMS),
            Ladders {
                ways: 26,
                answered: 2_352,
                refused: 192,
                quoted: 1_320,
                pinned: 1_419,
                within_10_ppm: 23,
                within_100_ppm: 24,
                told: 23,
            }
        );
    }
}

mod moonit {
    use dad_venue_moonit::MODULE;

    use super::*;

    const CASES: &str = "moonit-";

    /// **No trade on a recorded curve is quoted more than its amount is
    /// worth at the spot rate and the bound the curve declares for it**
    /// (`Pool::small_trade_bound`: the fee rounded down, and a pinned
    /// trade's fee on top), each way, from an atom to the largest the
    /// curve fills; and the answer is linear, one rate both ways, and
    /// refused for the curve's state alone. The module's own tests hold
    /// the bound under its page's; the small trades on the program are
    /// its own proof on its bench.
    #[test]
    fn no_trade_is_quoted_more_than_the_spot_answer_and_its_declared_bound() {
        let mut all = Ladders::default();
        let mut beaten = 0;
        for Opened {
            name, bench, pool, ..
        } in opened(CASES, &MODULE)
        {
            for input in ways(&*pool) {
                let held = held(&bench, &*pool, &input)
                    .unwrap_or_else(|why| panic!("{name}, {input} in: {why}"));
                all.ways += 1;
                all.answered += held.answered;
                all.refused += held.refused;
                all.quoted += held.quoted;
                all.pinned += held.pinned;
                all.within_10_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 10));
                all.within_100_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 100));
                all.told += u32::from(held.pointed != 0);
                beaten += held.beaten;
            }
        }
        assert_eq!(
            (all, beaten),
            (
                Ladders {
                    ways: 18,
                    answered: 1_372,
                    refused: 384,
                    quoted: 778,
                    pinned: 504,
                    within_10_ppm: 14,
                    within_100_ppm: 14,
                    told: 14,
                },
                365
            ),
            "the ladders, and the quotes that beat their answer within the bound"
        );
    }
}

mod orca_whirlpool {
    use dad_venue_orca_whirlpool::MODULE;

    use super::*;

    const CASES: &str = "orca-whirlpool-";

    /// **No swap on a recorded pool is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest
    /// it fills; and the answer is linear, one rate both ways, and
    /// refused for the pool's state alone. The swaps on the program are
    /// held to the answer by the module's own proofs on its bench.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 20,
                answered: 1_960,
                refused: 0,
                quoted: 1_206,
                pinned: 1_084,
                within_10_ppm: 15,
                within_100_ppm: 17,
                told: 18,
            }
        );
    }
}

mod raydium_launchlab {
    use dad_venue_raydium_launchlab::MODULE;

    use super::*;

    const CASES: &str = "raydium-launchlab-";

    /// **No swap on a recorded curve is quoted more than its amount is
    /// worth at the spot rate**, each way, from an atom to the largest
    /// it fills; and the answer is linear, one rate both ways, and
    /// refused for the curve's state alone. The swaps on the program are
    /// held to the answer by the module's own proofs on its bench.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 22,
                answered: 1_470,
                refused: 672,
                quoted: 698,
                pinned: 900,
                within_10_ppm: 9,
                within_100_ppm: 15,
                told: 11,
            }
        );
    }
}

mod meteora_damm_v1 {
    use dad_conformance::proof;
    use dad_conformance::spot::withheld;
    use dad_venue::check::SpotHeld;
    use dad_venue::{Candidate, Refusal};
    use dad_venue_meteora_damm_v1::MODULE;

    use super::*;

    const CASES: &str = "meteora-damm-v1-";

    fn word(bench: &Bench, key: &Address, at: usize) -> u64 {
        u64::from_le_bytes(
            bench.account(key).unwrap().data[at..at + 8]
                .try_into()
                .unwrap(),
        )
    }

    fn key_at(bench: &Bench, key: &Address, at: usize) -> Address {
        Address::new_from_array(
            bench.account(key).unwrap().data[at..at + 32]
                .try_into()
                .unwrap(),
        )
    }

    /// **The pool on a bench at a clock it trades at**: as recorded, but
    /// for a depeg pool, whose cached price had expired at the slot of
    /// every recorded one: there the clock is a hundred seconds after the
    /// cache, read from the pool's account.
    fn ready(opened: &Opened) -> (Bench, Arc<dyn Pool>) {
        let key = opened.pool.key();
        let mut bench = opened.bench.clone();
        let account = bench.account(&key).unwrap();
        if account.data[874] == 1 && account.data[916] != 0 {
            let mut clock: solana_clock::Clock = bench.svm.get_sysvar();
            clock.unix_timestamp = word(&bench, &key, 908) as i64 + 100;
            bench.svm.set_sysvar(&clock);
        }
        let pool = MODULE
            .open(&Candidate::account(key), &bench.chain())
            .unwrap();
        (bench, pool)
    }

    /// **`amount` of `input` swapped by the program at an atom under the
    /// module's quote**, the least slippage at which every swap of this
    /// venue runs: the leg writes a minimum above zero one atom higher, as
    /// the program holds it against what the pool's reserve released,
    /// the quote or one atom more. The program pays the quote to the atom,
    /// and everything a swap is held to holds. The bench is left as the
    /// swap leaves it.
    fn paid_under(
        bench: &mut Bench,
        case: &Case,
        pool: &dyn Pool,
        input: &Address,
        amount: u64,
    ) -> Result<dad_venue::Quoted, String> {
        let quoted = quote(bench, pool, input, amount, Mode::ExactIn, Walk::WIDEST)
            .map_err(|refusal| format!("no quote: {refusal}"))?;
        let req = proof::request(bench, pool, input, amount, quoted.amount - 1, Mode::ExactIn);
        let ran = proof::swap(bench, pool, &req)
            .map_err(|decline| format!("no leg: {decline}"))?
            .ran()?;
        proof::holds(bench, case, pool, &req, &ran, (amount, quoted.amount))?;
        let received = ran.outcome.token_delta(&ran.leg.destination);
        if received != i128::from(quoted.amount) {
            return Err(format!("quoted {} and paid {received}", quoted.amount));
        }
        Ok(quoted)
    }

    /// The trade fee's fraction, from the pool's account.
    fn fee(bench: &Bench, pool: &dyn Pool) -> (u64, u64) {
        (word(bench, &pool.key(), 330), word(bench, &pool.key(), 338))
    }

    /// **What the program's trade fee leaves of an amount sent**, as the
    /// program charges it: the fraction rounded down, and an atom at
    /// least. Worked here, from the pool's account, and not by the
    /// module.
    fn left_by_the_fee((n, d): (u64, u64)) -> impl Fn(u64) -> u64 {
        move |sent: u64| {
            if n == 0 || sent == 0 {
                return sent;
            }
            let fee = (u128::from(sent) * u128::from(n) / u128::from(d)) as u64;
            sent.saturating_sub(fee.max(1))
        }
    }

    /// The trade fee's fraction, what it leaves of an amount: `(d − n, d)`,
    /// and the whole where `n` is zero.
    fn fraction((n, d): (u64, u64)) -> (u128, u128) {
        match n {
            0 => (1, 1),
            n => (u128::from(d - n), u128::from(d)),
        }
    }

    /// **The pool held to the contract's page on its whole ladder**, and
    /// the largest amount it fills with the atom past it, on the trader's
    /// own amounts (`dad_venue::check::spot`): the answer is one rate,
    /// the fee's fraction in it, and no quote beats it by more than the
    /// bound the pool declares for the fee's floor.
    fn held_on(bench: &Bench, pool: &dyn Pool, input: &Address) -> Result<SpotHeld, String> {
        assert!(
            withheld(bench, input).is_none(),
            "the vault program takes no mint that withholds"
        );
        held(bench, pool, input)
    }

    /// **No swap on a recorded pool is quoted more than its amount is
    /// worth at the spot rate and the bound the pool declares for the
    /// fee's floor**, each way, from an atom to the largest the pool
    /// fills, a depeg pool at a clock its cached price is in date at; and
    /// the answer is linear on the trader's amounts, one rate both ways,
    /// an atom at least, and refused for the pool's state alone.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        let mut all = Ladders::default();
        let mut beaten = 0;
        for opened in opened(CASES, &MODULE) {
            let (bench, pool) = ready(&opened);
            for input in ways(&*pool) {
                let held = held_on(&bench, &*pool, &input)
                    .unwrap_or_else(|why| panic!("{}, {input} in: {why}", opened.name));
                beaten += held.beaten;
                all.ways += 1;
                all.answered += held.answered;
                all.refused += held.refused;
                all.quoted += held.quoted;
                all.pinned += held.pinned;
                all.within_10_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 10));
                all.within_100_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 100));
                all.told += u32::from(held.pointed != 0);
            }
        }
        assert_eq!(
            (all, beaten),
            (
                Ladders {
                    ways: 14,
                    answered: 1_368,
                    refused: 0,
                    quoted: 1_228,
                    pinned: 0,
                    within_10_ppm: 10,
                    within_100_ppm: 11,
                    told: 10,
                },
                7
            ),
            "the ladders, and the quotes over their answer within the bound"
        );
    }

    /// **A pool whose trade fee is 0/0 has no fee, and its spot answer is
    /// the rate's own**: the program charges nothing on a numerator of
    /// zero, whatever the denominator. Each recorded pool, its trade fee
    /// written to 0/0, is held to the contract's page on its whole
    /// ladder each way, and at three sizes each way the program pays the
    /// quote, which is no more than the answer.
    #[test]
    fn a_pool_with_a_fee_of_nothing_over_nothing_is_held_on_its_rate() {
        let mut all = Ladders::default();
        let mut swaps = 0;
        for opened in opened(CASES, &MODULE) {
            let (mut bench, _) = ready(&opened);
            let key = opened.pool.key();
            let mut account = bench.account(&key).unwrap();
            account.data[330..346].fill(0);
            bench.svm.set_account(key, account).unwrap();
            let pool = MODULE
                .open(&Candidate::account(key), &bench.chain())
                .unwrap();
            assert_eq!(fee(&bench, &*pool), (0, 0), "{}", opened.name);
            for input in ways(&*pool) {
                let what = format!("{}: {input}", opened.name);
                let held =
                    held_on(&bench, &*pool, &input).unwrap_or_else(|why| panic!("{what}: {why}"));
                all.ways += 1;
                all.answered += held.answered;
                all.refused += held.refused;
                all.quoted += held.quoted;
                all.pinned += held.pinned;
                all.within_10_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 10));
                all.within_100_ppm += u32::from(held.nearest_ppm.is_some_and(|ppm| ppm <= 100));
                all.told += u32::from(held.pointed != 0);
                for amount in [1_000_000u64, 100_000_000, 10_000_000_000] {
                    let Ok(quoted) =
                        quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    else {
                        continue;
                    };
                    assert_eq!(quoted.fee_amount, 0, "{what}: {amount}");
                    let worth = at_spot(&bench, &*pool, &input, amount, Mode::ExactIn)
                        .unwrap_or_else(|r: Refusal| panic!("{what}: {amount}: {r}"));
                    assert!(worth >= quoted.amount, "{what}: {amount}: worth {worth}");
                    let mut after = bench.clone();
                    let paid = paid_under(&mut after, &opened.case, &*pool, &input, amount)
                        .unwrap_or_else(|why| panic!("{what}: {amount}: {why}"));
                    assert_eq!(paid, quoted, "{what}: {amount}");
                    swaps += 1;
                }
            }
        }
        assert_eq!(
            (all, swaps),
            (
                Ladders {
                    ways: 14,
                    answered: 1_372,
                    refused: 0,
                    quoted: 1_239,
                    pinned: 0,
                    within_10_ppm: 10,
                    within_100_ppm: 11,
                    told: 10,
                },
                40
            ),
            "the ladders, and the swaps the program paid"
        );
    }

    /// **A small swap is paid the spot answer by the program, and the
    /// answer is the rate of the reserves the program priced on.** On
    /// each constant-product pool, each way, a millionth of the pool's
    /// reserve of the input is quoted the answer and the bound the pool
    /// declares, less a millionth of the answer and the atoms the vaults'
    /// shares round away (two of the input's worth and two of the
    /// output); the program pays the quote, asked an atom under it
    /// ([`paid_under`]), and refuses the swap asked one atom more than
    /// the answer and its bound. The reserves are the pool's shares of
    /// its two vaults at what each vault's own count of its shares says
    /// they are worth, read from the accounts here: the answer is `amount
    /// · (d − n) / d · R_out / R_in` rounded up, and with its bound,
    /// where it has one, `(amount − fee) · R_out / R_in` rounded up, the
    /// fee as the program charges it, multiplied out.
    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        let (mut swaps, mut shallow, mut stable, mut covered) = (0, 0, 0, 0);
        for opened in opened(CASES, &MODULE) {
            let (bench, pool) = ready(&opened);
            let key = pool.key();
            if bench.account(&key).unwrap().data[874] != 0 {
                stable += 2;
                continue;
            }
            // A side's reserve: the pool's shares at what its vault's own
            // count says each is worth. Every recorded vault counts its
            // shares, and has no profit locked at the case's clock.
            let reserve = |vault_at: usize, lp_at: usize| -> u128 {
                let vault = key_at(&bench, &key, vault_at);
                let lp = key_at(&bench, &key, lp_at);
                let data = bench.account(&vault).unwrap().data;
                assert_eq!(
                    data[1_075], 1,
                    "{}: a vault that counts its shares",
                    opened.name
                );
                let total = u128::from(word(&bench, &vault, 11));
                let count = u128::from(word(&bench, &vault, 1_076));
                u128::from(word(&bench, &lp, 64)) * total / count
            };
            let (reserve_a, reserve_b) = (reserve(104, 168), reserve(136, 200));
            let fees = fee(&bench, &*pool);
            let left = left_by_the_fee(fees);
            for input in ways(&*pool) {
                let a_in = input == pool.pair().base.mint;
                let (reserve_in, reserve_out) = if a_in {
                    (reserve_a, reserve_b)
                } else {
                    (reserve_b, reserve_a)
                };
                let what = format!("{}: {input}", opened.name);
                let Some(amount) = u64::try_from(reserve_in / 1_000_000)
                    .ok()
                    .filter(|a| *a >= 1_000)
                else {
                    shallow += 1;
                    continue;
                };
                let quoted = quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    .unwrap_or_else(|r| panic!("{what}: {r}"));
                let worth = at_spot(&bench, &*pool, &input, amount, Mode::ExactIn)
                    .unwrap_or_else(|r: Refusal| panic!("{what}: {r}"));
                let bound = beats(&bench, &*pool, &input, amount, Mode::ExactIn);
                let most = worth + bound;
                let atoms = 2 * ceil(reserve_out, reserve_in) + 2;
                assert!(
                    quoted.amount <= most
                        && u128::from(most - quoted.amount)
                            <= u128::from(worth.div_ceil(1_000_000)) + atoms,
                    "{what}: quoted {} and worth {worth}, {bound} over it at most",
                    quoted.amount
                );
                // The answer is the amount at the fee's fraction; with
                // its bound, at what the fee as charged leaves of it, or
                // the same where the curve covers the floor.
                let (kept, whole) = fraction(fees);
                assert_eq!(
                    is_the_rounding(
                        (worth, whole),
                        (amount, kept),
                        (reserve_out, 1),
                        (reserve_in, 1),
                        true
                    ),
                    Some(true),
                    "{what}: {amount} is worth {worth}"
                );
                let charged = is_the_rounding(
                    (most, 1),
                    (left(amount), 1),
                    (reserve_out, 1),
                    (reserve_in, 1),
                    true,
                );
                assert!(bound == 0 || charged == Some(true), "{what}: {bound}");
                let floor_leaves = u128::from(left(amount)) * whole > u128::from(amount) * kept;
                covered += u32::from(bound == 0 && floor_leaves);
                let mut after = bench.clone();
                let paid = paid_under(&mut after, &opened.case, &*pool, &input, amount)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(paid, quoted, "{what}");
                refuses_more(&bench, &*pool, &input, amount, most + 1)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                swaps += 1;
            }
        }
        assert_eq!(
            (swaps, shallow, stable, covered),
            (3, 3, 8, 2),
            "swaps run, ways too shallow for one, ways of a stable pool, swaps whose floor the \
             curve covers"
        );
    }
}

mod saber {
    use dad_venue_saber::{SaberPool, MODULE};

    use super::*;

    const CASES: &str = "saber-";

    /// The spot slope plus Saber's rounding bound covers the quote at
    /// every size the recorded pools fill, in both directions. The
    /// imbalanced pool is priced separately in each direction because
    /// Newton's integer rounding can leave different invariants.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 14,
                answered: 980,
                refused: 384,
                quoted: 956,
                pinned: 0,
                within_10_ppm: 10,
                within_100_ppm: 10,
                told: 8,
            }
        );
    }

    /// **A small swap is paid by the program what the module quoted, and
    /// no more than the spot answer and the bound the pool declares.** A
    /// millionth of the input's reserve, on every way that has one of a
    /// thousand atoms at least: the quote is under the answer and the
    /// bound, within a millionth of the answer and the bound's atoms; the
    /// program pays the quote, and refuses the swap asked for an atom more
    /// than the answer and the bound.
    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        let (mut swaps, mut shallow) = (0, 0);
        for opened in opened(CASES, &MODULE) {
            let chain = opened.bench.chain();
            let typed = SaberPool::at(opened.pool.key(), &chain).unwrap();
            let Ok(reserves) = typed.tracked_reserves(&chain) else {
                continue;
            };
            for input in ways(&*opened.pool) {
                let what = format!("{}: {input}", opened.name);
                let reserve_in = if input == typed.state().a.mint {
                    reserves.a
                } else {
                    reserves.b
                };
                let amount = reserve_in / 1_000_000;
                let Ok(quoted) = quote(
                    &opened.bench,
                    &*opened.pool,
                    &input,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST,
                ) else {
                    shallow += 1;
                    continue;
                };
                if amount < 1_000 {
                    shallow += 1;
                    continue;
                }
                let worth = at_spot(&opened.bench, &*opened.pool, &input, amount, Mode::ExactIn)
                    .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                let bound = beats(&opened.bench, &*opened.pool, &input, amount, Mode::ExactIn);
                let most = worth + bound;
                assert!(
                    quoted.amount <= most && most - quoted.amount <= worth / 1_000_000 + bound + 2,
                    "{what}: {amount} quoted {} and worth {worth} and {bound}",
                    quoted.amount
                );
                let mut after = opened.bench.clone();
                let paid = paid(&mut after, &opened.case, &*opened.pool, &input, amount)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(paid.received, Some(quoted.amount), "{what}");
                refuses_more(&opened.bench, &*opened.pool, &input, amount, most + 1)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                swaps += 1;
            }
        }
        assert_eq!(
            (swaps, shallow),
            (8, 6),
            "swaps run, ways too shallow for one"
        );
    }
}

mod stabble_stable {
    use dad_venue_stabble_stable::{price, StabblePool, MODULE};

    use super::*;

    const CASES: &str = "stabble-stable-";

    /// The ways of a pool of 13 to 53 dollars a token where a trade is on
    /// the bend of the curve as soon as the atoms it rounds are nothing of
    /// it: at 10 dollars two pairs of quotes point to one price, 132 to 226
    /// millionths under the pool's. The smaller the trade, the nearer its
    /// price to the answer.
    const ON_THE_BEND: [(&str, &str); 3] = [
        (
            "stabble-stable-five-tokens",
            "2u1tszSeqZ3qBWF3uNGPFc8TzMk2tdiwknnRMWGWjGWH",
        ),
        (
            "stabble-stable-five-tokens",
            "2b1kV6DkPAnxd5ixfnxCpjxmKwqjjaYmCZfHsFu24GXo",
        ),
        (
            "stabble-stable-five-tokens",
            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
        ),
    ];

    /// The spot slope plus the bound of the invariant's settling covers
    /// the quote at every size the recorded pools fill, in both
    /// directions.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        let found = ladders_but(CASES, &MODULE, &ON_THE_BEND);
        println!("COUNT {found:?}");
        assert_eq!(found, LADDERS);
    }

    /// **A small swap is paid by the program what the module quoted, and
    /// no more than the spot answer and the bound the pool declares.** A
    /// millionth of the input's balance, on every way that has one of a
    /// thousand atoms at least: the quote is under the answer and the
    /// bound, within a millionth of the answer and the bound's atoms; the
    /// program pays the quote, and refuses the swap asked for an atom more
    /// than the answer and the bound.
    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        let (mut swaps, mut shallow) = (0, 0);
        for opened in opened(CASES, &MODULE) {
            let chain = opened.bench.chain();
            let pair = opened.pool.pair();
            let typed = (0..)
                .map(|place| StabblePool::at(opened.pool.key(), place, &chain).unwrap())
                .find(|typed| typed.pair() == pair)
                .unwrap();
            for input in ways(&*opened.pool) {
                let what = format!("{}: {input}", opened.name);
                let token = if input == typed.state().a.mint {
                    typed.state().a
                } else {
                    typed.state().b
                };
                let amount = price::unwrap(token.balance, &token).unwrap_or(0) / 1_000_000;
                let Ok(quoted) = quote(
                    &opened.bench,
                    &*opened.pool,
                    &input,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST,
                ) else {
                    shallow += 1;
                    continue;
                };
                if amount < 1_000 {
                    shallow += 1;
                    continue;
                }
                let worth = at_spot(&opened.bench, &*opened.pool, &input, amount, Mode::ExactIn)
                    .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                let bound = beats(&opened.bench, &*opened.pool, &input, amount, Mode::ExactIn);
                let most = worth + bound;
                // The output is paid in steps of its scale (an atom, or
                // its factor where it is scaled down): the atom the
                // program keeps, the fee's rounding and the new balance's
                // rounding up each cost a step, as does the product of
                // the balances for each token past two, and the answer's
                // own rounding an atom.
                let other = if input == typed.state().a.mint {
                    typed.state().b
                } else {
                    typed.state().a
                };
                let step = if other.up { 1 } else { other.factor };
                let steps = typed.state().balances().len() as u64 + 1;
                assert!(
                    quoted.amount <= most
                        && most - quoted.amount <= worth / 1_000_000 + bound + 1 + steps * step,
                    "{what}: {amount} quoted {} and worth {worth} and {bound}",
                    quoted.amount
                );
                let mut after = opened.bench.clone();
                let paid = paid(&mut after, &opened.case, &*opened.pool, &input, amount)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(paid.received, Some(quoted.amount), "{what}");
                refuses_more(&opened.bench, &*opened.pool, &input, amount, most + 1)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                swaps += 1;
            }
        }
        println!("COUNT small swaps {swaps}, shallow {shallow}");
        assert_eq!(
            (swaps, shallow),
            SMALL,
            "swaps run, ways too shallow for one"
        );
    }

    const LADDERS: Ladders = Ladders {
        ways: 59,
        answered: 5_782,
        refused: 0,
        quoted: 4_778,
        pinned: 0,
        within_10_ppm: 23,
        within_100_ppm: 56,
        told: 32,
    };
    const SMALL: (usize, usize) = (20, 42);
}

mod stabble_weighted {
    use dad_venue_stabble_weighted::{price, WeightedPool, MODULE};

    use super::*;

    const CASES: &str = "stabble-weighted-";

    /// The spot slope plus the bound of the power's roots covers the quote
    /// at every size the recorded pools fill, in both directions.
    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        let found = ladders(CASES, &MODULE);
        println!("COUNT {found:?}");
        assert_eq!(found, LADDERS);
    }

    /// **A small swap is paid by the program what the module quoted, and
    /// no more than the spot answer and the bound the pool declares.** A
    /// millionth of the input's balance, on every way that has one of a
    /// thousand atoms at least: the quote is under the answer and the
    /// bound, within the curve's bend and the program's nine decimals; the
    /// program pays the quote, and refuses the swap asked for an atom more
    /// than the answer and the bound.
    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        let (mut swaps, mut shallow) = (0, 0);
        for opened in opened(CASES, &MODULE) {
            let chain = opened.bench.chain();
            let pair = opened.pool.pair();
            let typed = (0..)
                .map(|place| WeightedPool::at(opened.pool.key(), place, &chain).unwrap())
                .find(|typed| typed.pair() == pair)
                .unwrap();
            for input in ways(&*opened.pool) {
                let what = format!("{}: {input}", opened.name);
                let token = if input == typed.state().a.mint {
                    typed.state().a
                } else {
                    typed.state().b
                };
                let amount = price::unwrap(token.balance, &token).unwrap_or(0) / 1_000_000;
                let Ok(quoted) = quote(
                    &opened.bench,
                    &*opened.pool,
                    &input,
                    amount,
                    Mode::ExactIn,
                    Walk::WIDEST,
                ) else {
                    shallow += 1;
                    continue;
                };
                if amount < 1_000 {
                    shallow += 1;
                    continue;
                }
                let worth = at_spot(&opened.bench, &*opened.pool, &input, amount, Mode::ExactIn)
                    .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                let bound = beats(&opened.bench, &*opened.pool, &input, amount, Mode::ExactIn);
                let most = worth + bound;
                // The program holds the base and the power to nine decimals
                // and rounds both up: each step is a billionth of the
                // output's balance, the base's as many times as the power
                // raises it, four here at the most. Over a millionth of
                // the input's balance the curve itself bends by two and a
                // half millionths.
                let other = if input == typed.state().a.mint {
                    typed.state().b
                } else {
                    typed.state().a
                };
                let grain = price::unwrap(other.balance, &other)
                    .unwrap()
                    .div_ceil(price::ONE);
                assert!(
                    quoted.amount <= most
                        && most - quoted.amount <= worth / 300_000 + bound + 1 + 10 * grain,
                    "{what}: {amount} quoted {} and worth {worth} and {bound}",
                    quoted.amount
                );
                let mut after = opened.bench.clone();
                let paid = paid(&mut after, &opened.case, &*opened.pool, &input, amount)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                assert_eq!(paid.received, Some(quoted.amount), "{what}");
                refuses_more(&opened.bench, &*opened.pool, &input, amount, most + 1)
                    .unwrap_or_else(|why| panic!("{what}: {why}"));
                swaps += 1;
            }
        }
        println!("COUNT small swaps {swaps}, shallow {shallow}");
        assert_eq!(
            (swaps, shallow),
            SMALL,
            "swaps run, ways too shallow for one"
        );
    }

    const LADDERS: Ladders = Ladders {
        ways: 56,
        answered: 5292,
        refused: 192,
        quoted: 2051,
        pinned: 0,
        within_10_ppm: 11,
        within_100_ppm: 31,
        told: 38,
    };
    const SMALL: (usize, usize) = (22, 34);
}

mod bankineco {
    use dad_venue_bankineco::MODULE;

    use super::*;

    const CASES: &str = "bankineco-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 10_000_000, 100_000), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 8,
        answered: 783,
        refused: 0,
        quoted: 573,
        pinned: 0,
        within_10_ppm: 8,
        within_100_ppm: 8,
        told: 7,
    };
    const SMALL: (u32, u32) = (8, 0);
}

mod helium {
    use dad_venue_helium::MODULE;

    use super::*;

    const CASES: &str = "helium-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 100_000_000, 1_000_000), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 4,
        answered: 196,
        refused: 192,
        quoted: 140,
        pinned: 0,
        within_10_ppm: 2,
        within_100_ppm: 2,
        told: 2,
    };
    const SMALL: (u32, u32) = (2, 2);
}

mod huma {
    use dad_venue_huma::MODULE;

    use super::*;

    const CASES: &str = "huma-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 10_000_000, 1_000_000), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 4,
        answered: 392,
        refused: 0,
        quoted: 196,
        pinned: 0,
        within_10_ppm: 4,
        within_100_ppm: 4,
        told: 4,
    };
    const SMALL: (u32, u32) = (4, 0);
}

mod hylo_exchange {
    use dad_venue_hylo_exchange::MODULE;

    use super::*;

    const CASES: &str = "hylo-exchange-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 1_000_000, 1_000_000), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 22,
        answered: 1176,
        refused: 960,
        quoted: 665,
        pinned: 0,
        within_10_ppm: 12,
        within_100_ppm: 12,
        told: 11,
    };
    const SMALL: (u32, u32) = (11, 11);
}

mod m_swap {
    use dad_venue_m_swap::MODULE;

    use super::*;

    const CASES: &str = "m-swap-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 1_000_000, 1_000_000), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 20,
        answered: 1960,
        refused: 0,
        quoted: 1284,
        pinned: 1284,
        within_10_ppm: 20,
        within_100_ppm: 20,
        told: 20,
    };
    const SMALL: (u32, u32) = (20, 0);
}

mod jup_earn {
    use dad_venue_jup_earn::MODULE;

    use super::*;

    const CASES: &str = "jup-earn-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 10_000_000, 1_000_000), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 14,
        answered: 1372,
        refused: 0,
        quoted: 1054,
        pinned: 418,
        within_10_ppm: 14,
        within_100_ppm: 14,
        told: 14,
    };
    const SMALL: (u32, u32) = (14, 0);
}

mod perena {
    use dad_venue_perena::MODULE;

    use super::*;

    const CASES: &str = "perena-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 1_000, 200), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 16,
        answered: 1567,
        refused: 0,
        quoted: 680,
        pinned: 682,
        within_10_ppm: 13,
        within_100_ppm: 13,
        told: 12,
    };
    const SMALL: (u32, u32) = (15, 1);
}

mod sanctum_infinity {
    use dad_venue_sanctum_infinity::MODULE;

    use super::*;

    const CASES: &str = "sanctum-infinity-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 100_000_000, 1_000_000), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 14,
        answered: 1076,
        refused: 288,
        quoted: 675,
        pinned: 680,
        within_10_ppm: 10,
        within_100_ppm: 10,
        told: 10,
    };
    const SMALL: (u32, u32) = (10, 4);
}

mod sanctum_multi {
    use dad_venue_sanctum_multi::MODULE;

    use super::*;

    const CASES: &str = "sanctum-multi-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 100_000_000, 1_000_000), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 4,
        answered: 294,
        refused: 96,
        quoted: 247,
        pinned: 0,
        within_10_ppm: 3,
        within_100_ppm: 3,
        told: 3,
    };
    const SMALL: (u32, u32) = (3, 1);
}

mod sanctum_single {
    use dad_venue_sanctum_single::MODULE;

    use super::*;

    const CASES: &str = "sanctum-single-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 100_000_000, 1_000_000), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 8,
        answered: 390,
        refused: 384,
        quoted: 201,
        pinned: 0,
        within_10_ppm: 3,
        within_100_ppm: 3,
        told: 3,
    };
    const SMALL: (u32, u32) = (3, 5);
}

mod sanctum_sols {
    use dad_venue_sanctum_sols::MODULE;

    use super::*;

    const CASES: &str = "sanctum-sols-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 10_000_000, 1_000_000), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 4,
        answered: 392,
        refused: 0,
        quoted: 307,
        pinned: 0,
        within_10_ppm: 4,
        within_100_ppm: 4,
        told: 4,
    };
    const SMALL: (u32, u32) = (4, 0);
}

mod solayer {
    use dad_venue_solayer::MODULE;

    use super::*;

    const CASES: &str = "solayer-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 10_000_000, 1_000_000), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 10,
        answered: 979,
        refused: 0,
        quoted: 737,
        pinned: 0,
        within_10_ppm: 10,
        within_100_ppm: 10,
        told: 9,
    };
    const SMALL: (u32, u32) = (9, 1);
}

mod stableswap {
    use dad_venue_stableswap::MODULE;

    use super::*;

    const CASES: &str = "stableswap-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 1_000_000, 100_000), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 12,
        answered: 980,
        refused: 192,
        quoted: 557,
        pinned: 0,
        within_10_ppm: 10,
        within_100_ppm: 10,
        told: 10,
    };
    const SMALL: (u32, u32) = (10, 2);
}

mod stake_pool {
    use dad_venue_stake_pool::MODULE;

    use super::*;

    const CASES: &str = "stake-pool-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 100_000_000, 1_000_000), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 10,
        answered: 980,
        refused: 0,
        quoted: 634,
        pinned: 0,
        within_10_ppm: 10,
        within_100_ppm: 10,
        told: 6,
    };
    const SMALL: (u32, u32) = (5, 5);
}

mod vault_liquid {
    use dad_venue_vault_liquid::MODULE;

    use super::*;

    const CASES: &str = "vault-liquid-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 10_000_000, 1_000_000), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 10,
        answered: 582,
        refused: 384,
        quoted: 174,
        pinned: 169,
        within_10_ppm: 3,
        within_100_ppm: 3,
        told: 3,
    };
    const SMALL: (u32, u32) = (3, 7);
}

mod voltr {
    use dad_venue_voltr::MODULE;

    use super::*;

    const CASES: &str = "voltr-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 10_000_000, 1_000_000), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 14,
        answered: 1176,
        refused: 192,
        quoted: 627,
        pinned: 0,
        within_10_ppm: 12,
        within_100_ppm: 12,
        told: 10,
    };
    const SMALL: (u32, u32) = (12, 2);
}

mod xorca {
    use dad_venue_xorca::MODULE;

    use super::*;

    const CASES: &str = "xorca-";

    #[test]
    fn no_swap_is_quoted_more_than_the_spot_answer() {
        assert_eq!(ladders(CASES, &MODULE), LADDERS);
    }

    #[test]
    fn a_small_swap_is_paid_the_spot_answer_by_the_program() {
        assert_eq!(small_swaps(CASES, &MODULE, 10_000_000, 1_000_000), SMALL);
    }

    const LADDERS: Ladders = Ladders {
        ways: 2,
        answered: 98,
        refused: 96,
        quoted: 96,
        pinned: 0,
        within_10_ppm: 1,
        within_100_ppm: 1,
        told: 1,
    };
    const SMALL: (u32, u32) = (1, 1);
}

mod add_decimals {
    use dad_venue_add_decimals::MODULE;

    use super::*;

    const CASES: &str = "add-decimals-";

    /// **No trade of a recorded wrapper is quoted more than its amount is
    /// worth at the rate**, each way, from an atom to the largest it fills;
    /// and the answer is linear, one rate both ways.
    #[test]
    fn no_trade_is_quoted_more_than_the_rate() {
        assert_eq!(
            ladders(CASES, &MODULE),
            Ladders {
                ways: 8,
                answered: 784,
                refused: 0,
                quoted: 530,
                pinned: 0,
                within_10_ppm: 8,
                within_100_ppm: 8,
                told: 8,
            }
        );
    }

    /// **A trade of whole atoms is paid its worth at the rate by the
    /// program**, each way: a wrapper has no size and no fee.
    #[test]
    fn a_trade_is_paid_the_rate_by_the_program() {
        let mut trades = 0;
        for opened in opened(CASES, &MODULE) {
            for input in ways(&*opened.pool) {
                let what = format!("{}: {input}", opened.name);
                for amount in [1_000_000, 50_000_000] {
                    let worth =
                        at_spot(&opened.bench, &*opened.pool, &input, amount, Mode::ExactIn)
                            .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                    let mut after = opened.bench.clone();
                    let paid = paid(&mut after, &opened.case, &*opened.pool, &input, amount)
                        .unwrap_or_else(|why| panic!("{what}: {why}"));
                    assert_eq!(paid.received, Some(worth), "{what}: {amount}");
                    trades += 1;
                }
            }
        }
        assert_eq!(trades, 16);
    }
}

mod guard {
    use dad_conformance::spot::{beats, ladder, withheld};
    use dad_search::guard::{
        check, impact_bps, Against, Amounts, AtSpot, Declined, FeeSide, Limits, Reference, Step,
    };
    use dad_search::split::probe;
    use dad_token::address::WRAPPED_SOL_MINT;

    use super::*;

    /// The default fee limit, and half the price as the impact's: what the
    /// measures of every recorded pool below were read at.
    const HALF: Limits = Limits {
        impact_bps: 5_000,
        ..Limits::DEFAULT
    };

    /// The modules of the repository, each with the prefix of its cases.
    fn modules() -> [(&'static str, &'static dyn Venue); 63] {
        [
            ("add-decimals-", &dad_venue_add_decimals::MODULE),
            ("aldrin-", &dad_venue_aldrin::MODULE),
            ("bankineco-", &dad_venue_bankineco::MODULE),
            ("bonkswap-", &dad_venue_bonkswap::MODULE),
            ("boop-fun-", &dad_venue_boop_fun::MODULE),
            ("memefun-", &dad_venue_memefun::MODULE),
            ("byreal-", &dad_venue_byreal::MODULE),
            ("crema-", &dad_venue_crema::MODULE),
            ("dexlab-", &dad_venue_dexlab::MODULE),
            ("dlmm-pro-", &dad_venue_dlmm_pro::MODULE),
            ("fluxbeam-", &dad_venue_fluxbeam::MODULE),
            ("gavel-", &dad_venue_gavel::MODULE),
            ("guacswap-", &dad_venue_guacswap::MODULE),
            ("heaven-", &dad_venue_heaven::MODULE),
            ("helium-", &dad_venue_helium::MODULE),
            ("huma-", &dad_venue_huma::MODULE),
            ("hylo-exchange-", &dad_venue_hylo_exchange::MODULE),
            ("jup-earn-", &dad_venue_jup_earn::MODULE),
            ("juplend-", &dad_venue_juplend::MODULE),
            ("m-swap-", &dad_venue_m_swap::MODULE),
            ("meteora-damm-v1-", &dad_venue_meteora_damm_v1::MODULE),
            ("meteora-damm-v2-", &dad_venue_meteora_damm_v2::MODULE),
            ("meteora-dbc-", &dad_venue_meteora_dbc::MODULE),
            ("meteora-dlmm-", &dad_venue_meteora_dlmm::MODULE),
            ("moonit-", &dad_venue_moonit::MODULE),
            ("omnipair-", &dad_venue_omnipair::MODULE),
            ("orca-v1-", &dad_venue_orca_v1::MODULE),
            ("orca-v2-", &dad_venue_orca_v2::MODULE),
            ("orca-whirlpool-", &dad_venue_orca_whirlpool::MODULE),
            ("pancakeswap-", &dad_venue_pancakeswap::MODULE),
            ("penguin-", &dad_venue_penguin::MODULE),
            ("perena-", &dad_venue_perena::MODULE),
            ("pumpfun-", &dad_venue_pumpfun::MODULE),
            ("pumpswap-", &dad_venue_pumpswap::MODULE),
            ("raydium-clmm-", &dad_venue_raydium_clmm::MODULE),
            ("raydium-cpmm-", &dad_venue_raydium_cpmm::MODULE),
            ("raydium-launchlab-", &dad_venue_raydium_launchlab::MODULE),
            ("raydium-v4-", &dad_venue_raydium_v4::MODULE),
            ("metadao-", &dad_venue_metadao::MODULE),
            ("rise-", &dad_venue_rise::MODULE),
            ("saber-", &dad_venue_saber::MODULE),
            ("sanctum-infinity-", &dad_venue_sanctum_infinity::MODULE),
            ("sanctum-multi-", &dad_venue_sanctum_multi::MODULE),
            ("sanctum-single-", &dad_venue_sanctum_single::MODULE),
            ("sanctum-sols-", &dad_venue_sanctum_sols::MODULE),
            ("saros-", &dad_venue_saros::MODULE),
            ("saros-dlmm-", &dad_venue_saros_dlmm::MODULE),
            ("scale-amm-", &dad_venue_scale_amm::MODULE),
            ("sendfun-amm-", &dad_venue_sendfun_amm::MODULE),
            ("sendfun-launchpad-", &dad_venue_sendfun_launchpad::MODULE),
            ("solayer-", &dad_venue_solayer::MODULE),
            ("stabble-clmm-", &dad_venue_stabble_clmm::MODULE),
            ("stabble-stable-", &dad_venue_stabble_stable::MODULE),
            ("stabble-weighted-", &dad_venue_stabble_weighted::MODULE),
            ("stableswap-", &dad_venue_stableswap::MODULE),
            ("stake-pool-", &dad_venue_stake_pool::MODULE),
            ("stepn-", &dad_venue_stepn::MODULE),
            ("token-swap-", &dad_venue_token_swap::MODULE),
            ("trends-", &dad_venue_trends::MODULE),
            ("vault-liquid-", &dad_venue_vault_liquid::MODULE),
            ("virtuals-", &dad_venue_virtuals::MODULE),
            ("voltr-", &dad_venue_voltr::MODULE),
            ("xorca-", &dad_venue_xorca::MODULE),
        ]
    }

    fn amounts(amount_in: u64, amount_out: u64) -> Amounts {
        Amounts {
            amount_in,
            amount_out,
        }
    }

    /// **The ways where even a probe moves the price**: a pool and the
    /// mint that goes in. There a probe of a large trade falls far
    /// short of its own spot answer, and reads under the trade's own price
    /// by that, not by its rounding alone: 1,076 and 1,148 bps on Orca's
    /// pool with an adaptive fee, 11 to 12 on its thin pool, 11 on Raydium
    /// CPMM's thin one; on Meteora DLMM's pair of a step of 400, whose
    /// first bins hold a few atoms, 267 to 396, and on its pair whose
    /// variable fee is at its most, 19 to 96. On the FluxBeam pool with a
    /// low transfer-fee cap, the largest probes underread by 11 bps in
    /// both directions; on DexLab's pool of a mint whose fee of 2% has a
    /// low cap, bought with SOL, by 28. On Moonit's short linear curve, SOL in, the probe
    /// of a 20 SOL buy moves the price itself by 38 bps and underreads by
    /// 15: the spot answer is the program's decimal inverse at the margin,
    /// a buy of a thousand lamports paid it within its own two
    /// thousandths of a bps. On Orca V2's stable mSOL pool, whose mSOL is a
    /// twentieth of its SOL, the probe of 1,000 mSOL is 12 under; on its
    /// stable pool that holds 18.7 USDC against 21,963 of the other side,
    /// a probe of USDC is a twentieth of what is there, and 13 under. On
    /// Saber's pool of 992 million of a coin against less than one USDC,
    /// USDC in, the probe of a large trade moves the price itself and
    /// underreads by 13; and as much on stabble's pool of 1.3 million of a
    /// coin against 0.80 USDC, and by 11 on its pool of 0.22 SOL, SOL in,
    /// where the probe of a 7 SOL trade is 3% of the pool's SOL; on its pool
    /// of four LSTs that holds 1.02 mSOL, mSOL in, by 13 to 14. Crema's two pools of bSOL are as shallow; its pool
    /// of stSOL has some thousand atoms of depth at its price and the next
    /// a hundredth below, and the probe is past them. On MemeFun's linear
    /// curves, SOL in, the largest buys cross the point where the drain
    /// stops: the trade's own price has the better rate past it, the probe's
    /// has not. On Rise's markets, the collateral in, the price climbs with
    /// every coin sold: the probe of a buy of more than the market holds
    /// climbs it by itself, and underreads by 11 to 58. On Meteora DLMM's
    /// pair of a coin that withholds 3 %, the active bin has a fiftieth of
    /// its coin left and takes half of the coin the probe of the largest
    /// sale brings: that probe is past it, 13 under with SOL in and 19 with
    /// the coin. On its pair of a coin that withholds 1 %, SOL in, the
    /// active bin takes 0.036 SOL and the next is a hundredth over it: the
    /// probe of 50 SOL is 27 under, and of 300 SOL 82.
    const THIN: [(&str, &str); 33] = [
        ("rise-deep", "So11111111111111111111111111111111111111112"),
        ("rise-floor", "So11111111111111111111111111111111111111112"),
        ("rise-ramp", "So11111111111111111111111111111111111111112"),
        (
            "rise-reserve",
            "So11111111111111111111111111111111111111112",
        ),
        ("rise-second", "So11111111111111111111111111111111111111112"),
        ("rise-taxed", "So11111111111111111111111111111111111111112"),
        ("rise-usdc", "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
        (
            "memefun-fresh",
            "So11111111111111111111111111111111111111112",
        ),
        (
            "memefun-linear",
            "So11111111111111111111111111111111111111112",
        ),
        (
            "crema-bsol-sol",
            "bSo13r4TkiE4KumL71LsHTPpL2euBYLFx6h9HP3piy1",
        ),
        (
            "crema-bsol-usdc",
            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
        ),
        (
            "crema-stsol-sol",
            "7dHbWXmci3dT8UFYWYZweBLXgycu7Y3iL6trKn1Y7ARj",
        ),
        (
            "dexlab-2022-sol",
            "HDaPAGVzD9kBEB4iTrNewuk9wrz58J8fXMs9Q3U31u5N",
        ),
        (
            "dexlab-2022-sol-extensions",
            "DfSebK7iiJMCdQFFvRKtKGfxAo2D5kmEkWhHs5bXoRR4",
        ),
        (
            "dexlab-2022-sol-extensions",
            "So11111111111111111111111111111111111111112",
        ),
        (
            "dexlab-2022-usdt",
            "C7Pudxd9B1pKSzjpVf76SRbJxNWef8KSLKyM46JQXyx",
        ),
        (
            "dexlab-2022-usdt",
            "Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB",
        ),
        (
            "dexlab-2022-sol",
            "So11111111111111111111111111111111111111112",
        ),
        (
            "orca-v2-stable-msol-sol",
            "mSoLzYCxHdYgdzU16g5QSh3i5K3z3KZK7ytfqcJm7So",
        ),
        (
            "orca-v2-stable-one-sided",
            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
        ),
        (
            "moonit-line-short",
            "So11111111111111111111111111111111111111112",
        ),
        (
            "fluxbeam-transfer-fee-low-cap",
            "So11111111111111111111111111111111111111112",
        ),
        (
            "fluxbeam-transfer-fee-low-cap",
            "6H2UtTiQ9VwwWcGsCZUcUqi5Uus9jYnQVTAiXqGcM1rC",
        ),
        (
            "meteora-dlmm-transfer-fee",
            "So11111111111111111111111111111111111111112",
        ),
        (
            "meteora-dlmm-transfer-fee",
            "HcRLc9VDgjLeK154xDawfb1dmVJ98DoSqcwTHGqiDeJR",
        ),
        (
            "meteora-dlmm-transfer-fee-orders",
            "So11111111111111111111111111111111111111112",
        ),
        (
            "orca-whirlpool-adaptive",
            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
        ),
        (
            "orca-whirlpool-thin",
            "5UUH9RTDiSpq6HKS6bp4NdU9PNJpXRXuiw6ShBTBhgH2",
        ),
        (
            "raydium-cpmm-guarded-thin",
            "LLYuwZ33keFihgwoxXsBawy31AiRFLFSva32TYq5TvD",
        ),
        (
            "saber-imbalanced",
            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
        ),
        (
            "stabble-stable-imbalanced",
            "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
        ),
        (
            "stabble-stable-scaled-down",
            "So11111111111111111111111111111111111111112",
        ),
        (
            "stabble-stable-four-lsts",
            "mSoLzYCxHdYgdzU16g5QSh3i5K3z3KZK7ytfqcJm7So",
        ),
    ];

    /// What the trades of the recorded pools measured, together.
    #[derive(Debug, Default, PartialEq, Eq)]
    struct Measures {
        /// The trades: every amount of the ladder a pool quotes, each way.
        trades: u32,
        /// Those whose impact the trade's own price measures, and those
        /// it does not: worth more than a u64 holds, and paid what costs
        /// under an atom of what they gave. They are declined as
        /// unmeasured.
        measured: u32,
        unmeasured: u32,
        /// Of those, the ones whose output costs a number, unread because
        /// a mint of the pool withholds.
        cut_across_a_mint_that_withholds: u32,
        /// Those whose amount is worth more than a u64 holds at the spot
        /// rate: the answer is cut, the forward way is not read, and the
        /// backward way measures them.
        cut: u32,
        /// Of those, the trades that were served while a cut answer was
        /// taken for a number: each is declined for its impact now.
        cut_and_served_as_a_number: u32,
        /// The most one of those read against the cut answer, and the
        /// least one of them reads now, in bps.
        most_read_as_a_number: u16,
        least_read_now: u16,
        /// The trades the backward way does not measure, their output
        /// costing under an atom of the input: the forward way does.
        forward_alone: u32,
        /// The trades both ways measure where the backward reads less: the
        /// forward is read all the same, and keeps the atom of the output
        /// its answer is rounded by. Of those, the ones the backward
        /// reading would decide otherwise at the limits a request has when
        /// it says nothing.
        backward_less: u32,
        decided_otherwise_backward: u32,
        /// Those whose impact the trade's own probe measures; those it
        /// does not, for a probe that is paid nothing or has no quote.
        by_the_probe: u32,
        not_by_the_probe: u32,
        /// The trades served at the limits a request has when it says
        /// nothing, and the ones declined: for their fee, for their
        /// impact.
        served: u32,
        over_the_fee: u32,
        over_the_impact: u32,
        /// The furthest the probe's impact is under the trade's own, in
        /// bps: over all the trades both measure, and over those whose
        /// probe is a million atoms at least and is paid a million at
        /// least, their answer not cut.
        furthest_under: u16,
        furthest_under_of_a_large_probe: u16,
        /// The large probes more than ten bps under on the thin ways
        /// ([`THIN`]): on every other way none is.
        over_ten_on_the_thin_ways: u32,
        /// Of those, over the probes that fall under ten bps short of
        /// their own spot answer: all the rest is rounding.
        furthest_under_of_a_large_probe_that_moves_nothing: u16,
        /// The trades paid under a thousand atoms: all measured, and the
        /// ones the probe does not measure among them.
        dust: u32,
        dust_not_by_the_probe: u32,
        /// The trades paid over their answer, each within the bound its
        /// pool declares (`Pool::small_trade_bound`), and the probes whose
        /// quote is.
        beaten: u32,
        probes_beaten: u32,
        /// The trades whose quote, less that bound, is their answer: a
        /// venue that rounds its fee down gives back under an atom of the
        /// fee's mint, which can take a quote to the answer rounded up.
        at_the_answer: u32,
    }

    /// **The guard's condition, on every recorded pool of every module.**
    /// A trade is every amount of the ladder a pool quotes, each way, from
    /// the first that is paid an atom to the largest the pool fills. Its
    /// own price is built as the guard's page says (`Reference::own`):
    /// forward from what the amount is worth at the pool's spot rate and
    /// the bound the pool declares for it (`Pool::small_trade_bound`), and
    /// backward from what the output less that bound costs there, where
    /// the forward answer is cut and neither mint of the pool withholds.
    ///
    /// - **Every trade has its impact** but the few whose amount is worth
    ///   more than a u64 holds while all they are paid costs under an atom
    ///   of it, or across a mint that withholds: neither way has a number
    ///   for those, and they are declined as unmeasured at the limits a
    ///   request has when it says nothing.
    /// - **Never under nothing either way**: no trade is paid more than
    ///   its amount is worth and its bound, and none gave less than its
    ///   output costs at the rate its answer is the rounding of: less the
    ///   bound and, where that reaches the answer, the atom the answer is
    ///   rounded up by. A quote reaches it only on a venue that rounds its
    ///   fee down, whose floor gives back under an atom of the fee's mint:
    ///   the trades where the atom is taken off are pinned by module and
    ///   way, and so is how near a trade with a bound comes to it, so that
    ///   a bound looser than the floors leave reads farther.
    /// - **The reading is the forward one where it is a number**, and the
    ///   backward one where the forward answer is cut at a u64 and neither
    ///   mint of the pool withholds anything of a transfer. Taken for
    ///   a number, a cut answer had served trades that lose most of what
    ///   they give: every one is declined for its impact now. Where the
    ///   backward way reads less, the forward keeps the atom an answer is
    ///   rounded by, and one trade only is decided otherwise for it: two
    ///   atoms of SOL into Meteora DLMM's pair whose other mint withholds,
    ///   5,135 bps forward and 5,000 backward, at a limit of 5,000.
    /// - **Against the probe**: the trade's quote for a 1,024th of itself,
    ///   capped at its answer and an atom under it where it reaches it
    ///   (the answer is rounded up; the probes capped are pinned by module
    ///   and way), measures fewer trades, the small ones not at all.
    ///   Where it measures, it never reads more than the trade's own price
    ///   does, cut answer or not: the probe is a price after a swap. Where the
    ///   answer is not cut it is under by no more than the probe's own
    ///   quote falls short of the probe's spot answer and its bound, as the
    ///   trade's own price is read, and a bps of
    ///   rounding; across a mint that withholds, no more than it falls
    ///   short of the trade's own rate, which is near what it measures:
    ///   there the bound holds no answer against another. Where the
    ///   probe gives and is paid at least a million atoms, it underreads
    ///   by at most ten bps except on the ways in [`THIN`]. Where the
    ///   probe falls under ten bps short of its own answer, seven.
    #[test]
    fn every_trade_has_its_impact_against_the_spot_answers() {
        let mut all = Measures::default();
        // On each way of a module: the trades whose output costs what
        // it gave at the rate only with the atom of the answer off, the
        // probes capped at their answer, and how near a trade with a
        // bound comes to it, in atoms of the output.
        let mut per_way: std::collections::BTreeMap<(&str, &str), (u32, u32, u64)> =
            std::collections::BTreeMap::new();
        for (prefix, venue) in modules() {
            for Opened {
                name, bench, pool, ..
            } in opened(prefix, venue)
            {
                for input in ways(&*pool) {
                    let what = format!("{name}, {input} in");
                    let quoted = |amount: u64| {
                        quote(&bench, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                    };
                    let thin = THIN
                        .iter()
                        .any(|(pool, mint)| *pool == name && input.to_string() == *mint);
                    // Whether neither mint of the pool withholds anything
                    // of a transfer: the backward way is read only then.
                    let output = pool.pair().other(&input).map(|side| side.mint);
                    let proportional = withheld(&bench, &input).is_none()
                        && output.is_some_and(|mint| withheld(&bench, &mint).is_none());
                    let spot = |amount: u64, mode: Mode| {
                        at_spot(&bench, &*pool, &input, amount, mode)
                            .unwrap_or_else(|refusal| panic!("{what}: {amount}: {refusal}"))
                    };
                    // What a swap of an amount is paid over its answer at
                    // most, as the pool declares it: the guard reads the
                    // answer with it.
                    let over = |amount: u64| beats(&bench, &*pool, &input, amount, Mode::ExactIn);
                    // What an output costs; nothing costs nothing.
                    let cost_of = |out: u64| match out {
                        0 => 0,
                        out => spot(out, Mode::ExactOut),
                    };
                    // **What a quote of `amount` is at the rate**: what it
                    // pays less the bound its pool declares, and, where
                    // that reaches the answer, the atom the answer is
                    // rounded up by. A quote whose venue rounds its fee
                    // down can reach it: the floor gives back under an
                    // atom of the fee's mint, which can take it past the
                    // rate's own value.
                    let at_the_rate = |amount: u64, paid: u64| {
                        let less = paid.saturating_sub(over(amount));
                        match less {
                            0 => 0,
                            less if less >= spot(amount, Mode::ExactIn) => less - 1,
                            less => less,
                        }
                    };
                    for amount in ladder() {
                        // A quote that pays nothing is no trade: from the
                        // first that is paid an atom.
                        let Some(paid) = quoted(amount).ok().filter(|paid| paid.amount != 0) else {
                            continue;
                        };
                        all.trades += 1;
                        let trade = amounts(amount, paid.amount);
                        // Both ways: what the amount is worth, and what
                        // the output costs, each read with the bound the
                        // pool declares for the amount: forward the most
                        // a swap of it is paid, backward the output less
                        // the bound.
                        let (answer, bound) = (spot(amount, Mode::ExactIn), over(amount));
                        let worth = answer.saturating_add(bound);
                        let cost = cost_of(paid.amount.saturating_sub(bound));
                        all.beaten += u32::from(paid.amount > answer);
                        // What the output costs at the rate the answer is
                        // the rounding of: less the bound and, where that
                        // reaches the answer, the atom it is rounded up by.
                        let below = at_the_rate(amount, paid.amount);
                        let at_the_answer = below < paid.amount.saturating_sub(bound);
                        all.at_the_answer += u32::from(at_the_answer);
                        let side = if input == pool.pair().quote.mint {
                            "buy"
                        } else {
                            "sale"
                        };
                        let here = per_way.entry((prefix, side)).or_insert((0, 0, u64::MAX));
                        here.0 += u32::from(at_the_answer);
                        if bound != 0 {
                            here.2 = here.2.min(worth - paid.amount);
                        }
                        assert!(
                            paid.amount <= worth && cost_of(below) <= amount,
                            "{what}: {amount} paid {}, worth {answer} and {bound}, costs {}",
                            paid.amount,
                            cost_of(below)
                        );
                        let own = Reference::own(&[AtSpot {
                            route: trade,
                            worth: &[worth],
                            cost: &[cost],
                            proportional,
                        }]);
                        let forward = (worth != u64::MAX)
                            .then(|| impact_bps(trade, amounts(amount, worth)))
                            .flatten();
                        let backward = (cost != u64::MAX)
                            .then(|| impact_bps(trade, amounts(cost, paid.amount)))
                            .flatten();
                        assert_eq!(
                            impact_bps(trade, own.price),
                            forward.or(backward.filter(|_| proportional)),
                            "{what}: {amount}"
                        );
                        let Some(impact) = impact_bps(trade, own.price) else {
                            // Worth more than a u64 holds, and paid what
                            // costs under an atom of what it gave, or across
                            // a mint that withholds: neither way has a
                            // number, and the trade is declined for that.
                            assert!(
                                worth == u64::MAX && (cost == 0 || !proportional),
                                "{what}: {amount}"
                            );
                            all.cut_across_a_mint_that_withholds += u32::from(cost != 0);
                            let step = Step {
                                amount_in: amount,
                                amount_out: paid.amount,
                                fee: 0,
                                fee_side: FeeSide::Input,
                            };
                            assert_eq!(
                                check(&[&[step]], trade, &[own], HALF),
                                Err(Declined::ImpactUnknown)
                            );
                            all.unmeasured += 1;
                            continue;
                        };
                        all.measured += 1;
                        all.cut += u32::from(worth == u64::MAX);
                        all.forward_alone += u32::from(backward.is_none());
                        let backward_less = forward.zip(backward).is_some_and(|(f, b)| b < f);
                        all.backward_less += u32::from(backward_less);
                        let dust = paid.amount < 1_000;
                        all.dust += u32::from(dust);

                        // Held to the default fee limit, and half the
                        // price as the impact's.
                        let step = Step {
                            amount_in: amount,
                            amount_out: paid.amount,
                            fee: paid.fee_amount,
                            fee_side: if paid.fee_mint == input {
                                FeeSide::Input
                            } else {
                                FeeSide::Output
                            },
                        };
                        let verdict = check(&[&[step]], trade, &[own], HALF);
                        if backward_less {
                            let by_the_cost = Reference {
                                against: Against::Own,
                                price: amounts(cost, paid.amount),
                            };
                            let other = check(&[&[step]], trade, &[by_the_cost], HALF);
                            all.decided_otherwise_backward +=
                                u32::from(other.is_ok() != verdict.is_ok());
                        }
                        match verdict {
                            Ok(measured) => {
                                assert_eq!(measured.impact.map(|impact| impact.bps), Some(impact));
                                all.served += 1;
                            }
                            Err(Declined::Fee { .. }) => all.over_the_fee += 1,
                            Err(Declined::Impact { bps, .. }) => {
                                assert_eq!(bps, impact);
                                all.over_the_impact += 1;
                            }
                            Err(Declined::ImpactUnknown) => {
                                panic!("{what}: {amount}: no impact measured")
                            }
                        }
                        // A cut answer taken for a number: what it served
                        // is declined now.
                        let as_a_number = Reference {
                            against: Against::Own,
                            price: amounts(amount, worth),
                        };
                        if worth == u64::MAX
                            && check(&[&[step]], trade, &[as_a_number], HALF).is_ok()
                        {
                            assert!(
                                matches!(verdict, Err(Declined::Impact { .. })),
                                "{what}: {amount}: {verdict:?}"
                            );
                            let read = impact_bps(trade, as_a_number.price).unwrap();
                            all.most_read_as_a_number = all.most_read_as_a_number.max(read);
                            all.least_read_now = match all.cut_and_served_as_a_number {
                                0 => impact,
                                _ => all.least_read_now.min(impact),
                            };
                            all.cut_and_served_as_a_number += 1;
                        }

                        // The probe: the same pool's quote for a 1,024th,
                        // capped at its answer, and an atom under it where
                        // it reaches it: the answer is rounded up, and a
                        // quote at it is over what the rate makes of the
                        // probe by up to that atom.
                        let small = probe(amount);
                        let by_probe = quoted(small)
                            .ok()
                            .map(|at_probe| {
                                let answer = spot(small, Mode::ExactIn);
                                all.probes_beaten += u32::from(at_probe.amount > answer);
                                // An answer of nothing (a mint that leaves
                                // nothing of the probe) caps nothing.
                                let capped = answer != 0 && at_probe.amount >= answer;
                                per_way.entry((prefix, side)).or_insert((0, 0, u64::MAX)).1 +=
                                    u32::from(capped);
                                let paid = if capped { answer - 1 } else { at_probe.amount };
                                amounts(small, paid)
                            })
                            .and_then(|price| Some((price, impact_bps(trade, price)?)));
                        let Some((price, probed)) = by_probe else {
                            all.not_by_the_probe += 1;
                            all.dust_not_by_the_probe += u32::from(dust);
                            continue;
                        };
                        all.by_the_probe += 1;
                        // Never more than the trade's own price reads, cut
                        // answer or not.
                        assert!(
                            probed <= impact,
                            "{what}: {amount}: {probed} by the probe, {impact} by its own price"
                        );
                        let under = impact.saturating_sub(probed);
                        all.furthest_under = all.furthest_under.max(under);
                        let Some(forward) = forward else {
                            continue;
                        };
                        // What the probe itself falls short of its spot
                        // answer, in bps rounded up. Across a mint that
                        // withholds, what it withholds is charged at each
                        // amount (`dad_venue::spot`): the probe's answer is
                        // at another rate than the trade's, and the probe
                        // falls short of the trade's own rate by that too.
                        // The bound there takes that shortfall, which is
                        // all but what the forward reading less the
                        // probe's is: on such a way it is near an identity,
                        // and holds no module's spot answer at one amount
                        // against its answer at another. What holds them
                        // there, in every module, is the ladder of each way
                        // (`check::spot_net`, between the amounts the pool
                        // itself moves) and each module's own proofs.
                        let short_of = |worth: u64| {
                            (u128::from(worth.saturating_sub(price.amount_out)) * 10_000)
                                .div_ceil(u128::from(worth).max(1))
                                as u16
                        };
                        // The probe's own answer read as the trade's is,
                        // with the bound its pool declares for it.
                        let probe_worth = spot(small, Mode::ExactIn).saturating_add(over(small));
                        // Round the trade's rate up when expressing it on
                        // the probe's size. Rounding down can hide an atom
                        // of shortfall, even across a proportional pair.
                        let at_the_trades_rate =
                            (u128::from(worth) * u128::from(small)).div_ceil(u128::from(amount));
                        let short = short_of(probe_worth).max(short_of(
                            u64::try_from(at_the_trades_rate).unwrap_or(u64::MAX),
                        ));
                        let past = forward.saturating_sub(probed).saturating_sub(short + 1);
                        assert!(
                            past == 0,
                            "{what}: {amount}: {probed} by the probe, {forward} forward, and the \
                             probe is {short} short"
                        );
                        // A probe of a million atoms that is paid a
                        // million: the atoms its venue rounds are nothing
                        // of it, on either side, and what is left is the
                        // probe's own size against its pool.
                        if small >= 1_000_000 && price.amount_out >= 1_000_000 {
                            if thin {
                                all.over_ten_on_the_thin_ways += u32::from(under > 10);
                            } else {
                                assert!(under <= 10, "{what}: {amount}: {under}");
                            }
                            all.furthest_under_of_a_large_probe =
                                all.furthest_under_of_a_large_probe.max(under);
                            if short <= 9 {
                                all.furthest_under_of_a_large_probe_that_moves_nothing = all
                                    .furthest_under_of_a_large_probe_that_moves_nothing
                                    .max(under);
                            }
                        }
                    }
                }
            }
        }
        assert_eq!(
            all,
            Measures {
                trades: 52_828,
                measured: 52_473,
                unmeasured: 355,
                cut_across_a_mint_that_withholds: 277,
                cut: 2_467,
                cut_and_served_as_a_number: 128,
                most_read_as_a_number: 4_890,
                least_read_now: 6_238,
                forward_alone: 638,
                backward_less: 4_965,
                decided_otherwise_backward: 1,
                by_the_probe: 41_394,
                not_by_the_probe: 11_079,
                served: 37_308,
                over_the_fee: 897,
                over_the_impact: 14_268,
                furthest_under: 8_292,
                furthest_under_of_a_large_probe: 1_148,
                over_ten_on_the_thin_ways: 370,
                furthest_under_of_a_large_probe_that_moves_nothing: 7,
                dust: 8_530,
                dust_not_by_the_probe: 7_642,
                beaten: 757,
                probes_beaten: 1_759,
                at_the_answer: 3_271,
            }
        );
        let per_way: Vec<_> = per_way
            .into_iter()
            .filter(|(_, (atom, capped, nearest))| {
                *atom != 0 || *capped != 0 || *nearest != u64::MAX
            })
            .collect();
        assert_eq!(
            per_way,
            [
                (("add-decimals-", "buy"), (324, 324, u64::MAX)),
                (("add-decimals-", "sale"), (198, 16, u64::MAX)),
                (("aldrin-", "buy"), (0, 35, 1)),
                (("aldrin-", "sale"), (0, 1, u64::MAX)),
                (("bankineco-", "sale"), (25, 18, 1)),
                (("boop-fun-", "buy"), (0, 144, 1)),
                (("boop-fun-", "sale"), (0, 136, 1)),
                (("dexlab-", "buy"), (0, 74, 1)),
                (("dexlab-", "sale"), (0, 22, 1)),
                (("fluxbeam-", "buy"), (0, 56, 4)),
                (("fluxbeam-", "sale"), (0, 47, 1)),
                (("gavel-", "buy"), (8, 101, 0)),
                (("gavel-", "sale"), (25, 22, u64::MAX)),
                (("heaven-", "buy"), (0, 194, 1)),
                (("heaven-", "sale"), (18, 64, 0)),
                (("hylo-exchange-", "buy"), (96, 96, u64::MAX)),
                (("jup-earn-", "sale"), (30, 0, u64::MAX)),
                (("m-swap-", "buy"), (392, 296, u64::MAX)),
                (("m-swap-", "sale"), (390, 522, 0)),
                (("memefun-", "buy"), (0, 14, 489)),
                (("memefun-", "sale"), (0, 6, 3)),
                (("meteora-damm-v1-", "buy"), (0, 3, 2)),
                (("meteora-damm-v1-", "sale"), (0, 6, 2)),
                (("meteora-dlmm-", "buy"), (0, 1, u64::MAX)),
                (("moonit-", "buy"), (8, 247, 0)),
                (("moonit-", "sale"), (66, 159, 0)),
                (("orca-v1-", "buy"), (0, 7, 1)),
                (("orca-v1-", "sale"), (0, 4, 1)),
                (("orca-v2-", "buy"), (0, 31, 1)),
                (("orca-v2-", "sale"), (0, 31, 1)),
                (("orca-whirlpool-", "buy"), (0, 1, u64::MAX)),
                (("penguin-", "buy"), (0, 8, 1)),
                (("penguin-", "sale"), (0, 0, 1)),
                (("perena-", "buy"), (0, 17, 2)),
                (("perena-", "sale"), (0, 11, 2)),
                (("raydium-cpmm-", "buy"), (0, 3, u64::MAX)),
                (("saber-", "buy"), (0, 103, 1)),
                (("saber-", "sale"), (0, 77, 1)),
                (("sanctum-infinity-", "buy"), (46, 29, u64::MAX)),
                (("sanctum-sols-", "buy"), (192, 192, u64::MAX)),
                (("sanctum-sols-", "sale"), (111, 111, u64::MAX)),
                (("saros-", "buy"), (0, 15, 2)),
                (("saros-", "sale"), (0, 3, 1_293)),
                (("scale-amm-", "buy"), (0, 133, 49)),
                (("scale-amm-", "sale"), (0, 45, 1)),
                (("solayer-", "buy"), (480, 480, u64::MAX)),
                (("solayer-", "sale"), (248, 248, u64::MAX)),
                (("stabble-stable-", "buy"), (0, 0, 2)),
                (("stabble-stable-", "sale"), (0, 0, 2)),
                (("stabble-weighted-", "buy"), (0, 107, 2)),
                (("stabble-weighted-", "sale"), (0, 110, 4)),
                (("stableswap-", "buy"), (334, 334, u64::MAX)),
                (("stableswap-", "sale"), (213, 213, u64::MAX)),
                (("stepn-", "buy"), (0, 49, 1)),
                (("stepn-", "sale"), (0, 1, u64::MAX)),
                (("token-swap-", "buy"), (0, 9, 1)),
                (("token-swap-", "sale"), (0, 1, 1)),
                (("trends-", "buy"), (0, 123, 1)),
                (("trends-", "sale"), (10, 29, 0)),
                (("vault-liquid-", "sale"), (24, 15, u64::MAX)),
                (("virtuals-", "buy"), (0, 144, 1)),
                (("virtuals-", "sale"), (33, 172, 0)),
            ],
            "each way of a module where the atom of the answer is taken off a trade, a probe is \
             capped at its answer, or a trade has a bound: those trades, those probes, and how \
             near a trade with a bound comes to it"
        );
    }

    /// **A route's own price is each pool's answer fed to the next, each
    /// way.** A route there and back crosses two recorded SOL/USDC pools,
    /// SOL to USDC on one and USDC to SOL on another. For every amount of
    /// the ladder both pools quote, each paying an atom:
    ///
    /// - forward, the first pool's answer for the amount is given to the
    ///   second; backward, what the route's output costs on the second is
    ///   asked of the first. The route pays no more than the one and gave
    ///   no less than the other, and its impact is the forward reading,
    ///   the backward where the forward has an answer cut at a u64. Where
    ///   the backward reads less, no route is decided otherwise for it;
    /// - the forward reading is the two steps' compounded, to two bps and
    ///   the atom each answer is rounded up by: what each pool takes of
    ///   its own step shows through the whole.
    #[test]
    fn a_routes_reference_is_each_pools_answer_fed_to_the_next() {
        let usdc: Address = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"
            .parse()
            .unwrap();
        let mut pools = Vec::new();
        for (prefix, venue) in modules() {
            pools.extend(opened(prefix, venue).into_iter().filter(|opened| {
                let pair = opened.pool.pair();
                pair.has(&WRAPPED_SOL_MINT) && pair.has(&usdc)
            }));
        }
        let names: Vec<&str> = pools.iter().map(|pool| pool.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "aldrin-sol-usdc",
                "crema-sol-usdc",
                "dexlab-sol-usdc",
                "dlmm-pro-orders",
                "dlmm-pro-sol-usdc",
                "dlmm-pro-timed",
                "guacswap-sol-usdc",
                "meteora-damm-v1-sol-usdc",
                "meteora-dlmm-holes",
                "meteora-dlmm-limit-orders",
                "meteora-dlmm-sol-usdc",
                "omnipair-sol-usdc",
                "orca-v1-sol-usdc",
                "orca-v1-thin",
                "orca-v2-sol-usdc",
                "orca-v2-thin",
                "orca-whirlpool-adaptive",
                "orca-whirlpool-sol-usdc",
                "orca-whirlpool-splash",
                "pancakeswap-sol-usdc",
                "penguin-sol-usdc",
                "penguin-thin",
                "pumpswap-flat",
                "raydium-clmm-sol-usdc",
                "raydium-cpmm-sol-usdc",
                "raydium-cpmm-trade-50",
                "raydium-cpmm-trade-7000",
                "raydium-v4-sol-usdc",
                "saros-sol-usdc",
                "saros-dlmm-sol-usdc",
                "stabble-clmm-sol-usdc",
                "stabble-weighted-20-80",
                "stabble-weighted-25-75",
                "stabble-weighted-50-50",
                "stabble-weighted-three-tokens",
                "stabble-weighted-usdc-sol",
                "stepn-sol-usdc",
                "token-swap-constant-price",
            ]
        );
        let (mut routes, mut to_two_bps, mut furthest) = (0, 0, 0u16);
        let (mut forward_cut, mut backward_less, mut forward_alone) = (0, 0, 0);
        let mut decided_otherwise = 0;
        for there in &pools {
            for back in &pools {
                if there.name == back.name {
                    continue;
                }
                let step = |on: &Opened, input: &Address, amount: u64| {
                    quote(
                        &on.bench,
                        &*on.pool,
                        input,
                        amount,
                        Mode::ExactIn,
                        Walk::WIDEST,
                    )
                    .map(|quoted| quoted.amount)
                };
                let spot = |on: &Opened, input: &Address, amount: u64, mode: Mode| {
                    at_spot(&on.bench, &*on.pool, input, amount, mode).unwrap()
                };
                // The bound a pool declares for what its step took.
                let over = |on: &Opened, input: &Address, amount: u64| {
                    beats(&on.bench, &*on.pool, input, amount, Mode::ExactIn)
                };
                // What an amount of the output costs, the bound taken off.
                let cost_of = |on: &Opened, input: &Address, out: u64, bound: u64| match out
                    .saturating_sub(bound)
                {
                    0 => 0,
                    less => spot(on, input, less, Mode::ExactOut),
                };
                for amount in ladder() {
                    // A step that pays nothing is no route.
                    let Some(middle) = step(there, &WRAPPED_SOL_MINT, amount)
                        .ok()
                        .filter(|m| *m != 0)
                    else {
                        continue;
                    };
                    let Some(out) = step(back, &usdc, middle).ok().filter(|out| *out != 0) else {
                        continue;
                    };
                    let what = format!("{amount} on {}, then {}", there.name, back.name);
                    let trade = amounts(amount, out);
                    // Each pool's answer fed to the next, each way, with
                    // the bound each pool declares for what its step took.
                    let (over_there, over_back) = (
                        over(there, &WRAPPED_SOL_MINT, amount),
                        over(back, &usdc, middle),
                    );
                    let worth_there = spot(there, &WRAPPED_SOL_MINT, amount, Mode::ExactIn)
                        .saturating_add(over_there);
                    let worth =
                        spot(back, &usdc, worth_there, Mode::ExactIn).saturating_add(over_back);
                    let cost_back = cost_of(back, &usdc, out, over_back);
                    // Nothing costs nothing, and is not asked.
                    let cost = cost_of(there, &WRAPPED_SOL_MINT, cost_back, over_there);
                    assert!(cost <= amount, "{what}: costs {cost}");
                    // SOL and USDC withhold nothing of a transfer.
                    let own = Reference::own(&[AtSpot {
                        route: trade,
                        worth: &[worth_there, worth],
                        cost: &[cost_back, cost],
                        proportional: true,
                    }]);
                    let cut = worth_there == u64::MAX || worth == u64::MAX;
                    let forward = (!cut)
                        .then(|| impact_bps(trade, amounts(amount, worth)))
                        .flatten();
                    let backward = impact_bps(trade, amounts(cost, out));
                    let impact = impact_bps(trade, own.price)
                        .unwrap_or_else(|| panic!("{what}: not measured"));
                    assert_eq!(Some(impact), forward.or(backward), "{what}");
                    routes += 1;
                    forward_cut += u32::from(cut);
                    forward_alone += u32::from(backward.is_none());
                    if let Some((_, less)) = forward.zip(backward).filter(|(f, b)| b < f) {
                        backward_less += 1;
                        decided_otherwise += u32::from((impact > 5_000) != (less > 5_000));
                    }
                    furthest = furthest.max(impact);
                    let Some(forward) = forward else {
                        continue;
                    };
                    assert!(out <= worth, "{what}");
                    // The two steps, each against its own pool, compound.
                    let first = impact_bps(amounts(amount, middle), amounts(amount, worth_there));
                    let at_middle =
                        spot(back, &usdc, middle, Mode::ExactIn).saturating_add(over_back);
                    let second = impact_bps(amounts(middle, out), amounts(middle, at_middle));
                    let (first, second) = (first.unwrap(), second.unwrap());
                    let kept = (10_000 - u32::from(first)) * (10_000 - u32::from(second));
                    let compounded = (10_000 - kept.div_ceil(10_000)) as u16;
                    // To two bps, and the atom an answer is rounded up by
                    // and the bound its pool declares, which are bps of an
                    // answer of a few atoms and do not grow with it.
                    let share = |bound: u64, answer: u64| {
                        bound
                            .saturating_add(1)
                            .saturating_mul(10_000)
                            .div_ceil(answer)
                    };
                    let atoms = share(over_there, worth_there) + share(over_back, at_middle);
                    assert!(
                        u64::from(forward.abs_diff(compounded)) <= 2 + atoms,
                        "{what}: {forward}, and its steps {first} and {second}"
                    );
                    to_two_bps += u32::from(forward.abs_diff(compounded) <= 2);
                }
            }
        }
        assert_eq!(
            (
                routes,
                to_two_bps,
                furthest,
                forward_cut,
                forward_alone,
                backward_less,
                decided_otherwise
            ),
            (63_522, 55_879, 9_999, 0, 1_082, 6_498, 0),
            "routes measured; those whose forward reading is its steps' to two bps; the largest \
             impact among them; routes with an answer cut at a u64, read backward; routes the \
             backward way does not measure; routes it reads less; and of those, the ones its \
             reading would decide otherwise at a limit of a half"
        );
    }
}
