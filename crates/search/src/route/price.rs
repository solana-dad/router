//! **One pricing**: a pool priced by its own module, on the state the
//! market pins, with the walk of the route it is a step of.
//!
//! A search prices with [`Pool::quote`](dad_venue::Pool::quote) and nothing
//! else: what it ranks is what the program pays, and the amount a route is
//! ranked at is the amount it is answered and built with. The walk is the
//! route's ([`walk`]): a pool that walks arrays is priced in a route of two
//! steps on the arrays the leg of such a route names, never on those of a
//! leg alone, so the search and the build price one leg alike.
//!
//! Every price is kept for the ask by its pool, its input, its amount and
//! its walk ([`Prices`]): a pool asked the same twice is priced once, and
//! counted once ([`super::work`]).
//!
//! **What an ask's prices are kept in** ([`Kept`]): a search of a busy
//! pair keeps a thousand prices and reads each again about once. A price
//! is kept as what a search compares ([`Priced`]); what a step says of it
//! besides ([`Paid`]) lies in a list beside, read for the routes held to
//! the guard.

use dad_venue::{Address, Clock, Mode, Query, Refusal, Walk};

use super::ahead::{Role, Told};
use super::gate;
use super::kept::{grow_by_a_quarter, mix, Kept, Mixed};
use super::work::Work;
use super::Unpriced;
use crate::market::{Market, MintId, Pinned, PoolId, VenueIx};

/// The arrays a leg names where it is the whole route: as many as fit the
/// keys of a transaction of one swap.
pub const ONE_STEP_WALK: Walk = Walk(20);

/// The arrays each leg names in a route of two steps or more, which share
/// the transaction's keys.
pub const ROUTE_WALK: Walk = Walk(12);

/// **The walk of every leg of a route of `steps` steps**: twenty arrays
/// for a leg alone, twelve each in a longer route. A venue names no more
/// than its own leg holds, whatever it is asked.
pub const fn walk(steps: usize) -> Walk {
    if steps <= 1 {
        ONE_STEP_WALK
    } else {
        ROUTE_WALK
    }
}

/// **A pool priced**: what it pays for the amount, and where the rest of
/// the answer lies ([`Prices::paid`]). What a search hands around, sorts
/// and copies into its routes: a leg prices a hundred pools, and a route
/// is served of a few.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Priced {
    pub(super) pool: PoolId,
    /// The pool's place in the fixed order.
    pub(super) order: u32,
    pub(super) out: u64,
    /// The number of its [`Paid`].
    pub(super) at: u32,
}

/// **What a step says of a price beside its amounts**: what the venue
/// kept, and what the step names of the pool, of the state it was priced
/// on. Written once, when the pool is priced; read for a leg's next input
/// and for the routes held to the guard.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Paid {
    /// The mint it pays.
    pub(super) output: Address,
    /// The pool's address, its venue and the slot of the state it was
    /// priced on.
    pub(super) key: Address,
    pub(super) fee_mint: Address,
    pub(super) fee_amount: u64,
    pub(super) state_slot: u64,
    /// The mint it was priced from.
    pub(super) from: MintId,
    pub(super) walk_steps: Option<u16>,
    pub(super) venue: VenueIx,
}

/// **Why a pool did not price**, by its number ([`Prices::why`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Refused(u32);

/// A price as it is kept: what it pays and the number of its [`Paid`], or
/// the number of its refusal.
#[derive(Debug, Clone, Copy)]
enum Found {
    Paid { at: u32, order: u32, out: u64 },
    Refused(Refused),
}

impl Found {
    fn answer(self, pool: PoolId) -> Result<Priced, Refused> {
        match self {
            Found::Paid { at, order, out } => Ok(Priced {
                pool,
                order,
                out,
                at,
            }),
            Found::Refused(why) => Err(why),
        }
    }
}

/// What a price is kept by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Key {
    pub(super) pool: PoolId,
    pub(super) input: MintId,
    pub(super) amount: u64,
    pub(super) walk: u8,
}

impl Mixed for Key {
    fn mixed(&self) -> u64 {
        let who = (u64::from(self.pool.0) << 32) | u64::from(self.input.0);
        mix(who ^ (u64::from(self.walk) << 56), self.amount)
    }
}

