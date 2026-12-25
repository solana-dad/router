//! **The moment of a state**: the number its accounts answer
//! ([`Accounts::moment`]), and what keeps it true.
//!
//! Each state the writer builds is given a number of its own, of one count
//! for the process, never given again. Once the state's list is built, and
//! before anyone else holds its pool, the writer asks the pool to work out
//! what its quotes read ([`dad_venue::Pool::work_out`]), from the list
//! itself ([`Working`]): the accounts held by value, and the cells of those
//! read live. What a quote would read at the state is then exactly what the
//! pool worked out. A pool that reads an account outside the list while it
//! works out leaves the state no number: a read outside the list is the
//! store's, which moves.
//!
//! **What moves under a state** is what it reads live: a mint of its pair,
//! a config, a sysvar. Each move of a live cell is numbered
//! ([`Reads::moves`]), and the cell keeps the number of its last; a state
//! answers its moment while no cell of its moved since it was built
//! ([`Stands`]). It costs a load and a compare while nothing moved in any
//! cell, and a load a cell the first time a state is asked after one did.
//! A write that changes nothing of a cell's account but its lamports is no
//! move: no quote depends on those, and anyone may send them to a config
//! that every pool of a venue reads. One that changes a mint's supply alone
//! is a move of its own kind, numbered apart: few quotes depend on a supply,
//! and those ask the state's number by it ([`Accounts::supply_moment`]).
//!
//! **No state answers its number for a cell it was not worked out on.** The
//! writer, alone in moving cells and in building states, numbers a move in
//! the cell, then in the count every state compares, then replaces the
//! cell's account. A reader that has seen the new account, or a state built
//! on it, has seen both numbers. One that sees the count it last compared
//! asks before the account was replaced: the state's accounts were, then,
//! the cells' as well. A state built after a move is built on the new
//! account, with the count of that move.
//!
//! A pool opened on a reader's thread ([`crate::forget`]) or standing in
//! for one answers zero: it is read.

use std::cell::Cell;
use std::sync::atomic::{AtomicU64, Ordering};

use dad_token::account::same_but_balance;
use dad_token::address::is_token_program;
use dad_token::mint::same_but_supply;
use dad_venue::{Accounts, Address, Held};

use crate::state::{Bind, Bound, Live, Reads};

/// **The most live accounts a state names for its moment.** One of more
/// has no moment: it is read. A module's pool reads two mints, a config or
/// two and a sysvar.
pub(crate) const CELLS: usize = 8;

/// The kinds of moves of a live cell: of its account, and of a mint's
/// supply alone.
pub(crate) const MOVES: usize = 2;
pub(crate) const ACCOUNT: usize = 0;
pub(crate) const SUPPLY: usize = 1;

/// No cell.
const NONE: u32 = u32::MAX;

/// **What a cell's move is numbered as for what its pools pay**
/// ([`Reads::good`]): its account's, and the supply's of a mint that is not
/// busy. A few venues price a share by its mint's supply, which a burn alone
/// moves. Not a busy mint's, which can move many times a slot under every
/// pool of it: a pool priced by such a supply keeps the ceiling of its last
/// publish through a burn alone.
pub(crate) const PAYS: usize = 2;
/// The kinds of numbers a live cell has.
pub(crate) const NUMBERS: usize = 3;

/// The number of the next state: zero is no moment.
static NEXT: AtomicU64 = AtomicU64::new(1);

/// **What a state answers of its moment**: its number, the live cells it
/// reads, and the count of the cells' moves of each kind it last found
/// none of them moved at.
#[derive(Debug)]
pub(crate) struct Stands {
    number: u64,
    cells: [u32; CELLS],
    /// No cell of the state moved up to these numbers of the moves.
    to: [AtomicU64; MOVES],
}

