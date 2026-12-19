//! **No refusal is silent**: every pool of the ask's pair that did not
//! price is in the answer with why ([`PoolRefusal`]), served or not; and
//! where nothing is served, the answer says why, "no route" last.
//!
//! The pools listed are those that carry both mints of the ask, in the
//! pair's fixed order, at most [`Fixed::CAPACITY`] of them: one behind the
//! gate, one its module refused, one missing an account, one set aside as
//! an outlier. A pool touching one mint of the ask is a step of a longer
//! route, and is not listed.
//!
//! **Where nothing is served**, the first that holds of these:
//!
//! | What the search met | Answer |
//! |---|---|
//! | the work spent before a route passed, where a route of more steps than one could be | [`NoAnswer::WorkSpent`] |
//! | the pair's own pools priced, each dust, and none passed | [`NoAnswer::LowLiquidity`], the deepest and what it holds |
//! | routes priced, and the guard declined each | the best decline, its route ([`NoAnswer::Declined`]) |
//! | routes priced, and none builds | the best one's word ([`NoAnswer::Unbuildable`]) |
//! | the pair has pools, and the ask's venues leave none | [`NoAnswer::FilteredOut`] |
//! | a pool on the way behind the gate | [`NoAnswer::Gated`] |
//! | an account a pool reads not held | [`NoAnswer::Fetching`], the first accounts |
//! | the amount buys no atom on any pool it can go into | [`NoAnswer::NothingToSell`], with whether the pair has a pool |
//! | a mint not looked for in full | [`NoAnswer::Fetching`], discovering |
//! | the pair's pools hold only dust of a hub, none fills | [`NoAnswer::LowLiquidity`], the deepest and what it holds |
//! | the pair's pools cannot fill the amount | [`NoAnswer::NoDepth`] |
//! | a pool of the pair refused otherwise | [`NoAnswer::Refused`], the first |
//! | nothing within the steps | [`NoAnswer::NoRoute`] |
//!
//! An account not on chain is no account to read: a pool one of whose
//! accounts is not on chain ([`Status::Absent`](crate::market::Status))
//! is refused `absent`, on the way or in the pair, and that refusal is
//! said where nothing else is ("a pool of the pair refused otherwise", or
//! no route where it was not of the pair), never `fetching`.
//!
//! The rows from the gate down are read from what the pools priced said,
//! and so from which pools were priced: an ask that comes to them is
//! looked at whole, every first leg a tier looks at priced whether its
//! route can reach the other end or not ([`super::reach`]). "On the way"
//! is on a leg that look prices.
//!
//! "Buys no atom" is a pool that refused the amount for depth and whose
//! spot answer says it is worth an atom at most there, its bound with it,
//! or that it has nothing to trade that way at any amount. Its words stay
//! those clients branch on: a pair with a pool says `no_depth`, one with
//! none `no_route`, with the code `nothing_to_sell` beside them.
//!
//! **Dust** is a pool priced on its vaults ([`Kind::Vaults`]) that holds
//! under [`DUST`] atoms of the hub on its side: a pool that cannot carry a
//! trade worth naming. It is no floor: every pool is priced, and a size a
//! tiny pool fills within the limits is served from it; only where none
//! is served, and the pair's own pools are all there is, does the answer
//! say how little the pair holds. Where a pool of the pair is not dust, or
//! neither end is a hub, the answer is the guard's decline, or `no_depth`
//! where nothing filled.

use dad_token::account as token_account;
use dad_venue::{Address, Kind, Refusal, Walk};

use super::price::Pricer;
use super::{Dust, Fetching, Fixed, NoAnswer, PoolRefusal, Unpriced};
use crate::market::{Looked, Market, MintId, Pinned, PoolId};

/// The atoms of a hub under which a pool priced on its vaults is dust,
/// read only once none fills.
pub const DUST: u64 = 10_000_000;

/// **The most accounts not held a search keeps** beside the first an
/// answer names ([`Seen::wanted`]).
pub const WANTED_MOST: usize = 64;

