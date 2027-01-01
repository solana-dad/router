//! **What the index holds, in one order** ([`Census`]): every pool held,
//! by address, with its venue, what the index says of it, the slot of its
//! state, its mints, its depth on each side, what it pays for [`AMOUNT`]
//! atoms each way, and every account of its state with its slot and a
//! digest of its bytes, lamports and owner ([`fingerprint`]); and every
//! mint with its pools in the fixed order. Not the numbers given to pools and
//! mints, the epochs, the head, the clock or the neighbours: two indexes
//! of the same pools on the same accounts have one census however they
//! came to hold them. The [model](crate::model) makes one the same way.
//!
//! A busy mint's list is read back from where its pools are published:
//! the lists of the other mints and the pairs of busy mints. The census
//! is what a reader can see.
//!
//! What the index counted ([`Index::report`]): the reads of an account
//! outside a state's list, by venue, and what a write took to be seen.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

use dad_metrics::{Metric, Report};
use dad_search::market::{text_order, MintId, Status};
use dad_venue::{Accounts, Address, Clock, Held, Mode, Pool, Query, Refusal, Walk};

use crate::api::Index;
use crate::state::{Quiet, Read};

/// **The amount a census quotes each pool for**, each way, at the
/// widest walk: what makes a state's prices part of what two indexes
/// are compared on.
pub const AMOUNT: u64 = 1_000;

/// The clock a census quotes with where the store holds none: a census
/// compares two indexes, it prices for nobody.
pub(crate) const CLOCK: Clock = Clock {
    slot: 0,
    unix_timestamp: 0,
    epoch: 0,
};

/// **A digest of an account as held**: its owner, its lamports and its
/// bytes, a 64-bit FNV-1a; zero for an account not held or not on chain.
pub fn fingerprint(held: &Held) -> u64 {
    let Held::Present(account) = held else {
        return 0;
    };
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let lamports = account.lamports.to_le_bytes();
    for &b in account
        .owner
        .as_ref()
        .iter()
        .chain(&lamports)
        .chain(account.data.iter())
    {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// What `pool` pays for [`AMOUNT`] of its base, then of its quote, on
/// `accounts` at `clock`, exact in at the widest walk.
pub(crate) fn quotes(
    pool: &dyn Pool,
    accounts: &dyn Accounts,
    clock: &Clock,
) -> [Result<u64, Refusal>; 2] {
    let pair = pool.pair();
    [pair.base.mint, pair.quote.mint].map(|input| {
        pool.quote(&Query {
            accounts,
            clock,
            input,
            amount: AMOUNT,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        })
        .map(|quoted| quoted.amount)
    })
}

/// **One pool, as a census holds it.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PoolCensus {
    pub key: Address,
    /// Its venue's place in the registry.
    pub venue: u16,
    pub status: Status,
    pub state_slot: u64,
    pub mints: [Address; 2],
    /// What the vault its account names for each mint held when its state
    /// was published.
    pub depth: [u64; 2],
    /// What it pays for [`AMOUNT`] of its base, then of its quote.
    pub quotes: [Result<u64, Refusal>; 2],
    /// Every account of its state, by address, with its slot and its
    /// [`fingerprint`].
    pub reads: Vec<(Address, Read, u64)>,
}

/// **One mint, as a census holds it**: its pools in the fixed order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MintCensus {
    pub key: Address,
    pub pools: Vec<Address>,
}

/// **What an index holds**: every pool held, by address, with its
/// venue, what the index says of it, the slot of its state, its mints
/// and every account of its state; and every mint with its pools in the
/// fixed order. Not the numbers given to pools and mints, the epochs, the
/// head, the clock or the neighbours: two indexes of the same pools on
/// the same accounts have one census however they came to hold them. A
/// busy mint's list is read back from where its pools are published.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Census {
    /// The pools held, by address.
    pub pools: Vec<PoolCensus>,
    /// The mints with a pool in their list, by address.
    pub mints: Vec<MintCensus>,
}

impl Census {
    /// The pool at `key`.
    pub fn pool(&self, key: &Address) -> Option<&PoolCensus> {
        self.pools
            .binary_search_by(|p| p.key.cmp(key))
            .ok()
            .map(|at| &self.pools[at])
    }
}

/// **The pools the index numbers of one venue**: those with a published
/// state, and those asleep (forgotten, opened again when asked).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct VenuePools {
    pub awake: u64,
    pub asleep: u64,
}