/// The walk of the key a refusal at every amount is kept by
/// ([`Pricer::ceiling`]). Every ceiling is kept by the walk 0, so no amount
/// asked, zero among them, meets it.
const REFUSED: u8 = u8::MAX;

/// **The prices of one ask**, kept by pool, input, amount and walk, and the
/// spot answers by pool, input and amount. Cleared for each ask, never
/// freed: once it has grown, keeping a price allocates nothing.
#[derive(Debug, Default)]
pub(super) struct Prices {
    quotes: Kept<Key, Found>,
    paid: Vec<Paid>,
    refused: Vec<Unpriced>,
    spots: Kept<Key, Result<u64, Refusal>>,
    /// What a pool can pay at most for an amount ([`Pricer::ceiling`]):
    /// none where it has no spot answer.
    ceilings: Kept<Key, Option<u64>>,
    /// Whether a ceiling read met an account the market does not hold:
    /// the pool may pay more once it is read, and a quote of it says so.
    unheld: bool,
}

impl Prices {
    pub(super) fn clear(&mut self) {
        self.quotes.clear();
        self.paid.clear();
        self.refused.clear();
        self.spots.clear();
        self.ceilings.clear();
        self.unheld = false;
    }

    /// **Whether a ceiling read met an account not held** since the ask
    /// began ([`Pricer::ceiling`]): what a look that bounds routes by their
    /// ceilings cannot bound.
    pub(super) fn met_unheld(&self) -> bool {
        self.unheld
    }

    /// The bytes the lists and their tables hold, at their capacities.
    pub(super) fn held(&self) -> usize {
        self.quotes.held()
            + self.paid.capacity() * size_of::<Paid>()
            + self.refused.capacity() * size_of::<Unpriced>()
            + self.spots.held()
            + self.ceilings.held()
    }

    /// **Whether two prices are of one account**: one pool, or two pairs of
    /// an account that trades more than one, where a swap on either moves
    /// the other.
    pub(super) fn one_account(&self, a: &Priced, b: &Priced) -> bool {
        a.pool == b.pool || (a.order == b.order && self.paid(a).key == self.paid(b).key)
    }

    /// What a step says of a price.
    pub(super) fn paid(&self, priced: &Priced) -> &Paid {
        &self.paid[priced.at as usize]
    }

    /// Why a pool did not price.
    pub(super) fn why(&self, refused: Refused) -> &Unpriced {
        &self.refused[refused.0 as usize]
    }

    /// `paid` put in the list: its number.
    pub(super) fn say(&mut self, paid: Paid) -> u32 {
        let at = self.paid.len() as u32;
        grow_by_a_quarter(&mut self.paid);
        self.paid.push(paid);
        at
    }

    /// `why` put in the list: its number.
    pub(super) fn refuse(&mut self, why: Unpriced) -> Refused {
        let at = Refused(self.refused.len() as u32);
        grow_by_a_quarter(&mut self.refused);
        self.refused.push(why);
        at
    }
}

/// **Where a price is asked**: the market, its clock, the ask's prices and
/// its work.
pub(super) struct Pricer<'p, M: Market> {
    pub(super) m: &'p M,
    pub(super) clock: &'p Clock,
    pub(super) prices: &'p mut Prices,
    pub(super) work: &'p mut Work,
    /// Whether the cap holds ([`super::work`]).
    pub(super) capped: bool,
    /// Whether the ask is run ahead of, or this runs ahead of one
    /// ([`super::ahead`]).
    pub(super) role: Role<'p>,
}

impl<'p, M: Market> Pricer<'p, M> {
    /// One unit of work: counted where the cap does not hold, taken where
    /// it does.
    fn spend(&mut self) -> bool {
        if self.capped {
            self.work.take()
        } else {
            self.work.spend();
            true
        }
    }

    /// **What `amount` of `input` (the mint `from`) pays on `pool`**,
    /// exact in, on the arrays `walk` names: priced once an ask. `None`
    /// where the work is spent and the pool was not priced.
    pub(super) fn quote(
        &mut self,
        pool: PoolId,
        from: MintId,
        input: Address,
        amount: u64,
        walk: Walk,
    ) -> Option<Result<Priced, Refused>> {
        self.quote_on(pool, from, input, amount, walk, None)
    }