/// **The most pools behind the gate a search keeps** ([`Seen::behind`]).
pub const GATED_MOST: usize = 64;

/// **What a search met while it priced**, beside its routes.
#[derive(Debug, Default)]
pub(super) struct Seen {
    /// A pool behind the gate.
    pub(super) gated: bool,
    /// The first accounts a pool reads that are not held.
    pub(super) missing: Fixed<Address, 8>,
    /// Every account a pool reads that is not held, once each, at most
    /// [`WANTED_MOST`]: what a caller that reads them all in one call asks
    /// for ([`super::Scratch::wanted`]), where an answer names the first.
    pub(super) wanted: Vec<Address>,
    /// Every pool behind the gate it met, once each, at most
    /// [`GATED_MOST`], whether it answered or not: what a caller that
    /// reads them asks for ([`super::Scratch::gated`]).
    pub(super) behind: Vec<PoolId>,
    /// How many pools the pair has, and those of them the ask's venues
    /// allow, in the pair's fixed order.
    pub(super) pair_pools: usize,
    pub(super) pair: Vec<PoolId>,
    /// The pools of the pair that did not price, by their place in the
    /// pair's fixed order.
    pub(super) refused: Vec<(usize, PoolId, PoolRefusal)>,
    /// The pools quoted with the ask's own amount out of its input that
    /// refused it for depth, until one answered otherwise
    /// (`first_other`): no more are kept after it.
    pub(super) first: Vec<PoolId>,
    pub(super) first_other: bool,
}

impl Seen {
    pub(super) fn clear(&mut self) {
        self.gated = false;
        self.missing.clear();
        self.wanted.clear();
        self.behind.clear();
        self.pair_pools = 0;
        self.pair.clear();
        self.refused.clear();
        self.first.clear();
        self.first_other = false;
    }

    /// The bytes the lists hold, at their capacities.
    pub(super) fn held(&self) -> usize {
        self.wanted.capacity() * size_of::<Address>()
            + self.behind.capacity() * size_of::<PoolId>()
            + self.pair.capacity() * size_of::<PoolId>()
            + self.refused.capacity() * size_of::<(usize, PoolId, PoolRefusal)>()
            + self.first.capacity() * size_of::<PoolId>()
    }

    /// Notes why a pool did not price.
    pub(super) fn unpriced(&mut self, why: &Unpriced) {
        match why {
            Unpriced::Gated => self.gated = true,
            Unpriced::Refused(Refusal::NotHeld(key)) => {
                if !self.missing.contains(key) {
                    let _ = self.missing.push(*key);
                }
                if self.wanted.len() < WANTED_MOST && !self.wanted.contains(key) {
                    self.wanted.push(*key);
                }
            }
            Unpriced::Refused(_) => {}
        }
    }

    /// Notes a pool behind the gate, once, [`GATED_MOST`] at most.
    pub(super) fn gated(&mut self, pool: PoolId) {
        if self.behind.len() < GATED_MOST && !self.behind.contains(&pool) {
            self.behind.push(pool);
        }
    }

    /// **The pools of the pair that did not price**, in the pair's fixed
    /// order, at most as many as an answer lists.
    pub(super) fn listed(&mut self) -> Fixed<PoolRefusal, 16> {
        self.refused.sort_unstable_by_key(|(place, ..)| *place);
        let mut listed = Fixed::new();
        for (_, _, refusal) in &self.refused {
            if listed.push(refusal.clone()).is_err() {
                break;
            }
        }
        listed
    }
}

/// Whether a pool that refused `amount` of `input` for depth buys no atom
/// with it: its spot answer and bound are an atom at most, or it has
/// nothing to trade that way at any amount.
fn buys_nothing<M: Market>(
    p: &mut Pricer<'_, M>,
    pool: PoolId,
    from: MintId,
    input: Address,
    amount: u64,
) -> bool {
    match p.spot(pool, from, input, amount, amount) {
        Some(Ok((answer, bound))) => answer.saturating_add(bound) <= 1,
        Some(Err(Refusal::NoDepth)) => true,
        Some(Err(_)) | None => false,
    }
}

