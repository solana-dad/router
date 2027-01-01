//! **The index as a search reads it**: every answer loaded from what the
//! writer published, with no lock and no wait. A list is copied into the
//! caller's buffer; a pool's state is lent, with no reference count every
//! reader of it would write, and a few about to be priced are held at once
//! ([`Market::hold`]).
//!
//! What a mint was looked for is what requests derived of it
//! ([`Index::look`]); the directory is not looked in yet. The ranks of a
//! pair of many pools are the ranker's, as last made ([`crate::ranks`]);
//! a pool asleep is opened by the reader that reaches it
//! ([`crate::forget`]).

use std::hint::black_box;
use std::sync::atomic::Ordering;

use dad_search::market::{Edge, Edges, Looked, Market, MintId, MintInfo, Pins, PoolId, TOP};
use dad_search::route::Ahead;
use dad_store::UnitId;
use dad_venue::{Address, Clock, Refusal};

use crate::api::{Index, IndexPin};
use crate::cell::{life, place, PoolCell};
use crate::pairs::key;

/// How many times the gate is read again where it rises while a state is
/// loaded, at a boundary each.
const GATE_READS: usize = 3;

impl Index {
    /// **The state of the pool numbered `at`, lent, and whether the gate
    /// holds it back.** The gate is read before the state is loaded, and
    /// again where it is priced ([`PoolState::status`]): down before the
    /// load and not raised by the time it is done, it lets through the state
    /// loaded, whatever it does after. A state loaded while the gate is up
    /// is judged on the gate as it was read, and stays held back where it
    /// was: a boundary that lifts the gate publishes first what it lifts.
    #[inline]
    fn pinned(&self, at: PoolId) -> Option<IndexPin> {
        if let Some(raised) = self.reads.lowered() {
            let pin = self.loaded(at)?;
            if !self.reads.raised_since(raised) {
                return Some(pin);
            }
        }
        self.pinned_gated(at)
    }

    /// [`Index::pinned`], the gate up or rising.
    #[cold]
    fn pinned_gated(&self, at: PoolId) -> Option<IndexPin> {
        for _ in 0..GATE_READS {
            let gate = self.reads.gate();
            let pin = self.loaded(at)?;
            if let Some(gated) = pin.state().behind(&gate) {
                return Some(pin.gated(gated));
            }
        }
        // Raised at every read, which a writer does not do: held back.
        Some(self.loaded(at)?.gated(true))
    }

    /// The state of the pool numbered `at`, lent; where its place holds
    /// none, as [`Index::state_or_wake`] answers.
    #[inline]
    fn loaded(&self, at: PoolId) -> Option<IndexPin> {
        let cell = self.pools.get(place(at))?;
        match cell.lend() {
            // What was lent is of the life read after it.
            Some(state) => cell.holds(life(at)).then(|| IndexPin::lent(state)),
            None => self.state_or_wake(at, true).map(IndexPin::own),
        }
    }

    /// The edges of `mint`'s list whose other mint `other` admits, written
    /// into `out` with `other` set to `as_other`'s answer: `None` where
    /// the mint is busy, or not held.
    fn listed(
        &self,
        mint: MintId,
        admits: impl Fn(MintId) -> bool,
        as_other: impl Fn(MintId) -> MintId,
        out: &mut Edges,
    ) -> Option<usize> {
        let row = self.mints.get(mint.0)?;
        row.list.with(|list| {
            let list = list?;
            if list.busy {
                return None;
            }
            out.clear();
            for edge in list.edges.iter().filter(|e| admits(e.other)) {
                out.push(Edge {
                    other: as_other(edge.other),
                    ..*edge
                });
            }
            Some(out.len())
        })
    }
}

impl Market for Index {
    type Pin<'m> = IndexPin;

    fn mint(&self, key: &Address) -> Option<MintId> {
        self.keys.get(key)
    }

    fn mint_info(&self, mint: MintId) -> MintInfo {
        self.mints
            .get(mint.0)
            .and_then(|row| row.info.with(|info| info.cloned()))
            .unwrap_or(MintInfo {
                key: Address::default(),
                mint: Err(Refusal::Degenerate("the index holds no such mint")),
            })
    }

    fn mint_key(&self, mint: MintId) -> Address {
        Index::mint_key(self, mint)
    }