    /// [`Pricer::quote`], on the state `pin` holds, where it holds one.
    pub(super) fn quote_on(
        &mut self,
        pool: PoolId,
        from: MintId,
        input: Address,
        amount: u64,
        walk: Walk,
        pin: Option<&M::Pin<'p>>,
    ) -> Option<Result<Priced, Refused>> {
        let key = Key {
            pool,
            input: from,
            amount,
            walk: walk.0,
        };
        let free = match self.prices.quotes.look(&key) {
            Ok(known) => return Some(known.answer(pool)),
            Err(free) => free,
        };
        let found = match self.quoted(&key, input, pin)? {
            Ok((paid, order, out)) => Found::Paid {
                at: self.prices.say(paid),
                order,
                out,
            },
            Err(why) => Found::Refused(self.prices.refuse(why)),
        };
        self.prices.quotes.put(free, key, found);
        Some(found.answer(pool))
    }

    /// [`Pricer::quote`] of a price the ask does not hold: what it says,
    /// the pool's place in the fixed order, and the amount. One told by a
    /// run ahead is spent as one made, and is what would be made; a helper
    /// tells what it makes, and makes none where it is left behind.
    fn quoted(&mut self, key: &Key, input: Address, pin: Option<&M::Pin<'p>>) -> Option<Told> {
        if let Some(told) = self.role.take(key, &input) {
            return self.spend().then_some(told);
        }
        if self.role.left() {
            return None;
        }
        let own = match pin {
            Some(_) => None,
            None => self.m.pool(key.pool),
        };
        let Some(held) = pin.or(own.as_ref()).map(Pinned::held) else {
            return Some(Err(Unpriced::Refused(Refusal::Degenerate(
                "the market no longer holds the pool",
            ))));
        };
        if let Err(why) = gate::admits(held.status) {
            return Some(Err(why));
        }
        if !self.spend() {
            return None;
        }
        let quoted = held.pool.quote(&Query {
            accounts: held.accounts,
            clock: self.clock,
            input,
            amount: key.amount,
            mode: Mode::ExactIn,
            walk: Walk(key.walk),
        });
        let quoted = match quoted {
            Ok(quoted) => quoted,
            Err(refusal) => {
                let told = Err(Unpriced::Refused(refusal));
                self.role.tell(key, &input, &told);
                return Some(told);
            }
        };
        let Some(output) = held.pool.pair().other(&input).map(|side| side.mint) else {
            return Some(Err(Unpriced::Refused(Refusal::NotThePool)));
        };
        let paid = Paid {
            output,
            key: held.key,
            fee_mint: quoted.fee_mint,
            fee_amount: quoted.fee_amount,
            state_slot: held.state_slot,
            from: key.input,
            walk_steps: quoted.walk_steps,
            venue: held.venue,
        };
        let told = Ok((paid, held.order, quoted.amount));
        self.role.tell(key, &input, &told);
        Some(told)
    }

    /// Whether the price of `pool` seems to be told by a run ahead.
    pub(super) fn seems(&self, pool: PoolId, from: MintId, amount: u64, walk: Walk) -> bool {
        self.role.seems(&Key {
            pool,
            input: from,
            amount,
            walk: walk.0,
        })
    }

    /// **What `amount` of `input` is worth on `pool` at its spot rate**,
    /// with the most a swap of `bound_at` is paid over it
    /// ([`Pool::small_trade_bound`](dad_venue::Pool::small_trade_bound)):
    /// the answer read once an ask, and the bound of the state it is
    /// read of where it is read. `None` where the work is spent.
    pub(super) fn spot(
        &mut self,
        pool: PoolId,
        from: MintId,
        input: Address,
        amount: u64,
        bound_at: u64,
    ) -> Option<Result<(u64, u64), Refusal>> {
        self.spot_bound(pool, from, input, amount, bound_at, |_| true)
    }