/// **What the pool holds of `mint`**: the most any token account of that
/// mint among those its quotes read holds. On the path of an answer that
/// serves nothing only.
fn holds<M: Market>(m: &M, pool: PoolId, input: &Address, mint: &Address) -> u64 {
    let Some(pin) = m.pool(pool) else {
        return 0;
    };
    let held = pin.held();
    held.pool
        .reads(input, Walk::WIDEST, held.accounts)
        .iter()
        .filter_map(|key| token_account::read(held.accounts, key).ok())
        .filter(|account| account.mint == *mint)
        .map(|account| account.amount)
        .max()
        .unwrap_or(0)
}

/// What the search knows when nothing priced, to say why.
pub(super) struct Nothing<'a> {
    pub(super) input: (MintId, Address),
    pub(super) output: (MintId, Address),
    pub(super) amount: u64,
    pub(super) seen: &'a Seen,
}

/// **Why nothing was served where no route priced**: the rows of the
/// table of the [module](self) after those of routes priced, in their
/// order.
pub(super) fn nothing<M: Market>(p: &mut Pricer<'_, M>, what: Nothing<'_>) -> NoAnswer {
    let Nothing {
        input,
        output,
        amount,
        seen,
    } = what;
    if seen.pair_pools > 0 && seen.pair.is_empty() {
        return NoAnswer::FilteredOut;
    }
    if seen.gated {
        return NoAnswer::Gated;
    }
    if !seen.missing.is_empty() {
        return NoAnswer::Fetching(Fetching {
            accounts: seen.missing,
            discovering: false,
        });
    }
    let all_for_depth = !seen.first.is_empty() && !seen.first_other;
    if all_for_depth
        && seen
            .first
            .iter()
            .all(|pool| buys_nothing(p, *pool, input.0, input.1, amount))
    {
        return NoAnswer::NothingToSell {
            pools_of_pair: !seen.pair.is_empty(),
        };
    }
    let complete = |key: &Address| p.m.looked(key) == Looked::Complete;
    if !complete(&input.1) || !complete(&output.1) {
        return NoAnswer::Fetching(Fetching {
            accounts: Fixed::new(),
            discovering: true,
        });
    }
    if let Some((_, _, first)) = seen.refused.iter().min_by_key(|(place, ..)| *place) {
        let depth = |why: &Unpriced| matches!(why, Unpriced::Refused(Refusal::NoDepth));
        if seen
            .refused
            .iter()
            .all(|(_, _, refusal)| depth(&refusal.why))
        {
            return dust(p.m, &seen.pair, input, output)
                .map_or(NoAnswer::NoDepth, NoAnswer::LowLiquidity);
        }
        return NoAnswer::Refused(first.clone());
    }
    NoAnswer::NoRoute
}

/// **The pair's pools as dust**: where an end is a hub and every pool of
/// the pair the ask allows is priced on its vaults and holds under
/// [`DUST`] of that hub, the one that holds most, and how much.
pub(super) fn dust<M: Market>(
    m: &M,
    pair: &[PoolId],
    input: (MintId, Address),
    output: (MintId, Address),
) -> Option<Dust> {
    let hubs = m.hubs();
    let (coin, hub) = if hubs.contains(&output.0) {
        (input.1, output.1)
    } else if hubs.contains(&input.0) {
        (output.1, input.1)
    } else {
        return None;
    };
    let mut deepest: Option<Dust> = None;
    for &pool in pair {
        let pin = m.pool(pool)?;
        let held = pin.held();
        if held.pool.info().kind != Kind::Vaults {
            return None;
        }
        let amount = holds(m, pool, &coin, &hub);
        if amount >= DUST {
            return None;
        }
        if deepest.is_none_or(|d| amount > d.hub_amount) {
            deepest = Some(Dust {
                pool: held.key,
                venue: held.venue,
                hub_mint: hub,
                hub_amount: amount,
            });
        }
    }
    deepest
}