impl Stands {
    /// The live cells the state reads, where it names them all.
    pub(crate) fn cells(&self) -> Option<impl Iterator<Item = u32> + '_> {
        (self.number != 0).then(|| self.cells.iter().copied().take_while(|id| *id != NONE))
    }

    /// A state with no moment: it is read.
    pub(crate) fn never() -> Stands {
        Stands {
            number: 0,
            cells: [NONE; CELLS],
            to: Default::default(),
        }
    }

    /// The moment of a state of `list`, being built: a number never given
    /// before, good while no cell `list` reads live moves from now on. On
    /// the writer's thread, which alone moves them.
    pub(crate) fn new(list: &[Bound], reads: &Reads) -> Stands {
        let mut cells = [NONE; CELLS];
        let lives = list.iter().filter_map(|bound| match bound.bind {
            Bind::Live(id) => Some(id),
            _ => None,
        });
        for (at, id) in lives.enumerate() {
            match cells.get_mut(at) {
                Some(cell) => *cell = id,
                None => return Stands::never(),
            }
        }
        Stands {
            number: NEXT.fetch_add(1, Ordering::Relaxed),
            cells,
            to: numbers(&reads.moved),
        }
    }

    /// The same moment, for a state that keeps another's pool and list.
    pub(crate) fn kept(&self) -> Stands {
        Stands {
            number: self.number,
            cells: self.cells,
            to: numbers(&self.to),
        }
    }

    /// A word of each of its lines a quote reads.
    #[inline]
    pub(crate) fn touch(&self) -> u64 {
        self.number ^ self.to[ACCOUNT].load(Ordering::Relaxed)
    }

    /// The state's number, while nothing it reads live moved; else zero.
    #[inline]
    pub(crate) fn moment(&self, reads: &Reads) -> u64 {
        if self.stands(ACCOUNT, reads) {
            self.number
        } else {
            0
        }
    }

    /// The state's number, while no supply it reads live moved either.
    #[inline]
    pub(crate) fn supply_moment(&self, reads: &Reads) -> u64 {
        if self.stands(SUPPLY, reads) {
            self.moment(reads)
        } else {
            0
        }
    }

    /// Whether no cell of the state made a move of `kind`.
    #[inline]
    fn stands(&self, kind: usize, reads: &Reads) -> bool {
        let now = reads.moved[kind].load(Ordering::Acquire);
        self.to[kind].load(Ordering::Relaxed) == now || self.holds_to(kind, now, reads)
    }

    /// Whether no cell made a move of `kind` since the state last
    /// compared, the moves up to `now` seen; kept where none did.
    #[cold]
    fn holds_to(&self, kind: usize, now: u64, reads: &Reads) -> bool {
        let to = self.to[kind].load(Ordering::Relaxed);
        let cells = self.cells.iter().copied().take_while(|id| *id != NONE);
        let holds = reads.stood(kind, to, cells);
        if holds {
            self.to[kind].store(now, Ordering::Relaxed);
        }
        holds
    }
}

/// The numbers of a state's kinds of moves, copied.
fn numbers(of: &[AtomicU64]) -> [AtomicU64; MOVES] {
    std::array::from_fn(|kind| AtomicU64::new(of[kind].load(Ordering::Relaxed)))
}

impl Reads {
    /// The number of the last move of `kind` of the live cell `id`.
    fn last_move(&self, kind: usize, id: u32) -> Option<u64> {
        self.live
            .get(id)
            .map(|c| c.moved[kind].load(Ordering::Acquire))
    }

    /// Whether none of `cells` made a move of `kind` past the number `to`.
    fn stood(&self, kind: usize, to: u64, mut cells: impl Iterator<Item = u32>) -> bool {
        cells.all(|id| self.last_move(kind, id).is_some_and(|moved| moved <= to))
    }

    /// The number of the last move of a live account: what is worked out of
    /// live accounts from now on is worked out at, read before them
    /// ([`Reads::good`]).
    pub(crate) fn number(&self) -> AtomicU64 {
        AtomicU64::new(self.moved[PAYS].load(Ordering::Acquire))
    }

    /// **Whether what was worked out at the number `at` of the live `cells`
    /// is what they say now**: none of them moved since as what a pool pays
    /// goes ([`PAYS`]); `at` moved on where none did, so that it is a load and a compare
    /// until the next move of any cell.
    #[inline]
    pub(crate) fn good(&self, at: &AtomicU64, cells: impl Iterator<Item = u32>) -> bool {
        let now = self.moved[PAYS].load(Ordering::Acquire);
        let to = at.load(Ordering::Relaxed);
        if to == now {
            return true;
        }
        let good = self.stood(PAYS, to, cells);
        if good {
            at.store(now, Ordering::Relaxed);
        }
        good
    }