    fn edges(&self, mint: MintId, out: &mut Edges) -> usize {
        self.listed(mint, |_| true, |other| other, out)
            .unwrap_or_else(|| {
                out.clear();
                0
            })
    }

    fn pair(&self, a: MintId, b: MintId, out: &mut Edges) -> usize {
        out.clear();
        if a == b {
            return 0;
        }
        if let Some(n) = self.listed(a, |other| other == b, |other| other, out) {
            return n;
        }
        if let Some(n) = self.listed(b, |other| other == a, |_| b, out) {
            return n;
        }
        self.pairs.with(|pairs| {
            if let Some(edges) = pairs.and_then(|pairs| pairs.get(&key(a, b))) {
                for edge in edges.iter() {
                    out.push(Edge { other: b, ..*edge });
                }
            }
        });
        out.len()
    }

    fn top(&self, a: MintId, b: MintId, input: MintId, band: u8, out: &mut [PoolId; TOP]) -> usize {
        self.ranked_top(a, b, input, band, out)
    }

    fn near(&self, mint: MintId, out: &mut [MintId]) -> usize {
        self.neighbours(mint, out)
    }

    fn near_any(&self, mint: MintId, out: &mut [MintId]) -> usize {
        self.neighbours_any(mint, out)
    }

    fn depth(&self, pool: PoolId, mint: MintId) -> u64 {
        self.pools
            .get(place(pool))
            .map_or(0, |cell| cell.depth_of(mint, life(pool)))
    }

    fn spot(&self, pool: PoolId, input: MintId) -> dad_search::market::Spot {
        self.pools
            .get(place(pool))
            .map_or(dad_search::market::Spot::NONE, |cell| {
                cell.spot_of(input, life(pool), &self.reads)
            })
    }

    fn keeps_ladders(&self) -> bool {
        self.ladders
    }

    fn ladder(&self, pool: PoolId, input: MintId) -> dad_search::market::Ladder {
        if !self.ladders {
            return dad_search::market::Ladder::NONE;
        }
        self.pools
            .get(place(pool))
            .map_or(dad_search::market::Ladder::NONE, |cell| {
                cell.ladder_of(input, life(pool))
            })
    }

    fn middles_of(
        &self,
        a: MintId,
        b: MintId,
    ) -> Option<std::sync::Arc<dad_search::market::Middles>> {
        self.middles
            .with(|books| books.and_then(|books| books.get(&(a.min(b), a.max(b))).cloned()))
    }

    fn rates(&self, mint: MintId) -> Option<std::sync::Arc<dad_search::market::Rates>> {
        self.mints.get(mint.0).and_then(|row| row.rates.load())
    }

    fn degree(&self, mint: MintId) -> usize {
        self.mints.get(mint.0).map_or(0, |row| {
            row.list
                .with(|list| list.map_or(0, |list| list.degree as usize))
        })
    }

    fn hubs(&self) -> &[MintId] {
        &self.hubs
    }

    /// The pool of that number: none where its place holds another
    /// since (its number's life is not the place's,
    /// [`POOL_PLACE_BITS`](crate::POOL_PLACE_BITS)).
    fn pool(&self, at: PoolId) -> Option<IndexPin> {
        self.pinned(at)
    }

    /// The places of `pools`, then their states, then what their modules'
    /// quotes read first. Each pass is loads that wait for none of the
    /// others', so that the processor fetches them together; the loans,
    /// whose writes it does not read past, come before the second. A state
    /// not published is left to [`Market::pool`], which opens it.
    ///
    /// The gate is read first, and none is held while it is up, or where it
    /// was raised before every state was loaded: a price comes a few prices
    /// after the hold, and the gate it would be judged on could be one a
    /// boundary lifted since, by a state published after the one held.
    fn hold(&self, pools: &[PoolId], from: MintId, amount: u64, pins: &mut Pins<IndexPin>) {
        let Some(raised) = self.reads.lowered() else {
            return;
        };
        let words = pools.iter().fold(0, |words, pool| {
            let cell = self.pools.get(place(*pool));
            words ^ cell.map_or(0, |cell| cell.life.load(Ordering::Relaxed))
        });
        black_box(words);
        for (pin, pool) in pins.iter_mut().zip(pools) {
            let lent = self.pools.get(place(*pool)).and_then(PoolCell::lend);
            *pin = lent.map(IndexPin::lent);
        }
        if self.reads.raised_since(raised) {
            pins.fill_with(|| None);
            return;
        }
        let held = || pins.iter().take(pools.len()).flatten();
        black_box(held().fold(0, |words, pin| words ^ pin.state().touch()));
        black_box(held().fold(0, |words, pin| {
            let state = pin.state();
            words ^ state.pool.touch(state.mints[0] == from, amount)
        }));
        // What was lent is of the life read after it.
        for (pin, pool) in pins.iter_mut().zip(pools) {
            let holds = |cell: &PoolCell| cell.holds(life(*pool));
            if !self.pools.get(place(*pool)).is_some_and(holds) {
                *pin = None;
            }
        }
    }