#[cfg(test)]
mod tests {
    use dad_testkit::curve::CurveState;
    use dad_token::address::CLOCK_SYSVAR;

    use super::super::quote::kit::{self, ask, mint, pools, Kit};
    use super::*;
    use crate::market::Status;

    const E12: u64 = 1_000_000_000_000;

    /// **A pool of the pair that did not price is listed**, with
    /// why, beside the route served: one missing an account, one behind
    /// the gate, in the pair's fixed order.
    #[test]
    fn every_pool_of_the_pair_that_did_not_price_is_listed_with_why() {
        let [s, ..] = kit::hubs();
        let c = mint("c");
        let mut kit = Kit::default();
        let pools_made: Vec<Address> = (0..3).map(|_| kit.pool(c, s, [E12, E12], 30)).collect();
        let mut market = kit.market();
        let lost = mint("an account not held");
        market.set_status(kit::pool_id(&market, pools_made[1]), Status::Missing(lost));
        market.set_status(kit::pool_id(&market, pools_made[2]), Status::Gated);
        let answer = kit::quote(&market, &ask(c, s, 1_000_000, 1)).unwrap();
        assert_eq!(pools(&answer), [pools_made[0]]);
        let listed: Vec<(Address, Unpriced)> = answer
            .refusals
            .iter()
            .map(|refusal| (refusal.pool, refusal.why.clone()))
            .collect();
        // The pair's fixed order is the order of the pools' texts.
        let mut want = vec![
            (pools_made[1], Unpriced::Refused(Refusal::NotHeld(lost))),
            (pools_made[2], Unpriced::Gated),
        ];
        want.sort_by_key(|(pool, _)| pool.to_string());
        assert_eq!(listed, want);
        assert!(answer.refusals.iter().all(|r| r.venue == kit::VAULTS));

        // Twenty pools, nineteen behind the gate: the first sixteen of them
        // in the pair's order are listed, in that order.
        let mut kit = Kit::default();
        let made: Vec<Address> = (0..20).map(|_| kit.pool(c, s, [E12, E12], 30)).collect();
        let mut market = kit.market();
        for &pool in &made[1..] {
            market.set_status(kit::pool_id(&market, pool), Status::Gated);
        }
        let answer = kit::quote(&market, &ask(c, s, 1_000_000, 1)).unwrap();
        let mut gated: Vec<Address> = made[1..].to_vec();
        gated.sort_by_key(Address::to_string);
        let listed: Vec<Address> = answer.refusals.iter().map(|r| r.pool).collect();
        assert_eq!(listed, gated[..16]);
    }

    /// **An account not on chain is no account to read**: a pair with no
    /// pool, whose only way goes through a hub pool one of whose accounts
    /// is not on chain, has no route; a pair whose only pool lacks such an
    /// account is that pool's refusal, `absent`. Neither is `fetching`,
    /// which a client would ask again for ever; an account not held is.
    ///
    /// Red (an absent account said as one not held): both `fetching`.
    #[test]
    fn an_account_not_on_chain_is_a_refusal_never_fetching() {
        let [s, u, ..] = kit::hubs();
        let (c, d) = (mint("c"), mint("d"));
        let gone = mint("an account not on chain");
        let mut kit = Kit::default();
        kit.pool(c, u, [E12, E12], 30);
        let hub = kit.pool(u, s, [E12, E12], 30);
        let own = kit.pool(d, s, [E12, E12], 30);
        let mut market = kit.market();
        market.set_status(kit::pool_id(&market, hub), Status::Absent(gone));
        market.set_status(kit::pool_id(&market, own), Status::Absent(gone));
        assert_eq!(
            kit::quote(&market, &ask(c, s, 1_000_000, 2)),
            Err(NoAnswer::NoRoute)
        );
        let refused = kit::quote(&market, &ask(d, s, 1_000_000, 2)).unwrap_err();
        let NoAnswer::Refused(pool) = &refused else {
            panic!("{refused:?}");
        };
        assert_eq!(pool.pool, own);
        assert_eq!(pool.why, Unpriced::Refused(Refusal::Absent(gone)));
        // Not held, the same pool is being read.
        market.set_status(kit::pool_id(&market, own), Status::Missing(gone));
        let NoAnswer::Fetching(fetching) =
            kit::quote(&market, &ask(d, s, 1_000_000, 2)).unwrap_err()
        else {
            panic!("fetching");
        };
        assert_eq!(&fetching.accounts[..], &[gone]);
    }