    /// **The live cell `id` is about to make a move of `kind`**: numbered
    /// in the cell, then in the count, before its account is replaced. What
    /// its pools pay ([`PAYS`]) is numbered again once it is replaced: what
    /// a reader works out between the two, at the first number and on the
    /// account before, is not good past the second ([`Reads::good`]).
    pub(crate) fn moves(&self, id: u32, kind: usize) {
        if let Some(cell) = self.live.get(id) {
            let number = self.moved[kind].load(Ordering::Relaxed) + 1;
            cell.moved[kind].store(number, Ordering::Release);
            self.moved[kind].store(number, Ordering::Release);
        }
    }
}

/// **The move of a live account from `was` to `now`**: none where it is
/// the same account, whatever its lamports, nor where pools only pay into
/// it (`paid`) and its balance alone changed; of its supply where it is of
/// a `mint` and the same but for that, else of the account.
pub(crate) fn moves(was: Option<&Live>, now: &Live, mint: bool, paid: bool) -> Option<usize> {
    let Some(was) = was else {
        return Some(ACCOUNT);
    };
    match (&was.held, &now.held) {
        (Held::Present(was), Held::Present(now)) if was.owner == now.owner => {
            if was.data == now.data || (paid && same_but_balance(&was.data, &now.data, &now.owner))
            {
                None
            } else if mint && is_token_program(&now.owner) && same_but_supply(&was.data, &now.data)
            {
                Some(SUPPLY)
            } else {
                Some(ACCOUNT)
            }
        }
        (Held::Absent, Held::Absent) | (Held::NotHeld, Held::NotHeld) => None,
        _ => Some(ACCOUNT),
    }
}

/// **The accounts of a state being built, as its pool works them out**:
/// its list, and whether an account outside it was asked for.
pub(crate) struct Working<'a> {
    pub(crate) list: &'a [Bound],
    pub(crate) reads: &'a Reads,
    pub(crate) number: u64,
    pub(crate) strayed: Cell<bool>,
}

impl<'a> Working<'a> {
    pub(crate) fn of(list: &'a [Bound], reads: &'a Reads, stands: &Stands) -> Working<'a> {
        Working {
            list,
            reads,
            number: stands.number,
            strayed: Cell::new(false),
        }
    }
}