    /// Where the index has a crew, and its askers leave it a core.
    fn ahead(&self) -> Option<&Ahead> {
        self.runs_ahead()
    }

    fn ahead_opened(&self) {
        self.crew_wakes();
    }

    /// A hub is looked at in full; a coin a pool of which the store forgot
    /// and the index has not published again, not (the directory that
    /// would list it is not read yet), nor one the directory was given a
    /// pool of since ([`Index::noted`]); else, as the writer last worked out
    /// the pools it derives ([`Index::look`]); a coin no request looked at
    /// lately, not at all.
    fn looked(&self, mint: &Address) -> Looked {
        if let Some(id) = self.keys.get(mint) {
            if self.hubs.contains(&id) {
                return Looked::Complete;
            }
            if self.forgets(id) {
                return Looked::Unknown;
            }
        }
        self.derived
            .get(mint)
            .filter(|coin| !coin.noted())
            .map_or(Looked::Unknown, |coin| coin.looked())
    }

    fn stopped(&self, a: MintId, b: MintId) -> Option<IndexPin> {
        self.stopped_state(a, b).map(IndexPin::own)
    }

    fn migrating(&self, mint: MintId) -> bool {
        self.migrates(mint)
    }

    fn epoch(&self, mint: MintId) -> u32 {
        self.mints
            .get(mint.0)
            .map_or(0, |row| row.epoch.load(Ordering::Acquire))
    }

    fn clock(&self) -> Option<Clock> {
        self.clock.with(|clock| clock.copied())
    }

    fn head(&self) -> u64 {
        self.head.load(Ordering::Relaxed)
    }

    fn used(&self, pool: PoolId) {
        let Some(cell) = self.pools.get(place(pool)).filter(|c| c.holds(life(pool))) else {
            return;
        };
        cell.use_at(self.head());
        // The store forgets a pool by the same use: its unit is the pool's
        // place, and one quoted lately is as fresh as the quote.
        self.reads.store.used(UnitId(place(pool)));
    }

    /// The ask is counted in its era: a place spent from now on is given
    /// back only once it ends.
    fn read_begin(&self) -> u64 {
        self.grace.begin()
    }