    /// **Every account not held is kept for a caller that reads them all**:
    /// twelve pools of the pair, each missing an account of its own. The
    /// answer names the first eight (`Fetching`), the search's buffers all
    /// twelve once each (`Scratch::wanted`), so that the cold path reads
    /// them in one call rather than eight a call.
    ///
    /// Red (only the answer's eight): a third call for the last four.
    #[test]
    fn every_account_not_held_is_kept_beside_the_first_eight() {
        let [s, ..] = kit::hubs();
        let c = mint("c");
        let mut kit = Kit::default();
        let made: Vec<Address> = (0..12).map(|_| kit.pool(c, s, [E12, E12], 30)).collect();
        let mut market = kit.market();
        let lost: Vec<Address> = (0..12).map(|i| mint(&format!("not held {i}"))).collect();
        for (pool, key) in made.iter().zip(&lost) {
            market.set_status(kit::pool_id(&market, *pool), Status::Missing(*key));
        }
        let mut scratch = crate::route::Scratch::new();
        let answer = kit::quote_in(&market, &ask(c, s, 1_000_000, 1), &mut scratch);
        let Err(NoAnswer::Fetching(fetching)) = answer else {
            panic!("{answer:?}");
        };
        assert_eq!(fetching.accounts.len(), 8);
        let mut wanted = scratch.wanted().to_vec();
        assert_eq!(&wanted[..8], &fetching.accounts[..]);
        wanted.sort_by_key(Address::to_string);
        let mut all = lost;
        all.sort_by_key(Address::to_string);
        assert_eq!(wanted, all);
    }

    /// **A pool behind the gate is `reread_gate`, and no clock
    /// its own word**: the clock's account is being read.
    #[test]
    fn a_pool_behind_the_gate_and_a_missing_clock_are_two_answers() {
        let [s, ..] = kit::hubs();
        let c = mint("c");
        let mut kit = Kit::default();
        let pool = kit.pool(c, s, [E12, E12], 30);
        let mut market = kit.market();
        market.set_status(kit::pool_id(&market, pool), Status::Gated);
        let asked = ask(c, s, 1_000_000, 2);
        let gated = kit::quote(&market, &asked).unwrap_err();
        assert_eq!(gated, NoAnswer::Gated);
        assert_eq!(gated.label(), "reread_gate");
        market.set_clock(None);
        let clockless = kit::quote(&market, &asked).unwrap_err();
        let NoAnswer::Fetching(fetching) = &clockless else {
            panic!("{clockless:?}");
        };
        assert_eq!(&fetching.accounts[..], &[CLOCK_SYSVAR]);
        assert!(!fetching.discovering);
        assert_eq!(clockless.label(), "fetching");
    }

    /// A curve of `coin` with `real_base` left to sell and some SOL taken.
    fn nearly_complete(real_base: u64) -> CurveState {
        CurveState {
            virtual_base: 200_000_000_000_000,
            virtual_quote: 125_000_000_000,
            real_base,
            real_quote: 10_000_000_000,
            fee_bps: 100,
            complete: false,
        }
    }