impl Index {
    /// **The pools the index numbers, by venue**, in the registry's order:
    /// a load or two a place, nothing opened and nothing asked of the
    /// writer.
    pub fn pools_by_venue(&self) -> Vec<VenuePools> {
        let mut out = vec![VenuePools::default(); self.registry.venues().len()];
        for place in 0..self.pool_count.load(Ordering::Acquire) {
            let Some(cell) = self.pools.get(place) else {
                continue;
            };
            if let Some(state) = cell.load() {
                if let Some(n) = out.get_mut(usize::from(state.venue.0)) {
                    n.awake += 1;
                }
            } else if let Some(asleep) = cell.asleep.load() {
                if let Some(n) = out.get_mut(asleep.place) {
                    n.asleep += 1;
                }
            }
        }
        out
    }

    /// **How many of the pools it holds are behind the gate, of how many
    /// looked at**: those with a published state that would trade, `most`
    /// places at most, spread evenly over all of them. A status each,
    /// nothing opened, priced or asked of the writer.
    pub fn behind_the_gate(&self, most: u32) -> (u32, u32) {
        let count = self.pool_count.load(Ordering::Acquire);
        let step = count.div_ceil(most.max(1)).max(1) as usize;
        let (mut gated, mut looked) = (0, 0);
        for place in (0..count).step_by(step) {
            let Some(state) = self.pools.get(place).and_then(|cell| cell.load()) else {
                continue;
            };
            if let Status::Trades | Status::Narrowed = state.status {
                looked += 1;
                gated += u32::from(matches!(state.status(), Status::Gated));
            }
        }
        (gated, looked)
    }

    /// **What the index holds**, as a reader sees it ([`Census`]).
    pub fn census(&self) -> Census {
        // An ask, as a search is: the numbers it reads from the lists
        // name their pools to its end.
        let _reading = dad_search::market::Reading::new(self);
        let mut pools = Vec::new();
        let mut text: BTreeMap<Address, (u32, String)> = BTreeMap::new();
        let clock = self.clock.with(|clock| clock.copied()).unwrap_or(CLOCK);
        for at in 0..self.pool_count.load(Ordering::Acquire) {
            // A pool asleep as a reader opens it, the writer not asked.
            let Some(state) = self.held_at(at, None, false) else {
                continue;
            };
            let quiet = Quiet(&state);
            let mut reads: Vec<(Address, Read, u64)> = state
                .bound
                .iter()
                .map(|bound| {
                    let held = quiet.get(&bound.key);
                    (bound.key, bound.read(&self.reads), fingerprint(&held))
                })
                .collect();
            reads.sort_unstable_by_key(|r| r.0);
            text.insert(state.key, (state.order, state.text.to_string()));
            pools.push(PoolCensus {
                key: state.key,
                venue: state.venue.0,
                status: state.status().clone(),
                state_slot: state.state_slot.get(),
                mints: state.mints.map(|m| self.mint_key(m)),
                depth: state.depth,
                quotes: quotes(&*state.pool, &quiet, &clock),
                reads,
            });
        }
        pools.sort_unstable_by_key(|p| p.key);
        // Each mint's pools, from where they are published.
        let mut lists: BTreeMap<MintId, Vec<Address>> = BTreeMap::new();
        let mut busy = Vec::new();
        for at in 0..self.mint_count.load(Ordering::Acquire) {
            let mint = MintId(at);
            let Some(row) = self.mints.get(at) else {
                continue;
            };
            row.list.with(|list| {
                let Some(list) = list else { return };
                if list.busy {
                    busy.push(mint);
                    return;
                }
                for edge in list.edges.iter() {
                    if let Some(state) = self.state_or_wake(edge.pool, false) {
                        lists.entry(mint).or_default().push(state.key);
                        if self.is_busy(edge.other) {
                            lists.entry(edge.other).or_default().push(state.key);
                        }
                    }
                }
            });
        }
        self.pairs.with(|pairs| {
            for ((a, b), edges) in pairs.into_iter().flatten() {
                for edge in edges.iter() {
                    if let Some(state) = self.state_or_wake(edge.pool, false) {
                        lists.entry(*a).or_default().push(state.key);
                        lists.entry(*b).or_default().push(state.key);
                    }
                }
            }
        });
        let place = |key: &Address| {
            text.get(key)
                .map(|(o, t)| (*o, t.as_str()))
                .unwrap_or((0, ""))
        };
        let mut mints: Vec<MintCensus> = lists
            .into_iter()
            .map(|(mint, mut pools)| {
                if busy.contains(&mint) {
                    pools.sort_by(|a, b| text_order(place(a), place(b)));
                    pools.dedup();
                }
                MintCensus {
                    key: self.mint_key(mint),
                    pools,
                }
            })
            .collect();
        mints.sort_unstable_by_key(|m| m.key);
        Census { pools, mints }
    }

    /// Whether `mint` is busy, as its list says.
    pub(crate) fn is_busy(&self, mint: MintId) -> bool {
        self.mints
            .get(mint.0)
            .is_some_and(|row| row.list.with(|list| list.is_some_and(|list| list.busy)))
    }