    fn read_done(&self, begun: u64) {
        self.grace.end(begun);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::sync::atomic::{AtomicBool, AtomicU64};
    use std::sync::Arc;

    use dad_ingest::{Follower, Gap, GapCause, Writer};

    use dad_search::market::{Pinned, Reading, Status, HELD};
    use dad_store::{Class, Evicted, UnitId};
    use dad_testkit::accounts::{Chain, Mint};
    use dad_testkit::vaults::VaultsSpec;

    use super::*;
    use crate::api::kit::*;
    use crate::api::IndexFollower;
    use crate::cell::tests::before_the_next_loan;
    use crate::state::PoolState;

    const NONE: Pins<IndexPin> = [const { None }; HELD];

    fn started(chain: &mut Chain, coins: usize) -> (Arc<dad_store::Store>, Arc<Index>) {
        let (store, index, _) = parts();
        for n in 1..=coins + 1 {
            chain.put(mint(n), Mint::spl(6).account());
        }
        (store, index)
    }

    /// The pool `n` of the hub (mint 1) and of one of `coins` coins.
    fn pool_of(n: usize, coins: usize) -> VaultsSpec {
        let coin = mint(2 + n % coins);
        VaultsSpec::new(pool_key(n), mint(1), coin, [1_000_000, 1_000_000])
    }

    /// The very state of the place of `at`.
    fn published(index: &Index, at: PoolId) -> Option<Arc<PoolState>> {
        index.pools.get(place(at))?.load()
    }

    /// **A state held is the one its place publishes, by its number**: of
    /// more pools than are held at once, the first; nothing for a number
    /// no pool has, one of another life of its place, and one asleep,
    /// which nothing is asked to wake. A state held takes no reference,
    /// and is whole after the writer publishes another; one kept is the
    /// same state with a reference of its own.
    #[test]
    fn a_state_held_is_the_one_published_under_its_number() {
        let mut chain = Chain::new();
        let (store, index) = started(&mut chain, 3);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let specs: Vec<VaultsSpec> = (0..10).map(|n| pool_of(n, 3)).collect();
        for spec in &specs {
            spec.put(&mut chain);
            feed(&mut w, &mut f, &chain, &accounts_of(spec), 10);
        }
        let hub = index.mint(&mint(1)).unwrap();
        let mut edges = Edges::new();
        assert_eq!(index.edges(hub, &mut edges), 10);
        let all: Vec<PoolId> = edges.iter().map(|e| e.pool).collect();
        let (asleep, gone) = (all[2], PoolId(all[3].0 | 1 << crate::POOL_PLACE_BITS));
        sleep(&mut f, &index, asleep.0);
        let mut asked = all.clone();
        asked[3] = gone;
        asked[4] = PoolId(u32::MAX);

        let mut pins = NONE;
        index.hold(&asked, hub, 1_000, &mut pins);
        for (at, pin) in pins.iter().enumerate() {
            let there = pin.as_ref().map(IndexPin::key);
            let want = published(&index, all[at]).map(|state| state.key);
            match at {
                2..=4 => assert_eq!(there, None, "{at}"),
                _ => assert!(there.is_some() && there == want, "{at}"),
            }
        }
        // Nor is one lent alone.
        assert!(index.pool(gone).is_none() && index.pool(asked[4]).is_none());
        let mut wakes = Vec::new();
        index.take_wakes(&mut wakes);
        assert_eq!(wakes, Vec::<u32>::new(), "held, not asked for");

        // Lent: the place, this test and nobody else.
        let state = published(&index, all[0]).unwrap();
        assert_eq!(Arc::strong_count(&state), 2);
        let spec = specs.iter().find(|s| s.key == state.key).unwrap();
        feed(&mut w, &mut f, &chain, &accounts_of(spec), 11);
        let held = pins[0].take().unwrap();
        assert!(std::ptr::eq(held.state(), &*state));
        assert_eq!(
            (held.state_slot(), *held.held().status == Status::Trades),
            (10, true)
        );
        assert_eq!(index.pool(all[0]).map(|pin| pin.state_slot()), Some(11));
        let kept = held.kept();
        assert!(std::ptr::eq(kept.state(), &*state) && kept.key() == state.key);
        let kept = kept.kept();
        assert_eq!(Arc::strong_count(&state), 2, "this test's and the one kept");
        drop(kept);
        assert_eq!(Arc::strong_count(&state), 1);
        // One kept of a state its place still publishes: its own too.
        let state = published(&index, all[0]).unwrap();
        let kept = index.pool(all[0]).unwrap().kept();
        assert_eq!(Arc::strong_count(&state), 3);
        assert!(std::ptr::eq(kept.state(), &*state));

        // None asked: none held.
        let mut pins = NONE;
        index.hold(&[], hub, 0, &mut pins);
        assert!(pins.iter().all(Option::is_none));
    }

    /// The store forgets the pool `n` whole, and the boundary that gives its
    /// place up.
    fn forget(w: &mut Writer<'_>, f: &mut IndexFollower, index: &Index, n: usize) {
        let places = 0..index.pool_count.load(Ordering::Relaxed);
        let of = |at: &u32| published(index, PoolId(*at)).is_some_and(|s| s.key == pool_key(n));
        let victim = Evicted {
            unit: UnitId(places.into_iter().find(of).expect("published")),
            key: pool_key(n),
            class: Class::Own,
            age: 0,
        };
        f.forget(w.store(), victim);
        f.boundary(w);
    }

    /// The writer's side, for a hook of a test's to run: one thread's, and
    /// its store the process's.
    struct Writing {
        w: Writer<'static>,
        f: IndexFollower,
        chain: Chain,
    }

    impl Writing {
        /// The pool `n`, its reserves `reserves`, written at `slot`, and the
        /// boundary.
        fn publish(&mut self, n: usize, reserves: [u64; 2], slot: u64) {
            let mut spec = pool_of(n, 3);
            spec.reserves = reserves;
            spec.put(&mut self.chain);
            feed(
                &mut self.w,
                &mut self.f,
                &self.chain,
                &accounts_of(&spec),
                slot,
            );
        }
    }

    /// A writer, its index, and the number of the pool 0, published at
    /// slot 100.
    fn writing() -> (Rc<RefCell<Writing>>, Arc<Index>, PoolId) {
        let mut chain = Chain::new();
        let (store, index) = started(&mut chain, 3);
        let store: &'static Arc<dad_store::Store> = Box::leak(Box::new(store));
        let mut writing = Writing {
            w: store.writer().unwrap(),
            f: index.follower().unwrap(),
            chain,
        };
        writing.publish(0, [1_000_000, 1_000_000], 100);
        let mut edges = Edges::new();
        assert_eq!(index.edges(index.mint(&mint(1)).unwrap(), &mut edges), 1);
        (Rc::new(RefCell::new(writing)), index, edges[0].pool)
    }

    /// Just before the next loan, `hook` of the writer.
    fn before_the_loan(at: &Rc<RefCell<Writing>>, hook: impl FnOnce(&mut Writing) + 'static) {
        let writing = at.clone();
        before_the_next_loan(move || hook(&mut writing.borrow_mut()));
    }

    /// The pool 0 leaves and the pool 1, of another coin, takes its place.
    fn given_again(writing: &mut Writing, index: &Index) {
        forget(&mut writing.w, &mut writing.f, index, 0);
        writing.publish(1, [1_000_000, 1_000_000], 101);
    }

    /// **A place's life is read after its state is lent**: the place given
    /// to another pool just before the loan, the number of the pool that
    /// left answers none (red: the life read before the loan).
    #[test]
    fn a_place_s_life_is_read_after_its_state_is_lent() {
        let (writing, index, at) = writing();
        let its = index.clone();
        before_the_loan(&writing, move |writing| given_again(writing, &its));
        assert!(index.pool(at).is_none());
        let now = published(&index, at).unwrap();
        assert_eq!(now.key, pool_key(1), "its place, given again");
    }

    /// The gate raised at slot 100 for a hole to 140, or for that slot, and
    /// what lifts it, each at its boundary.
    fn raise(writing: &mut Writing, dead: bool) {
        if dead {
            assert!(writing.w.dead(100));
        } else {
            writing.w.gap(&Gap {
                last: 100,
                resume: 140,
                cause: GapCause::Detached,
            });
        }
        writing.f.boundary(&mut writing.w);
    }

    fn lift(writing: &mut Writing, dead: bool) {
        if dead {
            writing.w.alive(100);
        } else {
            writing.w.repaired(140);
        }
        writing.f.boundary(&mut writing.w);
    }

    /// **A state pinned behind the gate stays behind it**, the one a later
    /// boundary publishes trades: whatever the gate says when it is priced,
    /// kept or not, and whether the gate was up before it was loaded or
    /// rose just before the loan and was lifted before the price (red: the
    /// gate read at the price alone; its raises not read after the load).
    #[test]
    fn a_state_pinned_behind_the_gate_stays_behind_it_once_it_is_lifted() {
        for (dead, rises) in [(false, false), (true, false), (false, true), (true, true)] {
            let (writing, index, at) = writing();
            assert_eq!(*index.pool(at).unwrap().held().status, Status::Trades);
            if rises {
                // Down when it is read, up when the state is loaded, which
                // was published behind it.
                before_the_loan(&writing, move |writing| {
                    raise(writing, dead);
                    if !dead {
                        writing.publish(0, [2_000_000, 500_000], 120);
                    }
                });
            } else {
                raise(&mut writing.borrow_mut(), dead);
            }
            let pin = index.pool(at).unwrap();
            assert_eq!(*pin.held().status, Status::Gated, "{dead} {rises}");
            {
                let mut writing = writing.borrow_mut();
                writing.publish(0, [2_000_000, 500_000], 141);
                lift(&mut writing, dead);
            }
            assert_eq!(*pin.held().status, Status::Gated, "{dead} {rises}: lifted");
            assert_eq!(*pin.kept().held().status, Status::Gated);
            let now = index.pool(at).unwrap();
            assert_eq!(
                (now.state_slot(), now.held().status),
                (141, &Status::Trades)
            );
        }
    }

    /// **A gate that is up and rises again while a state is loaded** holds
    /// back the state published behind it: up for a slot the pool is not
    /// of, a hole opened just before the loan (red: the raises not read
    /// again behind a gate that was up).
    #[test]
    fn a_state_loaded_as_a_gate_that_was_up_rises_again_is_behind_it() {
        let (writing, index, at) = writing();
        {
            let writing = &mut *writing.borrow_mut();
            assert!(writing.w.dead(90));
            writing.f.boundary(&mut writing.w);
        }
        assert_eq!(*index.pool(at).unwrap().held().status, Status::Trades);
        before_the_loan(&writing, |writing| {
            raise(writing, false);
            writing.publish(0, [2_000_000, 500_000], 120);
        });
        let pin = index.pool(at).unwrap();
        assert_eq!(*pin.held().status, Status::Gated);
        {
            let mut writing = writing.borrow_mut();
            writing.publish(0, [3_000_000, 400_000], 141);
            lift(&mut writing, false);
        }
        assert_eq!(*pin.held().status, Status::Gated, "lifted");
    }

    /// **The gate lifted just before the loan lets the state published
    /// before it through**, and one that rises after a state was loaded
    /// holds it back at its price.
    #[test]
    fn a_state_is_judged_on_the_gate_before_its_load_and_at_its_price() {
        for dead in [false, true] {
            let (writing, index, at) = writing();
            let pin = index.pool(at).unwrap();
            raise(&mut writing.borrow_mut(), dead);
            assert_eq!(*pin.held().status, Status::Gated, "raised since");
            before_the_loan(&writing, move |writing| {
                writing.publish(0, [2_000_000, 500_000], 141);
                lift(writing, dead);
            });
            let pin = index.pool(at).unwrap();
            assert_eq!(
                (pin.state_slot(), pin.held().status),
                (141, &Status::Trades)
            );
        }
    }

    /// **A pool narrowed is behind the gate as one that trades is**, at its
    /// price and before its load; one that says it stopped stays stopped.
    #[test]
    fn a_pool_narrowed_is_behind_the_gate_and_one_stopped_is_not() {
        for (says, behind) in [
            (Status::Narrowed, Status::Gated),
            (Status::Stopped("stopped"), Status::Stopped("stopped")),
        ] {
            let (writing, index, at) = writing();
            let cell = index.pools.get(place(at)).unwrap();
            let state = cell.replace_state(None).unwrap();
            let mut state = Arc::try_unwrap(state).unwrap_or_else(|_| panic!("the place's alone"));
            state.status = says.clone();
            cell.replace_state(Some(Arc::new(state)));
            let pin = index.pool(at).unwrap();
            assert_eq!(*pin.held().status, says);
            raise(&mut writing.borrow_mut(), false);
            assert_eq!(*pin.held().status, behind, "at its price");
            let pin = index.pool(at).unwrap();
            lift(&mut writing.borrow_mut(), false);
            assert_eq!(*pin.held().status, behind, "before its load");
        }
    }

    /// **None is held while the gate is up, or where it rose before the
    /// loans were taken; and the life of a place given again just before
    /// one is read after it.**
    #[test]
    fn none_is_held_behind_the_gate_nor_of_a_place_given_again() {
        let held = |index: &Index, at| {
            let mut pins = NONE;
            index.hold(&[at], MintId(0), 1_000, &mut pins);
            pins[0].take().map(|pin| pin.key())
        };
        for dead in [false, true] {
            let (writing, index, at) = writing();
            assert_eq!(held(&index, at), Some(pool_key(0)));
            before_the_loan(&writing, move |writing| {
                raise(writing, dead);
                writing.publish(0, [2_000_000, 500_000], 120);
            });
            assert_eq!(held(&index, at), None, "risen before the loan");
            assert_eq!(held(&index, at), None, "up");
            lift(&mut writing.borrow_mut(), dead);
            assert_eq!(held(&index, at), Some(pool_key(0)), "lifted");
        }
        let (writing, index, at) = writing();
        let its = index.clone();
        before_the_loan(&writing, move |writing| given_again(writing, &its));
        assert_eq!(held(&index, at), None, "given again");
    }

    /// **Under a writer that publishes every pool again, lets pools go and
    /// gives their places again, what an ask holds is the pool its number
    /// names, whole, and of a state no older than the ask.** A state held
    /// by a number of a list is of a pool of that list's mint and of its
    /// edge's, priced as its own reserves say; its slot is not under the
    /// one whose boundary had ended when the ask began. A reader keeps the
    /// states of its ask before as well, more than a thread notes as loans.
    ///
    /// Red: the life not read after a state is lent (a pool of another coin
    /// under the number held); a state looked for before the ask began.
    #[test]
    fn what_an_ask_holds_is_its_numbers_pools_and_no_older_than_the_ask() {
        const COINS: usize = 5;
        const LIVE: usize = 12;
        let mut chain = Chain::new();
        let (store, index) = started(&mut chain, COINS);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        // The reserves of a state say its pool and its slot.
        let reserves = |n: usize, slot: u64| [1_000_000 + n as u64, 1_000_000 + slot];
        let mut live: Vec<usize> = (0..LIVE).collect();
        let mut next = LIVE;
        let (done, fed, held) = (AtomicBool::new(false), AtomicU64::new(0), AtomicU64::new(0));
        let step = |w: &mut _, f: &mut _, chain: &mut Chain, live: &[usize], slot: u64| {
            let mut keys = Vec::new();
            for n in live {
                let mut spec = pool_of(*n, COINS);
                spec.reserves = reserves(*n, slot);
                spec.put(chain);
                keys.extend(accounts_of(&spec));
            }
            feed(w, f, chain, &keys, slot);
            fed.store(slot, Ordering::Release);
        };
        step(&mut w, &mut f, &mut chain, &live, 10);
        let hub = index.mint(&mint(1)).unwrap();
        std::thread::scope(|s| {
            for _ in 0..3 {
                s.spawn(|| {
                    let (mut edges, mut before) = (Edges::new(), NONE);
                    while !done.load(Ordering::Relaxed) {
                        let since = fed.load(Ordering::Acquire);
                        let _ask = Reading::new(&*index);
                        index.edges(hub, &mut edges);
                        std::thread::yield_now();
                        for few in edges.chunks(HELD) {
                            let pools: Vec<PoolId> = few.iter().map(|e| e.pool).collect();
                            let mut pins = NONE;
                            index.hold(&pools, hub, 1_000, &mut pins);
                            let one = index.pool(pools[0]);
                            let held_now = pins.iter().zip(few);
                            for (pin, edge) in held_now.chain([(&one, &few[0])]) {
                                let Some(pin) = pin else { continue };
                                let state = pin.state();
                                assert_eq!(state.mints[0], hub);
                                assert_eq!(state.mints[1], edge.other, "another pool");
                                assert!(state.state_slot.get() >= since);
                                assert_eq!(state.depth[1], 1_000_000 + state.state_slot.get());
                                let n = (state.depth[0] - 1_000_000) as usize;
                                assert_eq!(state.key, pool_key(n));
                                held.fetch_add(1, Ordering::Relaxed);
                            }
                            for pin in before.iter().flatten() {
                                let state = pin.state();
                                assert_eq!(state.depth[1], 1_000_000 + state.state_slot.get());
                            }
                            before = pins;
                        }
                    }
                });
            }
            for slot in 11..900 {
                // The oldest leaves, and another comes to a place left.
                forget(&mut w, &mut f, &index, live.remove(0));
                live.push(next);
                next += 1;
                step(&mut w, &mut f, &mut chain, &live, slot);
            }
            done.store(true, Ordering::Relaxed);
        });
        assert!(held.load(Ordering::Relaxed) > 0);
        let places = index.pool_count.load(Ordering::Relaxed);
        assert!(
            places < 2 * LIVE as u32 + 16,
            "places given again: {places}"
        );
    }
}