    /// **A curve near its end is ranked by what it fills**, not
    /// by what its price says the amount is worth. A buy past what it has
    /// left is refused by the curve, which its price ranks first: the pool
    /// that fills it is served, the curve listed. A buy it fills is
    /// served from it.
    #[test]
    fn a_curve_near_its_end_is_ranked_by_what_it_fills() {
        let [s, ..] = kit::hubs();
        let coin = mint("k");
        let mut kit = Kit::default();
        let curve = kit.curve(coin, nearly_complete(E12));
        let pool = kit.pool(coin, s, [1_000 * E12, E12], 30);
        let market = kit.market();
        let big = kit::quote(&market, &ask(s, coin, 1_000_000_000, 1)).unwrap();
        assert_eq!(pools(&big), [pool]);
        assert_eq!(big.refusals.len(), 1);
        assert_eq!(big.refusals[0].pool, curve);
        assert_eq!(big.refusals[0].why, Unpriced::Refused(Refusal::NoDepth));
        let small = kit::quote(&market, &ask(s, coin, 100_000_000, 1)).unwrap();
        assert_eq!(pools(&small), [curve]);
    }

    /// **An amount that buys nothing keeps its words**: a sale
    /// to a curve nobody bought from yet, and an atom into a pool that
    /// pays under one, where the pair has a pool (`no_depth` beside
    /// `nothing_to_sell`) and where it has none (`no_route`).
    #[test]
    fn an_amount_that_buys_nothing_is_nothing_to_sell() {
        let [s, u, ..] = kit::hubs();
        let (coin, other) = (mint("k"), mint("k2"));
        let mut kit = Kit::default();
        kit.curve(coin, CurveState::LAUNCH);
        kit.pool(other, u, [E12, E12], 30);
        kit.pool(u, s, [10 * E12, 10 * E12], 30);
        let market = Kit::market(&kit);
        assert_eq!(
            kit::quote(&market, &ask(coin, s, 1_000_000, 2)),
            Err(NoAnswer::NothingToSell {
                pools_of_pair: true
            })
        );
        assert_eq!(
            kit::quote(&market, &ask(other, s, 1, 2)),
            Err(NoAnswer::NothingToSell {
                pools_of_pair: false
            })
        );
        // An amount it fills is served.
        assert!(kit::quote(&market, &ask(other, s, 1_000_000, 2)).is_ok());

        // A coin whose amount buys something on one pool and nothing on
        // another, with no way on to the output: no route, not nothing to
        // sell.
        let [_, u, t, ..] = kit::hubs();
        let lone = mint("k3");
        let mut kit = Kit::default();
        kit.pool(lone, u, [E12, E12], 30);
        kit.pool(lone, t, [E12, 1], 30);
        kit.pool(mint("elsewhere"), s, [E12, E12], 30);
        let market = kit.market();
        assert_eq!(
            kit::quote(&market, &ask(lone, s, 1_000, 2)),
            Err(NoAnswer::NoRoute)
        );
    }

    /// **A tiny pool serves what it fills, and says how little
    /// it holds where it fills nothing the guard lets pass**: no floor
    /// before pricing.
    #[test]
    fn a_tiny_pool_serves_a_size_it_fills_and_says_how_little_it_holds() {
        let [s, ..] = kit::hubs();
        let c = mint("c");
        let mut kit = Kit::default();
        let tiny = kit.pool(c, s, [1_000_000_000, 5_000_000], 30);
        let market = kit.market();
        let small = kit::quote(&market, &ask(c, s, 10_000, 2)).unwrap();
        assert_eq!(pools(&small), [tiny]);
        assert_eq!(
            kit::quote(&market, &ask(c, s, 10_000_000_000, 2)),
            Err(NoAnswer::LowLiquidity(Dust {
                pool: tiny,
                venue: kit::VAULTS,
                hub_mint: s,
                hub_amount: 5_000_000,
            }))
        );
        // Not dust: the guard's own word.
        let mut kit = Kit::default();
        kit.pool(c, s, [1_000_000_000, DUST], 30);
        let market = kit.market();
        assert!(matches!(
            kit::quote(&market, &ask(c, s, 10_000_000_000, 2)),
            Err(NoAnswer::Declined(crate::guard::Declined::Impact { .. }, _))
        ));
    }
}