    /// **Reports what the index counted** into `out`: the places of its
    /// pools, those spent and waiting to be given back, those past the
    /// store's units, and both bounds (`index_places`,
    /// `index_places_spent`, `index_places_past_units`,
    /// `index_places_bound`, `index_units_bound`); the asks that run, their
    /// era, and the slots the era has stood still while a spent place
    /// waits for one, a lower bound of that ask's age
    /// (`index_asks_running`, `index_asks_era`, `index_places_wait_slots`,
    /// [`Index::asks`]);
    /// `index_unbound_reads_total{venue}`, the reads of an account outside
    /// a state's list by the venue's pools; `index_write_to_quote_us`,
    /// what each pool's first write since its last publish took to be
    /// published, in microseconds; and `rank_missed_total`, the
    /// checks that found the pool of a ranked pair that pays most out of
    /// the rank a reader read, made by the ranker at its next pass, when
    /// the rank is as old as it gets ([`Index::rank_missed`]).
    pub fn report(&self, out: &mut dyn Report) {
        let asks = self.asks();
        let places = [
            (
                "index_places",
                "Places the index numbers pools at: the most pools held at once, and the spent places waiting.",
                u64::from(self.pool_count.load(Ordering::Relaxed)),
            ),
            (
                "index_places_spent",
                "Places of the pools whose lives are spent, waiting for the requests that began before to end: each counted in index.pools.",
                self.spent.load(Ordering::Relaxed),
            ),
            (
                "index_places_past_units",
                "Places past the store's units: their pools are never forgotten whole.",
                self.past_units.load(Ordering::Relaxed),
            ),
            (
                "index_places_bound",
                "The most places the index numbers pools at: past them a new pool is not held.",
                u64::from(crate::cell::PLACES),
            ),
            (
                "index_units_bound",
                "The store's units: a pool at a place past them is no unit of the store.",
                u64::from(dad_store::UNITS),
            ),
            (
                "index_asks_running",
                "Requests reading the index now, the ranker's pass among them: a spent place waits for those that began before it was spent.",
                asks.running,
            ),
            (
                "index_asks_era",
                "The era of the requests: it moves on, twice for a spent place to be given back, only once every request that began before its last move has ended.",
                asks.era,
            ),
            (
                "index_places_wait_slots",
                "Slots the era has stood still while a spent place waits for a request that began before its last move; 0 where none waits for one. A lower bound of how old that request is, not how long the place has waited. It grows without end for a request that never ends.",
                asks.waited_slots,
            ),
        ];
        for (name, help, value) in places {
            out.gauge(name, help, &[], i64::try_from(value).unwrap_or(i64::MAX));
        }
        self.rank_missed.series(
            out,
            "rank_missed_total",
            "Checks of a ranked pair that found the pool paying most out of the rank a quote read.",
            &[],
        );
        for (venue, count) in self.registry.venues().iter().zip(self.reads.unbound.iter()) {
            count.series(
                out,
                "index_unbound_reads_total",
                "Reads of an account outside the list of a pool's state, answered from the store.",
                &[("venue", venue.info().name)],
            );
        }
        if let Some(histogram) = &self.write_to_quote {
            histogram.report(
                out,
                "index_write_to_quote_us",
                "What a write took to be published, from the first write of a pool since its last publish.",
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use dad_testkit::accounts::Chain;
    use dad_testkit::vaults::VaultsSpec;

    use super::VenuePools;
    use crate::api::kit::*;
    use crate::IndexSettings;

    /// **The pools of each venue, awake and asleep**: two pools of the
    /// vaults' venue with room for their states are awake; one with no room
    /// is listed asleep; the other venues have none (red: a pool counted by
    /// another venue's place, or an asleep one not counted).
    #[test]
    fn the_pools_of_each_venue_are_counted_awake_and_asleep() {
        let awake = |n| VenuePools {
            awake: n,
            asleep: 0,
        };
        for (state, specs, want) in [
            (None, 2, [awake(0), awake(2), awake(0)]),
            (
                Some(1),
                1,
                [
                    awake(0),
                    VenuePools {
                        awake: 0,
                        asleep: 1,
                    },
                    awake(0),
                ],
            ),
        ] {
            let (store, index, _) = parts_of(&IndexSettings::default(), state, registry());
            let mut w = store.writer().unwrap();
            let mut f = index.follower().unwrap();
            let mut chain = Chain::new();
            let mut keys = Vec::new();
            for n in 0..specs {
                let spec = VaultsSpec::new(pool_key(n), mint(2 * n), mint(2 * n + 1), [10_000; 2]);
                spec.put(&mut chain);
                keys.extend(accounts_of(&spec));
            }
            feed(&mut w, &mut f, &chain, &keys, 100);
            assert_eq!(index.pools_by_venue(), want, "{state:?}");
        }
    }
}
