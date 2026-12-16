//! **A leg is priced only where its route can reach the other end.**
//!
//! A tier puts a route together leg by leg, each priced on what the one
//! before delivers. Where a later leg's pair has no pool the ask's venues
//! allow, no pool of the legs before it is on a route of that candidate,
//! whatever it pays: it is not priced. Between an end that is a hub and a
//! coin with one pool, that is every route but the coin's own pool: the
//! hub's legs to the other hubs and to its deepest neighbours, a few
//! hundred quotes and spot answers that are the same for every coin, are
//! priced for none of them.
//!
//! What is asked before a leg is priced is what the leg's own list would
//! answer: a leg has a pool exactly where its pair has one the ask's
//! venues allow ([`Candidates::leg`](super::candidates::Candidates::leg)),
//! and a half of two steps where one of its middles has one on both legs
//! ([`Candidates::half`](super::candidates::Candidates::half)). The lists
//! are the market's; nothing is priced to ask.
//!
//! **Where the look that prices every first leg is not cut, the routes
//! priced, their order, their alternates and the one served are that
//! look's**: a candidate left out here is one that look prices a part of
//! and never puts together. This look prices nothing the other does not,
//! and reads no spot answer of its own: at the same work it spends no
//! more, is not cut where the other is not, and answers as it does.
//!
//! **Where the ask's work cuts the search, it may answer differently from
//! the whole look cut by the same work, in either direction.** A look
//! that is cut answers on the prices it holds, and the two hold different
//! ones when the work is spent: this one has priced legs of later tiers
//! where the other priced legs that lead nowhere, and each may hold a
//! price a route of the other is put together from. It may serve a route
//! that pays more, or serve where the other answers `work_spent`; it may
//! serve one that pays less, or be refused where the other serves. At the
//! router's work (`route.work`, 1,024) a search is rarely cut, and the
//! tests hold a market the whole look does not fit in: there every answer
//! that differs pays more, or is the same without the mark of the cut.
//!
//! **A refusal no route explains is answered by the whole look.** Its
//! words are read from what the pools priced said, on a route or not: one
//! behind the gate, an account not held, an amount that buys nothing
//! ([`super::refusals::nothing`]). The first look does not read them,
//! which would spend spot answers the whole look does not spend before
//! its four steps: an ask that ends there is looked at again with every
//! first leg priced ([`Search::whole`]), and answered as that look
//! answers. The words of a refusal are those of the whole look, and such
//! an ask costs that look, and the first besides.

use super::quote::Search;
use crate::market::{Market, MintId};