    /// Like `spot`, but reads the small-trade bound only when `needs_bound`
    /// says it can matter to this check.
    pub(super) fn spot_bound(
        &mut self,
        pool: PoolId,
        from: MintId,
        input: Address,
        amount: u64,
        bound_at: u64,
        needs_bound: impl Fn(u64) -> bool,
    ) -> Option<Result<(u64, u64), Refusal>> {
        let with_bound = |worth| needs_bound(worth).then_some(bound_at);
        let (answer, bound) = self.spot_of(pool, from, input, amount, Mode::ExactIn, with_bound)?;
        Some(answer.map(|worth| {
            let bound = bound.unwrap_or_else(|| {
                if needs_bound(worth) {
                    self.bound(pool, input, bound_at)
                } else {
                    0
                }
            });
            (worth, bound)
        }))
    }

    /// **The spot answer of `pool` for `amount`**, exact in (what it is
    /// worth) or exact out (what it costs), read once an ask.
    pub(super) fn at_spot(
        &mut self,
        pool: PoolId,
        from: MintId,
        input: Address,
        amount: u64,
        mode: Mode,
    ) -> Option<Result<u64, Refusal>> {
        let (answer, _) = self.spot_of(pool, from, input, amount, mode, |_| None)?;
        Some(answer)
    }

    /// [`Pricer::at_spot`], and where the answer is read now and not from
    /// the ask's, the bound of a swap of `bound_at` on the same state.
    fn spot_of(
        &mut self,
        pool: PoolId,
        from: MintId,
        input: Address,
        amount: u64,
        mode: Mode,
        bound_at: impl FnOnce(u64) -> Option<u64>,
    ) -> Option<(Result<u64, Refusal>, Option<u64>)> {
        let key = Key {
            pool,
            input: from,
            amount,
            // The two modes kept apart: no walk is asked of a spot answer.
            walk: u8::from(mode == Mode::ExactOut),
        };
        let free = match self.prices.spots.look(&key) {
            Ok(known) => return Some((known.clone(), None)),
            Err(free) => free,
        };
        let Some(pin) = self.m.pool(pool) else {
            return Some((
                Err(Refusal::Degenerate("the market no longer holds the pool")),
                None,
            ));
        };
        let held = pin.held();
        if !self.spend() {
            return None;
        }
        let query = |amount| Query {
            accounts: held.accounts,
            clock: self.clock,
            input,
            amount,
            mode,
            walk: Walk::WIDEST,
        };
        let answer = held.pool.at_spot(&query(amount));
        let bound = answer
            .as_ref()
            .ok()
            .copied()
            .and_then(bound_at)
            .map(|bound_at| held.pool.small_trade_bound(&query(bound_at)));
        self.prices.spots.put(free, key, answer.clone());
        Some((answer, bound))
    }

    /// **The most `pool` can pay for `amount` of `input`** (the mint
    /// `from`), exact in: its spot answer and its small-trade bound, which
    /// no quote of the amount beats ([`Pool::at_spot`](dad_venue::Pool::at_spot)).
    /// Read once an ask, and, as it prices nothing, not counted as work: a
    /// bound that says which routes are worth pricing ([`super::every`]).
    /// `None` where the pool has no spot answer; where the market keeps
    /// ladders, `u64::MAX` where it misses an account a request reads
    /// (`NotHeld`): it may pay once that is read, and nothing bounds it
    /// till then. A mint of the pool missing: `None`, as no quote of the
    /// pool prices till the mint is read, which the index asks for.
    ///
    /// **A pool that refuses is asked once an ask.** At one clock and state
    /// it answers every amount but zero or none of them
    /// ([`Pool::at_spot`](dad_venue::Pool::at_spot) never refuses for the
    /// amount; `dad_venue::check::spot` holds each module to it): one
    /// refusal is kept for every amount.
    pub(super) fn ceiling(
        &mut self,
        pool: PoolId,
        from: MintId,
        input: Address,
        amount: u64,
    ) -> Option<u64> {
        let key = Key {
            pool,
            input: from,
            amount,
            walk: 0,
        };
        let free = match self.prices.ceilings.look(&key) {
            Ok(known) => return *known,
            Err(free) => free,
        };
        let every = Key {
            amount: 0,
            walk: REFUSED,
            ..key
        };
        if self.prices.ceilings.look(&every).is_ok() {
            return None;
        }
        let mut refused = false;
        let ceiling = self.m.pool(pool).and_then(|pin| {
            let held = pin.held();
            let query = Query {
                accounts: held.accounts,
                clock: self.clock,
                input,
                amount,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            };
            let worth = match held.pool.at_spot(&query) {
                Ok(worth) => worth,
                Err(Refusal::NotHeld(key)) => {
                    self.prices.unheld = true;
                    // A mint of the pool, which every quote of it reads: no
                    // quote prices it till that is read.
                    let mint = key == input
                        || held
                            .pool
                            .pair()
                            .other(&input)
                            .is_some_and(|side| side.mint == key);
                    return (!mint && self.m.keeps_ladders()).then_some(u64::MAX);
                }
                Err(_) => {
                    // Zero is refused by a pool that answers the rest.
                    refused = amount > 0;
                    return None;
                }
            };
            Some(worth.saturating_add(held.pool.small_trade_bound(&query)))
        });
        if refused {
            if let Err(free) = self.prices.ceilings.look(&every) {
                self.prices.ceilings.put(free, every, None);
            }
            return None;
        }
        self.prices.ceilings.put(free, key, ceiling);
        ceiling
    }