impl Accounts for Working<'_> {
    fn get(&self, key: &Address) -> Held {
        match self.list.binary_search_by(|bound| bound.key.cmp(key)) {
            Ok(at) => self.list[at].held(self.reads),
            Err(_) => {
                self.strayed.set(true);
                Held::NotHeld
            }
        }
    }

    fn moment(&self) -> u64 {
        self.number
    }

    fn supply_moment(&self) -> u64 {
        self.number
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::sync::Arc;

    use dad_search::market::Status;
    use dad_store::Store;
    use dad_testkit::accounts::{Chain, Mint};
    use dad_testkit::vaults::VaultsSpec;
    use dad_testkit::{CLOCK, KIT_VAULTS};
    use dad_token::address::{CLOCK_SYSVAR, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
    use dad_venue::{
        Candidate, Clock, Decline, Info, Leg, LegReq, Mode, Named, Pair, Pool, Query, Quoted,
        Refusal, Registry, Role, Row, Venue, Walk,
    };

    use crate::api::kit::*;
    use crate::state::PoolState;
    use crate::{Index, IndexSettings};

    /// A pool of a taxed mint of Token-2022 against one of the token
    /// program, both read live by the index, the first by its quotes.
    fn taxed(n: usize) -> VaultsSpec {
        VaultsSpec::new(pool_key(n), mint(1), mint(2), [1_000_000, 1_000_000])
            .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM)
    }

    fn fee(bps: u16) -> Mint {
        Mint::token_2022(6).with_fee(bps, u64::MAX)
    }

    fn state(index: &Index, key: &Address) -> Arc<PoolState> {
        (0..index.pool_count.load(Ordering::Relaxed))
            .filter_map(|at| index.pools.get(at)?.load())
            .find(|state| state.key == *key)
            .unwrap()
    }

    /// What the state pays for 10,000 of its base, through its moment.
    fn pays(state: &PoolState) -> u64 {
        state
            .pool
            .quote(&Query {
                accounts: state,
                clock: &CLOCK,
                input: state.pool.pair().base.mint,
                amount: 10_000,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            })
            .map_or(0, |quoted| quoted.amount)
    }

    fn started() -> (Arc<Store>, Arc<Index>, Chain, VaultsSpec) {
        let (store, index, _) = parts();
        let mut chain = Chain::new();
        chain.put(mint(1), fee(100).account());
        let spec = taxed(1);
        spec.put(&mut chain);
        (store, index, chain, spec)
    }

    /// **A state answers its own number while what it reads live stands**:
    /// another one at each publish; the same through a write of its mint
    /// that changes the supply alone, its lamports alone, or nothing; none
    /// from a write that changes the mint's fee, whose quotes then read it;
    /// a new one once the pool is published again, on the fee as it is; and
    /// none from a mint that goes.
    #[test]
    fn a_state_answers_its_number_while_what_it_reads_live_stands() {
        let (store, index, mut chain, spec) = started();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        feed(&mut w, &mut f, &chain, &accounts_of(&spec), 10);
        let first = state(&index, &spec.key);
        let number = first.moment();
        assert_ne!(number, 0);
        let at_one = pays(&first);

        // The same again, and the supply alone.
        feed(&mut w, &mut f, &chain, &[mint(1)], 11);
        assert_eq!((first.moment(), first.supply_moment()), (number, number));
        let mut more = fee(100);
        more.supply = 7;
        chain.put(mint(1), more.account());
        feed(&mut w, &mut f, &chain, &[mint(1)], 12);
        assert_eq!((first.moment(), first.supply_moment()), (number, 0));
        assert_eq!(first.get(&mint(1)), Held::Present(more.account()));
        assert_eq!(pays(&first), at_one);

        // Lamports sent to the mint: nothing of its state.
        let mut funded = more.account();
        funded.lamports += 1;
        chain.put(mint(1), funded.clone());
        feed(&mut w, &mut f, &chain, &[mint(1)], 12);
        assert_eq!((first.moment(), first.supply_moment()), (number, 0));
        assert_eq!(first.get(&mint(1)), Held::Present(funded));

        // Another mint's cell moves: compared once, and it stands.
        chain.put(mint(2), Mint::spl(9).account());
        chain.put(mint(8), fee(5).account());
        let other = VaultsSpec::new(pool_key(9), mint(8), mint(7), [5_000, 5_000])
            .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM);
        other.put(&mut chain);
        feed(&mut w, &mut f, &chain, &accounts_of(&other), 13);
        chain.put(mint(8), fee(6).account());
        feed(&mut w, &mut f, &chain, &[mint(8)], 14);
        assert_eq!(first.moment(), number);
        let moved = index.reads.moved[ACCOUNT].load(Ordering::Relaxed);
        assert!(moved > 0);
        let to = first.stands.to[ACCOUNT].load(Ordering::Relaxed);
        assert_eq!(to, moved, "compared");
        assert_eq!(state(&index, &other.key).moment(), 0);

        // The mint's fee.
        chain.put(mint(1), fee(1_000).account());
        feed(&mut w, &mut f, &chain, &[mint(1)], 15);
        assert!(Arc::ptr_eq(&first, &state(&index, &spec.key)), "not again");
        assert_eq!(first.moment(), 0);
        let at_ten = pays(&first);
        assert!(at_ten < at_one, "the fee as it is: {at_ten}, {at_one}");
        assert_eq!(first.moment(), 0, "for good");

        // A vault written: a state on the fee as it is.
        feed(&mut w, &mut f, &chain, &[spec.state.base_vault], 16);
        let second = state(&index, &spec.key);
        assert!(second.moment() > number);
        assert_eq!(second.supply_moment(), second.moment());
        assert_eq!(pays(&second), at_ten);
        assert_eq!((first.moment(), pays(&first)), (0, at_ten));

        // A mint that goes.
        chain.gone(mint(1));
        feed(&mut w, &mut f, &chain, &[mint(1)], 17);
        assert_eq!((second.moment(), second.supply_moment()), (0, 0));
        assert_eq!(pays(&second), 0);
    }

    /// The `Clock` sysvar as the kit's clock says it.
    fn clock_account() -> dad_venue::Account {
        let mut bytes = vec![0u8; 40];
        bytes[..8].copy_from_slice(&CLOCK.slot.to_le_bytes());
        bytes[16..24].copy_from_slice(&CLOCK.epoch.to_le_bytes());
        bytes[32..40].copy_from_slice(&CLOCK.unix_timestamp.to_le_bytes());
        let sysvars = Address::from_str_const("Sysvar1111111111111111111111111111111111111");
        dad_testkit::accounts::account(sysvars, bytes, 1)
    }

    /// **What a pool pays at most follows the accounts it reads live, with
    /// no state of it published**: the spot and the ladder of a pool whose
    /// mint's fee moves are those of the fee as it is, read before it moved,
    /// while it was moved or not; where they are not kept to be worked out
    /// again (an index that keeps no rates, a pool asleep), they are those or
    /// not known, and the pool is read. A quote never pays more than them.
    ///
    /// Red before: from no fee to a tenth and back, the spot read in the
    /// middle was kept, 897,306 for a million where it is 996,999; from a tenth to
    /// none, the one read before.
    #[test]
    fn what_a_pool_pays_at_most_follows_its_live_accounts() {
        use dad_search::market::{Ladder, Market, PoolId, Spot};
        let moves: [&[u16]; 5] = [
            &[0, 1_000, 0],
            &[1_000, 0],
            &[0, 1_000],
            &[1_000, 0, 1_000, 0],
            &[0, 0],
        ];
        // Which of the steps a search reads it at, a bit each.
        for (fees, read) in moves
            .iter()
            .flat_map(|m| (0..1u8 << m.len()).map(move |r| (*m, r)))
        {
            for (rates, sleeps) in [(true, false), (false, false), (true, true), (false, true)] {
                let said = format!("{fees:?} read at {read:b}, rates {rates}, asleep {sleeps}");
                let settings = IndexSettings {
                    rates,
                    ..IndexSettings::default()
                };
                let (store, index, _) = parts_of(&settings, None, registry());
                let mut w = store.writer().unwrap();
                let mut f = index.follower().unwrap();
                let mut chain = Chain::new();
                chain.put(mint(1), fee(fees[0]).account());
                chain.put(CLOCK_SYSVAR, clock_account());
                let spec = taxed(1);
                spec.put(&mut chain);
                let mut first = vec![CLOCK_SYSVAR];
                first.extend(accounts_of(&spec));
                feed(&mut w, &mut f, &chain, &first, 10);
                let published = state(&index, &spec.key);
                let (pool, input) = (PoolId(0), published.pool.pair().base.mint);
                let from = index.mint(&input).unwrap();
                if sleeps {
                    sleep(&mut f, &index, 0);
                }
                for (at, bps) in fees.iter().enumerate() {
                    if at > 0 {
                        chain.put(mint(1), fee(*bps).account());
                        feed(&mut w, &mut f, &chain, &[mint(1)], 10 + at as u64);
                    }
                    if read >> at & 1 == 0 && at + 1 < fees.len() {
                        continue;
                    }
                    let clock = Market::clock(&*index).expect("a clock");
                    let now = Spot::of(&*published.pool, &*published, &clock, input);
                    let spot = Market::spot(&*index, pool, from);
                    assert!(now.known());
                    if rates && !sleeps {
                        let ladder = Ladder::of(
                            &*published.pool,
                            &*published,
                            &clock,
                            input,
                            now,
                            published.depth[1],
                        );
                        assert_eq!(spot, now, "{said}, step {at}");
                        assert_eq!(
                            Market::ladder(&*index, pool, from),
                            ladder,
                            "{said}, step {at}"
                        );
                    } else {
                        assert!(spot == now || !spot.known(), "{said}, step {at}: {spot:?}");
                    }
                    let most = spot.ceiling(10_000);
                    assert!(
                        most.is_none_or(|most| most >= pays(&published)),
                        "{said}, step {at}"
                    );
                    if at == 0 {
                        assert_eq!(spot, now, "{said}: nothing moved");
                    }
                }
                if !sleeps {
                    assert!(
                        Arc::ptr_eq(&published, &state(&index, &spec.key)),
                        "not again"
                    );
                }
            }
        }
    }

    /// **A supply that moves alone is a move of what the pools of its mint
    /// pay**, a share being priced by it: worked out again the next time it
    /// is read, once; not where the mint is busy, whose supply moves many
    /// times a slot; and lamports sent to it never are.
    ///
    /// Red before: a burn left the pool the ceiling of the shares before it.
    #[test]
    fn a_supply_that_moves_alone_moves_what_its_pools_pay() {
        for busy in [false, true] {
            let settings = IndexSettings {
                rates: true,
                hubs: busy.then_some(mint(1)).into_iter().collect(),
                ..IndexSettings::default()
            };
            let (store, index, _) = parts_of(&settings, None, registry());
            let mut w = store.writer().unwrap();
            let mut f = index.follower().unwrap();
            let mut chain = Chain::new();
            chain.put(mint(1), fee(100).account());
            chain.put(CLOCK_SYSVAR, clock_account());
            let spec = taxed(1);
            spec.put(&mut chain);
            let mut first = vec![CLOCK_SYSVAR];
            first.extend(accounts_of(&spec));
            feed(&mut w, &mut f, &chain, &first, 10);
            let published = state(&index, &spec.key);
            let worked = || {
                published.spots();
                index.reads.spots.load(Ordering::Relaxed)
            };
            let at_first = worked();
            // Its supply, and its lamports beside.
            for (slot, supply, lamports, again) in
                [(11, 7, 0, 1), (12, 7, 1, 1), (13, 9, 0, 2), (14, 9, 0, 2)]
            {
                let mut now = fee(100);
                now.supply = supply;
                let mut account = now.account();
                account.lamports += lamports;
                chain.put(mint(1), account);
                feed(&mut w, &mut f, &chain, &[mint(1)], slot);
                let again = if busy { 0 } else { again };
                assert_eq!(
                    [worked(), worked()],
                    [at_first + again; 2],
                    "busy {busy}, slot {slot}"
                );
            }
            assert!(Arc::ptr_eq(&published, &state(&index, &spec.key)));
        }
    }

    /// **Two pools' states, and two of one pool, have two numbers**, in two
    /// indexes of one process too.
    #[test]
    fn no_two_states_have_one_number() {
        let mut numbers = Vec::new();
        for _ in 0..2 {
            let (store, index, mut chain, spec) = started();
            let mut w = store.writer().unwrap();
            let mut f = index.follower().unwrap();
            let other = taxed(2);
            other.put(&mut chain);
            feed(&mut w, &mut f, &chain, &accounts_of(&spec), 10);
            feed(&mut w, &mut f, &chain, &accounts_of(&other), 11);
            for slot in 12..15 {
                feed(&mut w, &mut f, &chain, &[spec.key], slot);
                numbers.push(state(&index, &spec.key).moment());
            }
            numbers.push(state(&index, &other.key).moment());
        }
        assert!(!numbers.contains(&0));
        numbers.sort_unstable();
        numbers.dedup();
        assert_eq!(numbers.len(), 8);
    }

    /// **What was not worked out on the writer's thread is read**: a pool
    /// opened by the reader that reached it asleep, and a stand-in for it.
    /// A state kept because its account is refused keeps its number, its
    /// pool and its accounts being the last state's.
    #[test]
    fn a_pool_woken_is_read_and_a_state_kept_keeps_its_number() {
        let (store, index, mut chain, spec) = started();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        feed(&mut w, &mut f, &chain, &accounts_of(&spec), 10);
        let held = state(&index, &spec.key);
        let worth = pays(&held);

        // Refused: the last state, with the refusal.
        chain.put(
            spec.key,
            dad_testkit::accounts::account(
                dad_testkit::vaults::PROGRAM,
                vec![9; dad_testkit::vaults::LEN],
                1,
            ),
        );
        feed(&mut w, &mut f, &chain, &[spec.key], 11);
        let kept = state(&index, &spec.key);
        assert!(!Arc::ptr_eq(&held, &kept));
        assert!(matches!(kept.status, Status::Refused(_)));
        assert!(Arc::ptr_eq(&held.pool, &kept.pool) && Arc::ptr_eq(&held.bound, &kept.bound));
        assert_eq!((kept.moment(), pays(&kept)), (held.moment(), worth));
        // And no longer than the last one's.
        chain.put(mint(1), fee(1_000).account());
        feed(&mut w, &mut f, &chain, &[mint(1)], 12);
        assert_eq!((kept.moment(), held.moment()), (0, 0));

        // Asleep, then woken.
        spec.put(&mut chain);
        feed(&mut w, &mut f, &chain, &accounts_of(&spec), 13);
        assert_ne!(state(&index, &spec.key).moment(), 0);
        let at = index.pools.get(0).unwrap();
        sleep(&mut f, &index, 0);
        assert!(at.load().is_none());
        let woken = index.held_at(0, None, false).unwrap();
        assert_eq!(woken.key, spec.key);
        assert_eq!(woken.status, Status::Trades);
        assert_eq!(woken.moment(), 0);
        assert!(pays(&woken) > 0);
    }

    /// How a pool of [`Reader`] works out.
    #[derive(Clone, Copy, PartialEq)]
    enum Works {
        /// An account that is none of its reads.
        Strays,
        /// Nothing, of nine configs it reads.
        Many,
    }

    /// The kit's pools of vaults, one reading past its list as it works
    /// out, the other with nine live accounts in its list.
    struct Reader(Works);

    static STRAYS: Reader = Reader(Works::Strays);
    static MANY: Reader = Reader(Works::Many);

    /// The nine live accounts: sysvars.
    fn sysvar(n: u8) -> Address {
        Address::new_from_array([0xA0 + n; 32])
    }

    struct ReaderPool {
        inner: Arc<dyn Pool>,
        works: Works,
    }

    impl Pool for ReaderPool {
        fn info(&self) -> &'static Info {
            self.inner.info()
        }
        fn key(&self) -> Address {
            self.inner.key()
        }
        fn pair(&self) -> Pair {
            self.inner.pair()
        }
        fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
            let mut reads = self.inner.reads(input, walk, accounts);
            if self.works == Works::Many {
                reads.extend((0..9).map(sysvar));
            }
            reads
        }
        fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
            self.inner.quote(q)
        }
        fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
            self.inner.at_spot(q)
        }
        fn leg(
            &self,
            req: &LegReq,
            accounts: &dyn Accounts,
            clock: &Clock,
        ) -> Result<Leg, Decline> {
            self.inner.leg(req, accounts, clock)
        }
        fn work_out(&mut self, accounts: &dyn Accounts) {
            if self.works == Works::Strays {
                accounts.get(&sysvar(0));
            }
        }
    }

    impl Venue for Reader {
        fn info(&self) -> &'static Info {
            KIT_VAULTS.info()
        }
        fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
            KIT_VAULTS.names(role, data)
        }
        fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
            KIT_VAULTS.trading(role, data)
        }
        fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
            let inner = KIT_VAULTS.open(at, accounts)?;
            Ok(Arc::new(ReaderPool {
                inner,
                works: self.0,
            }))
        }
        fn row(&self) -> Row {
            KIT_VAULTS.row()
        }
    }

    /// **A pool that reads outside its list as it works out leaves its
    /// state no number**, and so does a list of more live accounts than a
    /// state names; one live account less has one.
    #[test]
    fn a_read_outside_the_list_or_a_list_too_long_leaves_no_number() {
        for (venue, sysvars) in [(&STRAYS, 9), (&MANY, 9), (&MANY, 8)] {
            let registry = Arc::new(Registry::new([venue as &'static dyn Venue]).unwrap());
            let (store, index, _) = parts_of(&IndexSettings::default(), None, registry);
            let mut w = store.writer().unwrap();
            let mut f = index.follower().unwrap();
            let mut chain = Chain::new();
            let spec = VaultsSpec::new(pool_key(1), mint(1), mint(2), [1_000, 1_000]);
            spec.put(&mut chain);
            let mut keys = accounts_of(&spec);
            // Those not a sysvar's are read by value.
            for n in 0..9 {
                let owner = if n < sysvars {
                    crate::bound::SYSVAR_OWNER
                } else {
                    Address::default()
                };
                chain.put(
                    sysvar(n),
                    dad_testkit::accounts::account(owner, vec![1; 8], 1),
                );
                keys.push(sysvar(n));
            }
            // Wanted once the pool is held, then written.
            feed(&mut w, &mut f, &chain, &keys, 10);
            feed(&mut w, &mut f, &chain, &keys, 11);
            feed(&mut w, &mut f, &chain, &keys[..1], 12);
            let held = state(&index, &spec.key);
            let lives = held
                .bound
                .iter()
                .filter(|b| matches!(b.bind, Bind::Live(_)))
                .count();
            if venue.0 == Works::Many {
                assert_eq!(lives, usize::from(sysvars));
                assert_eq!(held.moment() != 0, sysvars == 8);
            } else {
                assert_eq!(held.moment(), 0);
            }
        }
    }

    /// **A reader that sees a live account moved sees its state's number
    /// gone**, whichever way the two threads meet: while the writer moves
    /// a mint's fee and publishes the pool again, readers that read the
    /// mint through the state, and find another than the one it was worked
    /// out on, are answered no number from then on; and a state that
    /// answers its number pays what it was worked out to.
    #[test]
    fn a_reader_that_sees_an_account_moved_sees_no_number() {
        let (store, index, mut chain, spec) = started();
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        feed(&mut w, &mut f, &chain, &accounts_of(&spec), 10);
        let done = std::sync::atomic::AtomicBool::new(false);
        let looked = AtomicU64::new(0);
        std::thread::scope(|s| {
            let readers: Vec<_> = (0..3)
                .map(|_| {
                    s.spawn(|| {
                        while !done.load(Ordering::Relaxed) {
                            let state = state(&index, &spec.key);
                            // Moved when it was first looked at: not one
                            // whose account is known.
                            let built = state.get(&mint(1));
                            if state.moment() == 0 {
                                continue;
                            }
                            for _ in 0..64 {
                                let now = state.get(&mint(1));
                                if now != built {
                                    looked.fetch_add(1, Ordering::Relaxed);
                                    assert_eq!(state.moment(), 0, "moved under its number");
                                    break;
                                }
                            }
                        }
                    })
                })
                .collect();
            let mut slot = 11;
            for n in 0..20_000u64 {
                chain.put(mint(1), fee((n % 900) as u16 + 1).account());
                feed(&mut w, &mut f, &chain, &[mint(1)], slot);
                feed(&mut w, &mut f, &chain, &[spec.state.base_vault], slot + 1);
                slot += 2;
            }
            done.store(true, Ordering::Relaxed);
            for reader in readers {
                reader.join().unwrap();
            }
        });
        let looked = looked.load(Ordering::Relaxed);
        assert!(looked > 100, "{looked} moves were seen");
    }

    /// A mint's account moves by its supply alone, by its bytes, its owner,
    /// coming or going; a config's eight bytes are not a supply; the same
    /// account is no move, nor one of other lamports.
    #[test]
    fn only_a_mints_supply_is_a_move_of_its_own_kind() {
        let live = |account: &dad_venue::Account| Live {
            held: Held::Present(account.clone()),
            slot: 3,
            since: 3,
            came: 3,
        };
        let a = fee(100);
        let mut b = a;
        b.supply += 1;
        let (a, b) = (a.account(), b.account());
        let of = |was: &Live, now: &Live, mint| moves(Some(was), now, mint, false);
        assert_eq!(of(&live(&a), &live(&a), true), None);
        assert_eq!(of(&live(&a), &live(&b), true), Some(SUPPLY));
        assert_eq!(of(&live(&a), &live(&b), false), Some(ACCOUNT));
        let other = live(&fee(101).account());
        assert_eq!(of(&live(&a), &other, true), Some(ACCOUNT));
        let owned = dad_venue::Account {
            owner: TOKEN_PROGRAM,
            ..b.clone()
        };
        assert_eq!(of(&live(&a), &live(&owned), true), Some(ACCOUNT));
        // Lamports sent to it are nothing of it.
        for (account, moved) in [(&a, None), (&b, Some(SUPPLY))] {
            let funded = dad_venue::Account {
                lamports: account.lamports + 1,
                ..account.clone()
            };
            assert_eq!(of(&live(&a), &live(&funded), true), moved);
        }
        // The same owner's bytes that read as no mint.
        let none = |byte: u8| {
            let mut data = vec![0; 82];
            data[40] = byte;
            live(&dad_testkit::accounts::account(TOKEN_PROGRAM, data, 1))
        };
        assert_eq!(of(&none(1), &none(2), true), Some(ACCOUNT));
        let absent = Live {
            held: Held::Absent,
            slot: 4,
            since: 4,
            came: 4,
        };
        assert_eq!(of(&absent, &absent, false), None);
        assert_eq!(of(&absent, &Live::NOT_HELD, false), Some(ACCOUNT));
        assert_eq!(of(&live(&a), &absent, true), Some(ACCOUNT));
        assert_eq!(moves(None, &absent, true, false), Some(ACCOUNT));
        // A token account pools only pay into: its balance is nothing of
        // it, that it takes no more is.
        let vault = |amount: u64, state: u8| {
            let mut data = vec![7u8; 165];
            data[64..72].copy_from_slice(&amount.to_le_bytes());
            data[108] = state;
            live(&dad_testkit::accounts::account(TOKEN_PROGRAM, data, 1))
        };
        let (a, b, frozen) = (vault(5, 1), vault(9, 1), vault(9, 2));
        assert_eq!(moves(Some(&a), &b, false, true), None);
        assert_eq!(moves(Some(&a), &b, false, false), Some(ACCOUNT));
        assert_eq!(moves(Some(&a), &frozen, false, true), Some(ACCOUNT));
        assert_eq!(moves(Some(&none(1)), &none(2), false, true), Some(ACCOUNT));
    }
}