impl<M: Market> Search<'_, M> {
    /// **Whether a leg from `from` to `to` has a pool the ask's venues
    /// allow**: where it has none no route crosses it, and the legs
    /// before it are not priced for it. Always, on the whole look.
    pub(super) fn joined(&mut self, from: MintId, to: MintId) -> bool {
        self.whole || self.allowed(from, to) > 0
    }

    /// **Whether a half of two steps from `from` to `to` has a middle**
    /// other than the ask's ends with a pool the ask's venues allow on
    /// both its legs: the only middles [`Search::half_two`] prices.
    /// Always, on the whole look.
    pub(super) fn half_joined(&mut self, from: MintId, to: MintId) -> bool {
        if self.whole {
            return true;
        }
        let m = self.p.m;
        let Some(middles) = self.lists.half(m, from, to) else {
            return false;
        };
        for &middle in middles.iter() {
            if !self.ends.has(middle)
                && self.allowed(from, middle) > 0
                && self.allowed(middle, to) > 0
            {
                return true;
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use dad_venue::{Address, Mode};

    use super::super::quote::kit::{self, ask, mint, Builds, Kit};
    use super::super::quote::{whole, without_one_step_first};
    use super::super::{quote, Answer, NoAnswer, Scratch, VenueSet};
    use crate::market::memory::MemoryMarket;
    use crate::market::Status;

    const E9: u64 = 1_000_000_000;

    /// A draw: the same numbers for the same seed.
    struct Draw(u64);

    impl Draw {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }

        fn below(&mut self, n: usize) -> usize {
            (self.next() % n as u64) as usize
        }
    }

    /// The coins of the made-up market.
    const COINS: usize = 14;

    fn coin(n: usize) -> Address {
        mint(&format!("reach coin {n:02}"))
    }

    /// **A market where most first legs lead nowhere**: the five hubs, the
    /// first two joined by a ranked pair, every two of the first three by
    /// four pools; fourteen coins, each with one or two pools, most to a
    /// hub, some to another coin; a walking pool and a curve. A coin with
    /// one pool is reached by that pool alone, a coin with a pool to
    /// another coin through it.
    fn world() -> (MemoryMarket, Vec<Address>) {
        let mut draw = Draw(0x2545_F491_4F6C_DD1D);
        let hubs = kit::hubs();
        let mut kit = Kit::default();
        for n in 0..26u64 {
            kit.pool(hubs[0], hubs[1], [(900 + n) * E9, (901 + n) * E9], 4);
        }
        for (a, b) in [(0, 2), (1, 2)] {
            for n in 0..4u64 {
                kit.pool(hubs[a], hubs[b], [(700 + n) * E9, (700 + 2 * n) * E9], 5);
            }
        }
        kit.pool(hubs[0], hubs[3], [300 * E9, 290 * E9], 10);
        kit.pool(hubs[1], hubs[4], [300 * E9, 310 * E9], 10);
        for n in 0..COINS {
            for pool in 0..1 + n % 2 {
                let other = match (n + pool) % 5 {
                    0 | 1 => hubs[0],
                    2 => hubs[1],
                    3 => hubs[2],
                    _ => coin((n + 3) % COINS),
                };
                let held = [
                    E9 * (1 + draw.below(90) as u64),
                    E9 * (1 + draw.below(90) as u64),
                ];
                kit.pool(coin(n), other, held, [4, 25, 30, 100][draw.below(4)]);
            }
        }
        kit.walk(coin(1), hubs[0]);
        kit.curve(coin(COINS - 1), dad_testkit::curve::CurveState::LAUNCH);
        let mints = hubs.into_iter().chain((0..COINS).map(coin)).collect();
        (kit.market(), mints)
    }

    /// The same answer, but for the quotes it spent.
    fn same(a: &Result<Answer, NoAnswer>, b: &Result<Answer, NoAnswer>) -> bool {
        match (a, b) {
            (Ok(a), Ok(b)) => {
                let mut a = a.clone();
                a.spent.quotes = b.spent.quotes;
                a == *b
            }
            (Err(a), Err(b)) => a == b,
            _ => false,
        }
    }

    /// **Every ask is answered as the look that prices every first leg
    /// answers it**: every pair of the market's mints and every cycle,
    /// exact in and exact out, one step to four, split or not, with every
    /// venue and with one left out, at two amounts: the same route, the
    /// same amounts, measures, refusals and declined routes, or the same
    /// refusal, for no more quotes; and for a fifth fewer and more, over
    /// those served.
    #[test]
    fn every_ask_is_answered_as_the_whole_look_answers_it() {
        let (market, mints) = world();
        let builds = Builds::default();
        let (mut scratch, mut other) = (Scratch::new(), Scratch::new());
        let (mut asked, mut served, mut spent, mut spent_whole) = (0u32, 0u32, 0u64, 0u64);
        let mut wrong = Vec::new();
        for (i, &input) in mints.iter().enumerate() {
            for (o, &output) in mints.iter().enumerate() {
                for case in 0..12usize {
                    let mut asked_of = ask(input, output, [3_000_000, 70 * E9][case % 2], 0);
                    asked_of.max_steps = [2, 3, 4][case % 3];
                    asked_of.mode = if case % 4 == 3 {
                        Mode::ExactOut
                    } else {
                        Mode::ExactIn
                    };
                    asked_of.split = case % 5 == 0;
                    if (i + o + case) % 7 == 0 {
                        asked_of.venues = VenueSet::ALL.without(kit::VAULTS);
                    }
                    // Neither look is cut: a look that is sees fewer routes.
                    asked_of.work = 1_000_000;
                    let pruned = quote(&market, &builds, &asked_of, None, &mut scratch);
                    let whole = whole(&market, &builds, &asked_of, &mut other);
                    asked += 1;
                    if let (Ok(pruned), Ok(whole)) = (&pruned, &whole) {
                        served += 1;
                        spent += u64::from(pruned.spent.quotes);
                        spent_whole += u64::from(whole.spent.quotes);
                        if pruned.spent.quotes > whole.spent.quotes {
                            wrong.push(format!("{i} to {o}, case {case}: more quotes"));
                        }
                    }
                    if !same(&pruned, &whole) {
                        wrong.push(format!(
                            "{i} to {o}, case {case}: {pruned:?} against {whole:?}"
                        ));
                    }
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} of {asked}: {:#?}",
            wrong.len(),
            &wrong[..1]
        );
        // The asks are many, a third of them and more are served, and the
        // whole look spends a quarter more quotes on those served.
        assert!(asked > 4_000 && served > asked / 3, "{served} of {asked}");
        assert!(spent * 5 < spent_whole * 4, "{spent} against {spent_whole}");
    }

    /// **A coin with one pool to a hub costs its own pool**: bought with
    /// the hub at up to four steps, the pool's quote and the guard's
    /// forward spot answer, two units, where the whole look also prices
    /// the hub's legs to the other hubs and between them, and spends 42.
    #[test]
    fn a_coin_with_one_pool_costs_its_own_pool_and_the_guards_answers() {
        let [s, u, t, ..] = kit::hubs();
        let x = mint("reach x");
        let mut kit = Kit::default();
        for n in 0..26u64 {
            kit.pool(s, u, [(900 + n) * E9, (901 + n) * E9], 4);
        }
        for n in 0..4u64 {
            kit.pool(s, t, [(700 + n) * E9, (700 + 2 * n) * E9], 5);
            kit.pool(u, t, [(700 + n) * E9, (700 + 2 * n) * E9], 5);
        }
        let own = kit.pool(x, s, [50 * E9, 60 * E9], 25);
        let market = kit.market();
        let asked = ask(s, x, 1_000_000, 4);
        let answer = kit::quote(&market, &asked).unwrap();
        assert_eq!(kit::pools(&answer), [own]);
        assert_eq!(answer.spent.quotes, 2);
        let whole = whole(&market, &Builds::default(), &asked, &mut Scratch::new()).unwrap();
        assert_eq!(kit::pools(&whole), [own]);
        assert_eq!(whole.spent.quotes, 42);
    }

    /// What a look spent and whether it was cut, where it served.
    fn spent(answer: &Result<Answer, NoAnswer>) -> Option<(u32, bool)> {
        let answer = answer.as_ref().ok()?;
        Some((answer.spent.quotes, answer.spent.cut.is_some()))
    }

    /// **How the search's answer differs from the whole look's**, where it
    /// does: by the amount first, exact in what is paid out and exact out
    /// what is spent.
    fn differs(
        mode: Mode,
        search: &Result<Answer, NoAnswer>,
        whole: &Result<Answer, NoAnswer>,
    ) -> &'static str {
        match (search, whole) {
            (Ok(a), Ok(b)) => {
                let mut marked = a.clone();
                marked.spent = b.spent;
                let better = match mode {
                    Mode::ExactIn => a.amount_out.cmp(&b.amount_out),
                    Mode::ExactOut => b.amount_in.cmp(&a.amount_in),
                };
                match better {
                    _ if marked == *b => "the cut mark alone",
                    std::cmp::Ordering::Greater => "a better amount",
                    std::cmp::Ordering::Equal => "the same amounts",
                    std::cmp::Ordering::Less => "a worse amount",
                }
            }
            (Ok(_), Err(_)) => "served, where refused",
            (Err(_), Ok(_)) => "refused, where served",
            (Err(_), Err(_)) => "another refusal",
        }
    }

    /// **At the cap, the search serves what the whole look serves.** A
    /// coin on its launch curve, which refuses its sale for depth, with a
    /// pool to the second hub, sold for a coin whose two pools are to the
    /// fifth hub, one paying ten times the other: the route is of four
    /// steps, and three steps through the curve would end at the coin
    /// bought, so the first look prices the curve and no other first
    /// leg. What the curve's refusal is worth is the whole look's to
    /// read: the first look spends nothing on it, and its four steps have
    /// the work the whole look's have. At every work from 1 to 24 the
    /// search answers as the whole look does at that work, route, amount
    /// and cut, for no more quotes: 10,251,740 at a work of 11, where
    /// one pool of the last leg is priced; the route through the better
    /// one, 102,328,572, from 12; uncut from 15.
    #[test]
    fn at_the_cap_the_search_serves_what_the_whole_look_serves() {
        let [s, u, _, _, m] = kit::hubs();
        let (c, x) = (mint("reach c"), mint("reach x"));
        let mut kit = Kit::default();
        for n in 0..3u64 {
            kit.pool(s, u, [(9_000 + n) * E9, (9_010 + 2 * n) * E9], 4);
        }
        kit.pool(s, m, [3_000 * E9, 3_100 * E9], 10);
        kit.pool(s, m, [3_000 * E9, 300 * E9], 10);
        kit.curve(c, dad_testkit::curve::CurveState::LAUNCH);
        kit.pool(c, u, [50 * E9, 60 * E9], 25);
        kit.pool(x, m, [50 * E9, 60 * E9], 25);
        kit.pool(x, m, [50 * E9, 6 * E9], 25);
        let market = kit.market();
        let builds = Builds::default();
        let mut asked = ask(c, x, 10_000_000, 4);
        asked.limits = crate::guard::Limits::NONE;
        let (mut paid, mut uncut) = (Vec::new(), None);
        for work in 1..=24u32 {
            asked.work = work;
            let search = quote(&market, &builds, &asked, None, &mut Scratch::new());
            let whole = whole(&market, &builds, &asked, &mut Scratch::new());
            assert!(same(&search, &whole), "work {work}");
            assert!(spent(&search) <= spent(&whole), "work {work}: more quotes");
            if let Ok(search) = &search {
                assert_eq!(search.routes[0].steps.len(), 4);
                if paid
                    .last()
                    .is_none_or(|&(_, last)| last != search.amount_out)
                {
                    paid.push((work, search.amount_out));
                }
                if search.spent.cut.is_none() {
                    uncut.get_or_insert((work, search.spent.quotes));
                }
            }
        }
        assert_eq!(paid, [(11, 10_251_740), (12, 102_328_572)]);
        assert_eq!(uncut, Some((15, 19)));
    }

    /// **A market where asks go on to four steps**: the first hub with
    /// pools to the second, the fourth and the fifth; twelve coins, each
    /// with one or two pools drawn. Every other coin is on its launch
    /// curve, which refuses its sale for depth, and trades with the
    /// second hub, the third or another coin; the rest trade with the
    /// fifth hub, the fourth or another coin.
    fn far_world() -> (MemoryMarket, Vec<Address>) {
        const FAR: usize = 12;
        let far = |n: usize| mint(&format!("reach far coin {n:02}"));
        let mut draw = Draw(0x9E37_79B9_7F4A_7C15);
        let hubs = kit::hubs();
        let [s, u, t, j, m] = hubs;
        let mut kit = Kit::default();
        for n in 0..3u64 {
            kit.pool(s, u, [(9_000 + n) * E9, (9_010 + 2 * n) * E9], 4);
        }
        kit.pool(s, m, [3_000 * E9, 3_100 * E9], 10);
        kit.pool(s, m, [3_000 * E9, 300 * E9], 10);
        kit.pool(s, j, [3_000 * E9, 2_900 * E9], 10);
        for n in 0..FAR {
            for _ in 0..1 + draw.below(2) {
                let other = match (draw.below(6), n % 2 == 0) {
                    (0..=2, true) => u,
                    (3 | 4, true) => t,
                    (0..=2, false) => m,
                    (3 | 4, false) => j,
                    _ => far((n + 1 + draw.below(FAR - 1)) % FAR),
                };
                let held = [
                    E9 * (40 + draw.below(60) as u64),
                    E9 * (4 + draw.below(96) as u64),
                ];
                kit.pool(far(n), other, held, [4, 25, 30][draw.below(3)]);
            }
            if n % 2 == 0 {
                kit.curve(far(n), dad_testkit::curve::CurveState::LAUNCH);
            }
        }
        let mints = hubs.into_iter().chain((0..FAR).map(far)).collect();
        (kit.market(), mints)
    }

    /// **At the same work, the search spends no more than a whole look
    /// that is not cut, and answers as it does**: every pair of a drawn
    /// market's mints, exact in and exact out, at three steps and four,
    /// at the default limits and at none, at the router's work and at
    /// six under it down to 4. Wherever the whole look serves with its
    /// work not cut, the search serves the same route, amounts, measures
    /// and declined routes, uncut too, for no more quotes: the first
    /// look prices nothing the whole look does not, and reads no spot
    /// answer of its own.
    ///
    /// **Where the work cuts the whole look, the search may answer
    /// otherwise, in either direction**: the two hold different prices
    /// when the work is spent. On this market, at the works under the
    /// router's, it pays more on 273 asks and serves 761 the whole look
    /// refuses; it pays less on 15, and refuses none the whole look
    /// serves.
    #[test]
    fn at_the_same_work_the_search_spends_no_more_than_a_whole_look_not_cut() {
        let (market, mints) = far_world();
        let builds = Builds::default();
        let (mut scratch, mut other) = (Scratch::new(), Scratch::new());
        let (mut asked, mut uncut, mut under, mut fewer) = (0u32, 0u32, 0u32, 0u32);
        let mut cut = std::collections::BTreeMap::new();
        let mut wrong = Vec::new();
        for (i, &input) in mints.iter().enumerate() {
            for (o, &output) in mints.iter().enumerate() {
                for case in 0..8usize {
                    let mut asked_of = ask(input, output, [10_000_000, 3 * E9][case % 2], 0);
                    asked_of.limits = kit::HALF;
                    asked_of.max_steps = [4, 4, 3, 4][case % 4];
                    if case % 4 == 3 {
                        asked_of.mode = Mode::ExactOut;
                    }
                    if case < 4 {
                        asked_of.limits = crate::guard::Limits::NONE;
                    }
                    for work in [1_024u32, 48, 24, 16, 12, 8, 4] {
                        asked_of.work = work;
                        let search = quote(&market, &builds, &asked_of, None, &mut scratch);
                        let whole = whole(&market, &builds, &asked_of, &mut other);
                        asked += 1;

                        let Some((quotes, false)) = spent(&whole) else {
                            if !same(&search, &whole) {
                                let kind = differs(asked_of.mode, &search, &whole);
                                assert!(work < 1_024, "{i} to {o}, case {case}: {kind}");
                                *cut.entry(kind).or_insert(0u32) += 1;
                            }
                            continue;
                        };
                        uncut += 1;
                        under += u32::from(work < 1_024);
                        let said = match spent(&search) {
                            _ if !same(&search, &whole) => "another answer",
                            Some((spends, _)) if spends > quotes => "more quotes",
                            Some((spends, _)) => {
                                fewer += u32::from(spends < quotes);
                                continue;
                            }
                            None => "refused",
                        };
                        wrong.push(format!("{i} to {o}, case {case}, work {work}: {said}"));
                    }
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} of {uncut}: {:#?}",
            wrong.len(),
            &wrong[..wrong.len().min(4)]
        );
        // 16,184 asks; the whole look serves 8,554 of them uncut, 6,487
        // at a work under the router's; the search spends fewer quotes on
        // 4,926 of those (4,884 before the one step was looked at first,
        // which leaves the tiers out where it is the answer). (Fewer than
        // with the tiers' lists alone: the
        // routes the look prices past them are work, and cut the whole
        // look at a small work more often. More than while a half of two
        // steps still crossed the ask's ends: those halves spent quotes.
        // More than while four steps met only in the tiers' meets: every
        // mint two steps from both ends serves routes they missed.)
        assert_eq!((asked, uncut, under, fewer), (16_184, 8_554, 6_487, 4_926));
        // Where the whole look is cut or refuses, at a work under the
        // router's, the search answers otherwise on 1,817 asks, in
        // either direction.
        assert_eq!(
            cut.into_iter().collect::<Vec<_>>(),
            [
                ("a better amount", 285),
                ("a worse amount", 15),
                ("another refusal", 36),
                ("served, where refused", 761),
                ("the cut mark alone", 656),
                ("the same amounts", 64),
            ]
        );
    }

    /// **A market the whole look does not fit in the router's work**: the
    /// three core hubs on 23 pools a pair, one under the pools a pair is
    /// ranked from, so that a leg prices every one; the first hub with
    /// twenty-eight deep neighbours, each on 16 to 23 pools with it, up
    /// to nine with the second hub and up to five with the third; and
    /// eighteen coins of six shapes drawn: one pool to the first hub; a
    /// thin pool to the first hub and a deep one to a coin of its own
    /// that trades with the second; a pool to the second hub and one to
    /// the third; one pool to the fourth hub; one to a neighbour of the
    /// first; one to the fifth hub. The mints asked about: the first two
    /// hubs, then the coins.
    fn busy_world() -> (MemoryMarket, Vec<Address>) {
        const BUSY: usize = 18;
        let mut draw = Draw(0xD6E8_FEB8_6659_FD93);
        let [s, u, t, j, m] = kit::hubs();
        let mut kit = Kit::default();
        for n in 0..23u64 {
            kit.pool(s, u, [(9_000 + n) * E9, (9_010 + 2 * n) * E9], 4);
            kit.pool(s, t, [(7_000 + n) * E9, (7_000 + 3 * n) * E9], 5);
            kit.pool(u, t, [(7_000 + n) * E9, (7_001 + n) * E9], 1);
        }
        kit.pool(s, j, [3_000 * E9, 2_900 * E9], 10);
        kit.pool(u, m, [3_000 * E9, 3_100 * E9], 10);
        let near = |n: usize| mint(&format!("reach near coin {n:02}"));
        for n in 0..28usize {
            let depth = (2_000 - 40 * n as u64) * E9;
            for k in 0..16 + draw.below(8) as u64 {
                kit.pool(
                    near(n),
                    s,
                    [depth + k * E9, depth],
                    [4, 25, 30][draw.below(3)],
                );
            }
            for (hub, most) in [(u, 10), (t, 6)] {
                for _ in 0..draw.below(most) {
                    let held = [500 * E9, (480 + draw.below(40) as u64) * E9];
                    kit.pool(near(n), hub, held, 25);
                }
            }
        }
        let mut mints = vec![s, u];
        for n in 0..BUSY {
            let coin = mint(&format!("reach busy coin {n:02}"));
            let held = [
                E9 * (40 + draw.below(60) as u64),
                E9 * (40 + draw.below(60) as u64),
            ];
            match draw.below(6) {
                0 => {
                    kit.pool(coin, s, held, 25);
                }
                1 => {
                    let own = mint(&format!("reach busy side {n:02}"));
                    kit.pool(coin, s, [held[0] / 50, held[1] / 60], 100);
                    kit.pool(coin, own, held, 4);
                    kit.pool(own, u, held, 4);
                }
                2 => {
                    kit.pool(coin, u, held, 25);
                    kit.pool(coin, t, held, 30);
                }
                3 => {
                    kit.pool(coin, j, held, 25);
                }
                4 => {
                    kit.pool(coin, near(draw.below(28)), held, 25);
                }
                _ => {
                    kit.pool(coin, m, held, 25);
                }
            }
            mints.push(coin);
        }
        (kit.market(), mints)
    }

    /// **At the router's work, no ask is answered worse than by the whole
    /// look**: every coin of a drawn market the whole look does not fit
    /// in, bought with each of the first two hubs and sold for it, exact
    /// in and exact out, at three steps and four, at `route.work`, 1,024.
    /// Every ask is served by both. The whole look is cut on 46 of the
    /// 288 and the search on 32; the 14 between differ, and nothing
    /// else does. Twelve pay more, or spend less exact out: the search
    /// reached a route the whole look was cut before. Two are the same
    /// route and amounts, not marked cut. None is paid less.
    #[test]
    fn at_the_routers_work_no_ask_is_answered_worse_than_by_the_whole_look() {
        let (market, mints) = busy_world();
        let builds = Builds::default();
        let (mut scratch, mut other) = (Scratch::new(), Scratch::new());
        let (mut asked, mut cut, mut cut_too) = (0u32, 0u32, 0u32);
        let mut kinds = std::collections::BTreeMap::new();
        for &hub in &mints[..2] {
            for &coin in &mints[2..] {
                for case in 0..8usize {
                    let (input, output) = if case % 2 == 0 {
                        (hub, coin)
                    } else {
                        (coin, hub)
                    };
                    let mut asked_of = ask(input, output, [20_000_000, E9][case / 2 % 2], 0);
                    asked_of.max_steps = [3, 4][case / 4];
                    if case % 4 == 3 {
                        asked_of.mode = Mode::ExactOut;
                    }
                    // The kit's ask is asked with the router's work.
                    assert_eq!(asked_of.work, 1_024);
                    let search = quote(&market, &builds, &asked_of, None, &mut scratch);
                    let whole = whole(&market, &builds, &asked_of, &mut other);
                    asked += 1;
                    cut += u32::from(spent(&whole).is_some_and(|(_, cut)| cut));
                    cut_too += u32::from(spent(&search).is_some_and(|(_, cut)| cut));
                    if same(&search, &whole) {
                        continue;
                    }
                    let kind = differs(asked_of.mode, &search, &whole);
                    *kinds.entry(kind).or_insert(0u32) += 1;
                }
            }
        }
        assert_eq!((asked, cut, cut_too), (288, 46, 32));
        assert_eq!(
            kinds.into_iter().collect::<Vec<_>>(),
            [("a better amount", 12), ("the cut mark alone", 2)]
        );
    }

    /// The search's answer and the whole look's, which are the same.
    fn both(market: &MemoryMarket, asked: &crate::route::Ask) -> Answer {
        let answer = kit::quote(market, asked);
        let whole = whole(market, &Builds::default(), asked, &mut Scratch::new());
        assert!(same(&answer, &whole), "{answer:?} against {whole:?}");
        answer.unwrap()
    }

    /// **A neighbour and a core hub, where the end has no pool with the
    /// hub**: six neighbours of one end, each with a pool to a core hub
    /// the other end trades with; the best is one of the two with fewest
    /// pools, which no other tier tries (the quote assets are the four
    /// with most). From the end with the neighbours, and to it.
    #[test]
    fn a_route_through_a_neighbour_and_a_hub_the_end_has_no_pool_with_is_served() {
        let [_, u, ..] = kit::hubs();
        let (a, x) = (mint("reach a"), mint("reach x"));
        let mut kit = Kit::default();
        let mut best = Vec::new();
        for n in 0..6u64 {
            let near = mint(&format!("reach near {n}"));
            // The last two pay most, and have two pools each.
            let fee = if n >= 4 { 1 } else { 100 };
            let first = kit.pool(a, near, [(500 + n) * E9, (500 + n) * E9], fee);
            let second = kit.pool(near, u, [(500 + n) * E9, (500 + n) * E9], fee);
            if n < 4 {
                kit.pool(near, mint(&format!("reach far {n}")), [E9, E9], 30);
            }
            best = vec![first, second];
        }
        let last = kit.pool(u, x, [700 * E9, 700 * E9], 4);
        let market = kit.market();
        best.push(last);
        assert_eq!(kit::pools(&both(&market, &ask(a, x, E9, 3))), best);
        best.reverse();
        assert_eq!(kit::pools(&both(&market, &ask(x, a, E9, 3))), best);
    }

    /// **One step and two through a quote asset, and two and one**, where
    /// the two steps cross a hub that is not core: a route only the tier
    /// of the quote assets puts together, each way round, which pays more
    /// than the pair's own pool.
    #[test]
    fn a_route_of_one_step_and_two_through_a_quote_asset_is_served_each_way() {
        let [.., j, _] = kit::hubs();
        let (a, q, x) = (mint("reach a"), mint("reach q"), mint("reach x"));
        // One step to the asset, two on: a, q, j, x.
        let mut kit = Kit::default();
        let pools = vec![
            kit.pool(a, q, [500 * E9, 500 * E9], 4),
            kit.pool(q, j, [500 * E9, 500 * E9], 4),
            kit.pool(j, x, [500 * E9, 500 * E9], 4),
        ];
        kit.pool(a, x, [500 * E9, 500 * E9], 100);
        assert_eq!(kit::pools(&both(&kit.market(), &ask(a, x, E9, 3))), pools);
        // Two steps to the asset, one on: a, j, q, x.
        let mut kit = Kit::default();
        let pools = vec![
            kit.pool(a, j, [500 * E9, 500 * E9], 4),
            kit.pool(j, q, [500 * E9, 500 * E9], 4),
            kit.pool(q, x, [500 * E9, 500 * E9], 4),
        ];
        kit.pool(a, x, [500 * E9, 500 * E9], 100);
        assert_eq!(kit::pools(&both(&kit.market(), &ask(a, x, E9, 3))), pools);
    }

    /// **No route crosses an end of its ask between its steps** (a sale
    /// for SOL through SOL, a quote asset and SOL again, whose build was
    /// refused: a plan sent back ends a
    /// route at the first step that pays the output mint). A coin `a` with
    /// a pool to the first core hub `s` and one to a quote asset `q`, and
    /// `q` with two pools to `s` priced far apart: `s`, `q` and `s` again
    /// pays four times the coin's own pool. Two steps and one through the
    /// quote asset once put that together; the route served is the coin's
    /// pool to `q` and `q`'s dear pool to `s`, which crosses no end. The
    /// same bought, back to front. Red without the rule: the first route
    /// crosses `s` between its steps.
    #[test]
    fn no_route_crosses_an_end_of_its_ask_between_its_steps() {
        let [s, ..] = kit::hubs();
        let (a, q) = (mint("reach a"), mint("reach q"));
        let mut kit = Kit::default();
        kit.pool(a, s, [500 * E9, 500 * E9], 4);
        let to_q = kit.pool(a, q, [500 * E9, 500 * E9], 100);
        kit.pool(s, q, [500 * E9, 1_000 * E9], 4);
        let dear = kit.pool(q, s, [500 * E9, 1_000 * E9], 4);
        let market = kit.market();
        let crosses = |answer: &Answer, ends: [Address; 2]| {
            let steps = &answer.routes[0].steps;
            steps[..steps.len() - 1]
                .iter()
                .any(|step| ends.contains(&step.output))
        };
        let sold = both(&market, &ask(a, s, E9, 3));
        assert!(!crosses(&sold, [a, s]), "{:?}", kit::pools(&sold));
        assert_eq!(kit::pools(&sold), [to_q, dear]);
        let bought = both(&market, &ask(s, a, E9, 3));
        assert!(!crosses(&bought, [s, a]), "{:?}", kit::pools(&bought));
    }

    /// **Three steps price nothing where their middle leg has no pool**:
    /// a coin with one pool to the third core hub, bought with the first,
    /// which has a ranked pair with the second; the second and the third
    /// have no pool. Two steps through the third hub are the route: its
    /// first leg's four pools and their spot answers, the coin's pool at
    /// what each of the best three delivers, and the guard's answer
    /// forward through the coin's pool, 12. The first hub's pair with the second is priced for no route.
    #[test]
    fn three_steps_whose_middle_leg_has_no_pool_price_nothing() {
        let [s, u, t, ..] = kit::hubs();
        let x = mint("reach x");
        let mut kit = Kit::default();
        for n in 0..26u64 {
            kit.pool(s, u, [(900 + n) * E9, (901 + n) * E9], 4);
        }
        for n in 0..4u64 {
            kit.pool(s, t, [(700 + n) * E9, (700 + 2 * n) * E9], 5);
        }
        kit.pool(t, x, [50 * E9, 60 * E9], 25);
        let market = kit.market();
        let asked = ask(s, x, 1_000_000, 4);
        let answer = both(&market, &asked);
        assert_eq!(answer.routes[0].steps.len(), 2);
        assert_eq!(answer.spent.quotes, 12);
    }

    /// **Four steps price no half to a mint nothing leaves for the other
    /// end**: the one route of the ask crosses the first core hub, and
    /// the coin also reaches the second in two steps, from which nothing
    /// goes on. Its four pools and the guard's four forward answers, 8.
    #[test]
    fn four_steps_price_no_half_that_nothing_goes_on_from() {
        let [s, u, ..] = kit::hubs();
        let (a, x) = (mint("reach a"), mint("reach x"));
        let (p, q, other) = (mint("reach p"), mint("reach q"), mint("reach other"));
        let mut kit = Kit::default();
        let pools = vec![
            kit.pool(a, p, [500 * E9, 500 * E9], 4),
            kit.pool(p, s, [500 * E9, 500 * E9], 4),
            kit.pool(s, q, [500 * E9, 500 * E9], 4),
            kit.pool(q, x, [500 * E9, 500 * E9], 4),
        ];
        kit.pool(a, other, [500 * E9, 500 * E9], 4);
        kit.pool(other, u, [500 * E9, 500 * E9], 4);
        let market = kit.market();
        let answer = both(&market, &ask(a, x, E9, 4));
        assert_eq!(kit::pools(&answer), pools);
        assert_eq!(answer.spent.quotes, 8);
    }

    /// **A refusal no route explains says what the whole look says**: a
    /// coin whose one pool is to a coin nothing else reaches, asked for
    /// with a hub whose leg to another hub is behind the gate. No route
    /// can cross that leg, and the leg is not priced by the first look;
    /// the answer is still the whole look's, `reread_gate`.
    #[test]
    fn a_refusal_no_route_explains_is_the_whole_looks() {
        let [s, u, ..] = kit::hubs();
        let (x, z) = (mint("reach x"), mint("reach z"));
        let mut kit = Kit::default();
        let gated = kit.pool(s, u, [900 * E9, 900 * E9], 4);
        kit.pool(x, z, [50 * E9, 60 * E9], 25);
        let mut market = kit.market();
        market.set_status(kit::pool_id(&market, gated), Status::Gated);
        let asked = ask(s, x, 1_000_000, 3);
        let whole = whole(&market, &Builds::default(), &asked, &mut Scratch::new());
        assert_eq!(whole, Err(NoAnswer::Gated));
        assert_eq!(kit::quote(&market, &asked), whole);
    }

    /// **The one step looked at first answers as the search without it**:
    /// every pair of the three drawn markets' mints, exact in and exact
    /// out, two steps to four, split or not, at the default limits and at
    /// none, at the router's work and at two works that cut the search.
    /// Where the one step is served first, the answer is the search's to
    /// the byte, its work aside, for fewer quotes on 24 of 25,200 asks
    /// (the one step served without the tiers: the hubs of these markets
    /// have few pools, and an ask with a hub at an end is searched whole);
    /// anywhere else the search is made whole, its work too.
    #[test]
    fn the_one_step_first_answers_as_the_search_without_it() {
        let builds = Builds::default();
        let mut other = Scratch::new();
        let (mut asked, mut fewer) = (0u32, 0u32);
        let mut wrong = Vec::new();
        for (w, (market, mints)) in [world(), far_world(), busy_world()].into_iter().enumerate() {
            for (i, &input) in mints.iter().enumerate() {
                for (o, &output) in mints.iter().enumerate() {
                    for case in 0..8usize {
                        let amount = [3_000_000, 70 * E9][case % 2];
                        let mut asked_of = ask(input, output, amount, [2, 3, 4][case % 3]);
                        if case % 4 == 3 {
                            asked_of.mode = Mode::ExactOut;
                        }
                        asked_of.split = case % 4 == 1;
                        if case >= 4 {
                            asked_of.limits = crate::guard::Limits::NONE;
                        }
                        for work in [1_024u32, 24, 8] {
                            asked_of.work = work;
                            // Buffers of their own: a pair the look did not
                            // serve is not looked at again in the same.
                            let first =
                                quote(&market, &builds, &asked_of, None, &mut Scratch::new());
                            let without =
                                without_one_step_first(&market, &builds, &asked_of, &mut other);
                            asked += 1;
                            let same = match (&first, &without) {
                                (Ok(a), Ok(b)) => {
                                    fewer += u32::from(a.spent.quotes < b.spent.quotes);
                                    Answer {
                                        spent: b.spent,
                                        ..a.clone()
                                    } == *b
                                }
                                _ => first == without,
                            };
                            if !same {
                                wrong.push(format!(
                                    "market {w}, {i} to {o}, case {case}, work {work}: {first:?} against {without:?}"
                                ));
                            }
                        }
                    }
                }
            }
        }
        assert!(
            wrong.is_empty(),
            "{} of {asked}: {:#?}",
            wrong.len(),
            &wrong[..wrong.len().min(2)]
        );
        assert_eq!((asked, fewer), (25_200, 24));
    }
}