    /// **The small-trade bound of `pool` for a swap of `amount` of
    /// `input`**: the most it is paid over its spot answer. It prices
    /// nothing and is not counted.
    pub(super) fn bound(&self, pool: PoolId, input: Address, amount: u64) -> u64 {
        self.m.pool(pool).map_or(0, |pin| {
            let held = pin.held();
            held.pool.small_trade_bound(&Query {
                accounts: held.accounts,
                clock: self.clock,
                input,
                amount,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            })
        })
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use dad_testkit::vaults::VaultsSpec;
    use dad_testkit::CLOCK;

    use super::super::quote::kit::{self, Kit};
    use super::*;

    /// Keys as a search makes them: few pools, inputs and walks, amounts
    /// near each other and far apart, many of them met again.
    fn keys(seed: u64, many: usize) -> Vec<Key> {
        let mut x = seed;
        let mut next = move || {
            x = x
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            x >> 33
        };
        (0..many)
            .map(|_| Key {
                pool: PoolId((next() % 97) as u32),
                input: MintId((next() % 5) as u32),
                amount: match next() % 4 {
                    0 => next() % 16,
                    1 => 10_000_000 + next() % 8,
                    2 => next() << (next() % 31),
                    _ => u64::MAX - next() % 4,
                },
                walk: [12, 20, 0, 1][(next() % 4) as usize],
            })
            .collect()
    }

    /// **What is kept by a key is what a map of the same keys holds**:
    /// every value found by its key, the last one kept where a key was
    /// kept twice, nothing for a key never kept; the same after the table
    /// grew, and nothing at all once it is cleared.
    #[test]
    fn a_value_is_found_by_the_key_it_was_kept_by_and_no_other() {
        for seed in 0..40 {
            let mut kept: Kept<Key, u64> = Kept::default();
            let mut model: HashMap<(u32, u32, u64, u8), u64> = HashMap::new();
            let as_model = |key: &Key| (key.pool.0, key.input.0, key.amount, key.walk);
            assert_eq!(kept.get(&keys(seed, 1)[0]), None, "an empty table");
            for (at, key) in keys(seed, 3_000).into_iter().enumerate() {
                let value = at as u64 ^ seed;
                assert_eq!(kept.get(&key), model.get(&as_model(&key)), "{key:?}");
                // Put where it was looked for, where nothing is kept by it.
                match kept.look(&key) {
                    Err(free) => kept.put(free, key, value),
                    Ok(_) => kept.insert(key, value),
                }
                model.insert(as_model(&key), value);
                assert_eq!(kept.get(&key), Some(&value));
            }
            assert_eq!(kept.list.len(), model.len());
            assert!(kept.places.len().is_power_of_two());
            assert!(kept.places.len() >= 2 * kept.list.len());
            for key in keys(seed, 3_000) {
                assert_eq!(kept.get(&key), model.get(&as_model(&key)), "{key:?}");
            }
            for key in keys(seed + 1_000, 500) {
                assert_eq!(kept.get(&key), model.get(&as_model(&key)), "{key:?}");
            }
            let held = kept.held();
            kept.clear();
            assert_eq!(kept.held(), held, "cleared, not freed");
            assert!(keys(seed, 3_000).iter().all(|key| kept.get(key).is_none()));
            assert!(kept.places.iter().all(|place| *place == 0));
        }
    }

    /// **Keys that differ in one number are kept apart, and found in few
    /// looks**: a pair's pools at one amount, the two inputs of a pool,
    /// its two walks, and one pool at hundreds of amounts, an atom apart
    /// and far apart, as the last leg of a busy coin is priced. No place
    /// of the table is looked at more than a handful of times for a key.
    #[test]
    fn keys_a_number_apart_are_found_in_a_few_looks() {
        let mut kept: Kept<Key, u32> = Kept::default();
        let mut all = Vec::new();
        for pool in 0..600u32 {
            for (input, amount, walk) in [
                (0, 10_000_000, 12),
                (1, 10_000_000, 12),
                (0, 10_000_001, 12),
                (0, 10_000_000, 20),
            ] {
                all.push(Key {
                    pool: PoolId(pool),
                    input: MintId(input),
                    amount,
                    walk,
                });
            }
        }
        for n in 0..300u64 {
            for amount in [20_000_000 + n, (n + 1) << 33] {
                all.push(Key {
                    pool: PoolId(7),
                    input: MintId(1),
                    amount,
                    walk: 12,
                });
            }
        }
        for (at, key) in all.iter().enumerate() {
            kept.insert(*key, at as u32);
        }
        let mask = kept.places.len() - 1;
        let mut most = 0;
        for (at, key) in all.iter().enumerate() {
            assert_eq!(kept.get(key), Some(&(at as u32)));
            let mut place = Kept::<Key, u32>::first(key, kept.places.len());
            let mut looks = 1;
            while kept.places[place] as usize != at + 1 {
                place = (place + 1) & mask;
                looks += 1;
            }
            most = most.max(looks);
        }
        assert!(most <= 12, "{most} looks for one key");
    }

    /// **A spot answer is kept by the amount and the mode**, and the bound
    /// said with it is of the amount it is asked for, on the first reading
    /// and on the kept one: a pool whose bound grows with the amount.
    #[test]
    fn a_spot_answer_is_kept_by_its_mode_and_its_bound_is_of_the_amount_asked() {
        let [s, u, ..] = kit::hubs();
        let mut kit = Kit::default();
        kit.vaults(VaultsSpec::new(kit::LIAR, s, u, [1 << 40, 1 << 39]));
        let market = kit.lying_market();
        let pool = kit::pool_id(&market, kit::LIAR);
        let from = market.mint(&s).unwrap();
        let asked = kit::ask(s, u, 1, 1);
        let (mut prices, mut work) = (Prices::default(), Work::new(&asked));
        let mut pricer = Pricer {
            m: &market,
            clock: &CLOCK,
            prices: &mut prices,
            work: &mut work,
            capped: false,
            role: Role::Alone,
        };
        let amount = 1_000_000;
        let bound = |pricer: &Pricer<'_, _>, at| pricer.bound(pool, s, at);
        let of_amount = bound(&pricer, amount);
        for at in [50 * amount, 70 * amount] {
            let (_, said) = pricer.spot(pool, from, s, amount, at).unwrap().unwrap();
            assert_eq!(said, bound(&pricer, at));
            assert_ne!(said, of_amount);
        }
        let mut at_spot = |mode| {
            pricer
                .at_spot(pool, from, s, amount, mode)
                .unwrap()
                .unwrap()
        };
        let worth = at_spot(Mode::ExactIn);
        let costs = at_spot(Mode::ExactOut);
        assert_ne!(worth, costs);
        assert_eq!(
            (worth, costs),
            (at_spot(Mode::ExactIn), at_spot(Mode::ExactOut))
        );
        assert_eq!(pricer.work.spent(), 2);
    }

    /// **A pool missing a mint of its own has no ceiling; one missing
    /// another account is not bounded**: where the market keeps ladders,
    /// a pool of a Token-2022 mint whose mint is not held (every quote of
    /// it reads the mint: status `Missing`, never priced) is read for its
    /// ceiling as `None`, and one whose vault is not held as `u64::MAX`.
    /// Red before: both `u64::MAX`.
    #[test]
    fn a_pool_missing_a_mint_of_its_own_has_no_ceiling() {
        use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
        let [s, ..] = kit::hubs();
        let coin = kit::mint("ceiling coin of 2022");
        let mut kit = Kit::default();
        let spec = VaultsSpec::new(kit::LIAR, s, coin, [1 << 40, 1 << 40])
            .programs(TOKEN_PROGRAM, TOKEN_2022_PROGRAM);
        let vault = spec.state.base_vault;
        kit.vaults(spec);
        let ceiling = |forget: Address| {
            let mut chain = kit.chain.clone();
            chain.forget(&forget);
            let mut market = kit.market_on(std::sync::Arc::new(chain));
            market.set_ladders(true);
            let pool = kit::pool_id(&market, kit::LIAR);
            let from = market.mint(&s).unwrap();
            let asked = kit::ask(s, coin, 1, 2);
            let (mut prices, mut work) = (Prices::default(), Work::new(&asked));
            let mut pricer = Pricer {
                m: &market,
                clock: &CLOCK,
                prices: &mut prices,
                work: &mut work,
                capped: false,
                role: Role::Alone,
            };
            pricer.ceiling(pool, from, s, 1_000_000)
        };
        assert_eq!(ceiling(coin), None, "its mint missing");
        assert_eq!(ceiling(vault), Some(u64::MAX), "its vault missing");
    }

    /// **A pool that refuses is asked for its ceiling once an ask, and an
    /// amount of zero refuses nothing but itself**: a leg that brings
    /// nothing asks for the ceiling of zero, which every pool refuses, and
    /// the pool answers the next amount as before.
    ///
    /// Red before: the refusing pool was asked at every amount.
    #[test]
    fn a_pool_that_refuses_is_asked_for_its_ceiling_once() {
        let [s, u, ..] = kit::hubs();
        let mut kit = Kit::default();
        let honest = kit.pool(s, u, [1 << 40, 1 << 40], 30);
        kit.vaults(VaultsSpec::new(kit::STALE, s, u, [1 << 40, 1 << 40]));
        let market = kit.lying_market();
        let [honest, stale] = [honest, kit::STALE].map(|key| kit::pool_id(&market, key));
        let from = market.mint(&s).unwrap();
        let asked = kit::ask(s, u, 1, 1);
        let (mut prices, mut work) = (Prices::default(), Work::new(&asked));
        let mut pricer = Pricer {
            m: &market,
            clock: &CLOCK,
            prices: &mut prices,
            work: &mut work,
            capped: false,
            role: Role::Alone,
        };
        kit::stale_asked();
        for amount in [1_000, 7, 0, 1 << 48, u64::MAX, 7] {
            assert_eq!(pricer.ceiling(stale, from, s, amount), None);
        }
        assert_eq!(kit::stale_asked(), 1);
        // Asked at zero first, a pool that answers is not taken as refusing.
        assert_eq!(pricer.ceiling(honest, from, s, 0), None);
        for amount in [1, 1_000_000, u64::MAX] {
            let ceiling = pricer.ceiling(honest, from, s, amount).unwrap();
            assert!(ceiling >= amount / 2, "{amount} {ceiling}");
        }
        assert_eq!(pricer.ceiling(honest, from, s, 0), None);
    }

    /// **The walk of a route**, pinned: twenty arrays alone, twelve in a
    /// route of more steps, the numbers a build names.
    #[test]
    fn a_leg_alone_walks_twenty_arrays_and_a_leg_of_a_route_twelve() {
        assert_eq!(walk(0), Walk(20));
        assert_eq!(walk(1), Walk(20));
        for steps in 2..=4 {
            assert_eq!(walk(steps), Walk(12), "{steps}");
        }
    }
}
