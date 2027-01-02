//! **The trades a feed shows, and the queue they wait in**
//! (`selfcheck.queue`).
//!
//! With no decoder, a trade is **an instruction of a venue's program, in
//! a transaction that succeeded, that its module says is a swap by its
//! data** ([`trades`], `Venue::is_swap`): a fee claim, a liquidity
//! change, a creation or an event the program logs to itself is not one,
//! whatever tokens it moved. Each is taken with its accounts, each once in
//! their order, and the mints of the transaction's token balances: what a
//! pool is found from.
//!
//! A trade is **sampled** ([`sampled`]) by its transaction's signature, one
//! in `selfcheck.sample` (16) of every transaction: the same transaction is
//! sampled or not wherever it is seen, and the sample is of every trade,
//! routable or not, so that a share counted on it is the chain's.
//!
//! The writer's thread ([`Intake`]) hands the trades to the self-check's
//! own thread through a **bounded queue** ([`Queue`]), a fixed part of the ledger of
//! bytes: a trade with no room is dropped and counted, never waited for,
//! and a share of drops over 1 % of the trades offered lately is what
//! `selfcheck_dropping` says ([`Queue::dropping`]).

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use dad_budget::{Bound, Ledger, PartId, PartSpec, Tier};
use dad_source::{BalanceWrite, TxSeen};
use dad_venue::info::VenueId;
use dad_venue::{Address, Registry, Role, Venue};

/// **The most bytes the queue holds**: 4,096 trades of 512 bytes.
pub const QUEUE_BYTES: u64 = 4_096 * 512;

/// **The part the queue is**: fixed.
pub const PART: PartSpec = PartSpec {
    name: "selfcheck.queue",
    tier: Tier::Fixed,
    bound: Bound::Bytes(QUEUE_BYTES),
};

/// What a trade is counted at beside its addresses: its fields, and the
/// three lists' heads.
pub const TRADE_BYTES: u64 = 184;

/// The most accounts of an instruction a trade keeps: a swap names a few
/// dozen at most.
pub const ACCOUNTS_MOST: usize = 64;

/// The most mints of a transaction's balances a trade keeps.
pub const MINTS_MOST: usize = 16;

/// **The trades offered over which drops are counted**, the last two such
/// windows: a share of drops over [`DROPPING_BPS`] of them is dropping.
pub const DROP_WINDOW: u64 = 4_096;

/// One in a hundred: what `selfcheck_dropping` is said over.
pub const DROPPING_BPS: u64 = 100;

/// **A trade, as the self-check sees one** with no decoder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trade {
    /// The venue whose program ran it.
    pub venue: VenueId,
    pub slot: u64,
    /// The first bytes of its transaction's signature.
    pub signature: [u8; 8],
    /// Whether it is in the sample ([`sampled`]).
    pub sampled: bool,
    /// The instruction's accounts, each once, in their order.
    pub accounts: Vec<Address>,
    /// The mints of the transaction's token balances, each once.
    pub mints: Vec<Address>,
    /// Of `accounts`, the token accounts the transaction left with
    /// nothing in them.
    pub emptied: Vec<Address>,
    /// The pool, where the swap does not write it.
    pub unwritten: Option<Box<Unwritten>>,
}

/// **The pool of a swap that does not write it**, as the instruction names
/// it ([`Venue::unwritten`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unwritten {
    pub pool: Address,
    /// The two mints of its pair.
    pub mints: [Address; 2],
}

impl Trade {
    /// What it is counted at in the queue.
    pub fn bytes(&self) -> u64 {
        let unwritten = self.unwritten.as_ref().map_or(0, |_| 3);
        let keys = self.accounts.len() + self.mints.len() + self.emptied.len() + unwritten;
        TRADE_BYTES + 32 * keys as u64
    }
}

/// **Whether the transaction of `signature` is in the sample** of one in
/// `every`: by its first eight bytes, which a signature draws at random.
pub fn sampled(signature: &[u8; 64], every: u32) -> bool {
    let mut first = [0u8; 8];
    first.copy_from_slice(&signature[..8]);
    u64::from_le_bytes(first) % u64::from(every.max(1)) == 0
}

/// **The trades of `tx`** (see the [module](self)): none for a
/// transaction that failed.
pub fn trades(tx: &TxSeen, registry: &Registry, every: u32) -> Vec<Trade> {
    let mut out = Vec::new();
    cut(tx, every, |p| registry.by_program(p), &mut out);
    out
}

/// The trades of `tx` written into `out`, each venue found by its
/// program with `venue_of`. Allocates nothing for a transaction with no
/// swap of a venue.
fn cut<'r>(
    tx: &TxSeen,
    every: u32,
    venue_of: impl Fn(&Address) -> Option<&'r dyn Venue>,
    out: &mut Vec<Trade>,
) {
    if !tx.ok {
        return;
    }
    let key = |at: u8| tx.keys.get(usize::from(at)).copied();
    let mut mints: Option<Vec<Address>> = None;
    for ix in &tx.instructions {
        let Some(venue) = key(ix.program).and_then(|p| venue_of(&p)) else {
            continue;
        };
        if !venue.is_swap(&ix.data) {
            continue;
        }
        let mints = mints.get_or_insert_with(|| {
            let mut mints: Vec<Address> = Vec::new();
            for b in &tx.balances {
                if !mints.contains(&b.mint) && mints.len() < MINTS_MOST {
                    mints.push(b.mint);
                }
            }
            mints
        });
        let mut accounts = Vec::with_capacity(ix.accounts.len().min(ACCOUNTS_MOST));
        for k in ix.accounts.iter().filter_map(|a| key(*a)) {
            if !accounts.contains(&k) && accounts.len() < ACCOUNTS_MOST {
                accounts.push(k);
            }
        }
        let empty = |b: &&BalanceWrite| b.amount == 0 && accounts.contains(&b.account);
        let emptied = (tx.balances.iter().filter(empty))
            .map(|b| b.account)
            .collect();
        let mut signature = [0u8; 8];
        signature.copy_from_slice(&tx.signature[..8]);
        let at = |place: usize| ix.accounts.get(place).and_then(|a| key(*a));
        let unwritten = venue.unwritten().and_then(|[pool, a, b]| {
            Some(Box::new(Unwritten {
                pool: at(pool)?,
                mints: [at(a)?, at(b)?],
            }))
        });
        out.push(Trade {
            venue: venue.info().id,
            slot: tx.slot,
            signature,
            sampled: sampled(&tx.signature, every),
            accounts,
            mints: mints.clone(),
            emptied,
            unwritten,
        });
    }
}

/// **What the writer's thread does for the check**, within the time of a
/// write: each transaction cut into its trades and offered to the queue;
/// each write of a venue's pool told by its slot. Each venue is found by
/// its program, or by its pools' owner, in a table sorted once, not by a
/// walk of the registry.
pub struct Intake {
    registry: Arc<Registry>,
    every: u32,
    queue: Arc<Queue>,
    /// Each venue's program, and the venue's place, in the order of the
    /// programs.
    programs: Vec<(Address, usize)>,
    /// The programs that own each venue's pools, and the venue's place, in
    /// the order of the programs: one that owns two venues' pools, twice.
    owners: Vec<(Address, usize)>,
    /// Each venue's last slot a pool of it was written at, by its place.
    written: Box<[AtomicU64]>,
}

impl Intake {
    /// The intake of the venues of `registry`, one transaction in `every`
    /// in the sample, offering to `queue`.
    pub fn new(registry: Arc<Registry>, every: u32, queue: Arc<Queue>) -> Intake {
        let mut programs: Vec<(Address, usize)> = registry
            .venues()
            .iter()
            .enumerate()
            .map(|(place, v)| (v.info().program, place))
            .collect();
        programs.sort_by(|a, b| a.0.as_ref().cmp(b.0.as_ref()));
        programs.dedup_by(|a, b| a.0 == b.0);
        let mut owners: Vec<(Address, usize)> = registry
            .venues()
            .iter()
            .enumerate()
            .flat_map(|(place, v)| v.info().pool_owners().map(move |owner| (owner, place)))
            .collect();
        owners.sort_by(|a, b| a.0.as_ref().cmp(b.0.as_ref()).then(a.1.cmp(&b.1)));
        owners.dedup();
        let written = (0..registry.len()).map(|_| AtomicU64::new(0)).collect();
        Intake {
            registry,
            every,
            queue,
            programs,
            owners,
            written,
        }
    }

    /// The place of the venue whose program is `program`.
    pub fn place(&self, program: &Address) -> Option<usize> {
        self.programs
            .binary_search_by(|(p, _)| p.as_ref().cmp(program.as_ref()))
            .ok()
            .map(|at| self.programs[at].1)
    }

    /// The queue it offers to.
    pub fn queue(&self) -> &Arc<Queue> {
        &self.queue
    }

    /// **A transaction the feed streamed**: each of its trades offered.
    /// Nothing is allocated for one with no swap of a venue.
    pub fn transaction(&self, tx: &TxSeen) {
        let venues = self.registry.venues();
        let mut trades = Vec::new();
        cut(
            tx,
            self.every,
            |p| self.place(p).map(|at| venues[at]),
            &mut trades,
        );
        for trade in trades {
            self.queue.offer(trade);
        }
    }

    /// **A write of the account of `owner` with `data`, at `slot`**: told
    /// where a venue whose pools `owner` owns says it is one of them.
    pub fn written(&self, owner: &Address, data: &[u8], slot: u64) {
        let from = self
            .owners
            .partition_point(|(of, _)| of.as_ref() < owner.as_ref());
        for (_, place) in self.owners[from..].iter().take_while(|(of, _)| of == owner) {
            if self.registry.venues()[*place].info().role(owner, data) == Some(Role::Pool) {
                self.written[*place].fetch_max(slot, Ordering::Relaxed);
            }
        }
    }

    /// The last slot a pool of the venue at `place` was written at; 0 for
    /// none.
    pub fn last_written(&self, place: usize) -> u64 {
        self.written
            .get(place)
            .map_or(0, |s| s.load(Ordering::Relaxed))
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// **What the queue did.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QueueStats {
    /// Trades in it now, and their bytes; the most bytes.
    pub held: u64,
    pub bytes: u64,
    pub bound: u64,
    /// Trades offered, and those dropped for want of room.
    pub offered: u64,
    pub dropped: u64,
}

#[derive(Default)]
struct Held {
    trades: VecDeque<Trade>,
    bytes: u64,
    stats: QueueStats,
    /// Offered and dropped in the window that runs, and the one before.
    window: (u64, u64),
    last: (u64, u64),
    closed: bool,
}

/// **The queue of trades** (see the [module](self)).
pub struct Queue {
    ledger: Arc<Ledger>,
    part: PartId,
    held: Mutex<Held>,
    ready: Condvar,
}

impl Queue {
    /// A queue counted in the part `part` of `ledger` ([`PART`]).
    pub fn new(ledger: Arc<Ledger>, part: PartId) -> Queue {
        Queue {
            ledger,
            part,
            held: Mutex::new(Held::default()),
            ready: Condvar::new(),
        }
    }

    /// **Offers a trade**: kept where there is room, else dropped and
    /// counted. Never waits.
    pub fn offer(&self, trade: Trade) -> bool {
        let bytes = trade.bytes();
        let mut held = lock(&self.held);
        held.stats.offered += 1;
        held.window.0 += 1;
        let kept = held.bytes + bytes <= self.ledger.bound(self.part);
        if kept {
            held.bytes += bytes;
            held.trades.push_back(trade);
            self.ledger.charge(self.part, 1, bytes);
        } else {
            held.stats.dropped += 1;
            held.window.1 += 1;
        }
        if held.window.0 >= DROP_WINDOW {
            held.last = held.window;
            held.window = (0, 0);
        }
        drop(held);
        if kept {
            self.ready.notify_one();
        }
        kept
    }

    /// **The next trade**, waited for `wait` at most (not at all for
    /// none); `None` where none came, or the queue is closed.
    pub fn next(&self, wait: Duration) -> Option<Trade> {
        let mut held = lock(&self.held);
        if held.trades.is_empty() && !held.closed && !wait.is_zero() {
            held = self
                .ready
                .wait_timeout(held, wait)
                .unwrap_or_else(PoisonError::into_inner)
                .0;
        }
        let trade = held.trades.pop_front()?;
        let bytes = trade.bytes();
        held.bytes -= bytes;
        self.ledger.credit(self.part, 1, bytes);
        Some(trade)
    }

    /// Closes it: who waits for a trade is woken.
    pub fn close(&self) {
        lock(&self.held).closed = true;
        self.ready.notify_all();
    }

    /// **Whether more than one trade in a hundred offered lately was
    /// dropped**: over the window that runs and the one before.
    pub fn dropping(&self) -> bool {
        let held = lock(&self.held);
        let offered = held.window.0 + held.last.0;
        let dropped = held.window.1 + held.last.1;
        dropped * 10_000 > offered * DROPPING_BPS
    }

    /// What it holds, and did.
    pub fn stats(&self) -> QueueStats {
        let held = lock(&self.held);
        QueueStats {
            held: held.trades.len() as u64,
            bytes: held.bytes,
            bound: self.ledger.bound(self.part),
            ..held.stats
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use dad_source::{BalanceWrite, IxSeen};
    use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WRAPPED};
    use dad_venue::Venue;

    const TOKEN: Address = Address::new_from_array([6; 32]);

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn registry() -> Registry {
        Registry::new([&KIT_CURVE as &dyn Venue, &KIT_VAULTS]).unwrap()
    }

    fn ix(
        program: u8,
        accounts: &[u8],
        data: &[u8],
        outer: u16,
        inner: Option<u16>,
        h: u32,
    ) -> IxSeen {
        IxSeen {
            program,
            accounts: accounts.to_vec(),
            data: data.to_vec(),
            outer,
            inner,
            stack_height: Some(h),
        }
    }

    /// A transaction of keys: 0 the payer, 1 the vaults' program, 2 the
    /// token program, 3 the curve's program, 4 a pool, 5 a vault, 6 the
    /// other program, 7 a mint.
    fn tx(instructions: Vec<IxSeen>, ok: bool, signature: [u8; 64]) -> TxSeen {
        TxSeen {
            signature,
            slot: 77,
            index: 0,
            ok,
            keys: vec![
                key(1),
                KIT_VAULTS.info().program,
                TOKEN,
                KIT_CURVE.info().program,
                key(4),
                key(5),
                key(9),
                key(7),
            ],
            writable: vec![true; 8],
            signers: None,
            instructions,
            balances: vec![BalanceWrite {
                account: key(5),
                mint: key(7),
                wallet: key(4),
                token_program: TOKEN,
                amount: 5,
                before: Some(6),
                slot: 77,
                tx_index: 0,
            }],
        }
    }

    /// **A trade is a swap its module states**: a swap at the top, and
    /// one a router's program called, are trades; an instruction of a
    /// venue that is no swap (a fee claimed, under which tokens moved), an
    /// instruction of no venue, and any instruction of a transaction that
    /// failed are not.
    ///
    /// Red (any instruction of a venue that moved tokens a trade): the fee
    /// claim is one.
    #[test]
    fn a_trade_is_a_swap_its_module_states() {
        let registry = registry();
        let claim = [7u8, 1, 2, 3];
        assert!(!KIT_VAULTS.is_swap(&claim));
        let swap = vec![
            ix(1, &[4, 5, 4, 7], &[0], 0, None, 1),
            ix(2, &[5, 0], &[3, 1], 0, Some(0), 2),
            // A fee claimed from the pool's vault: tokens move, no swap.
            ix(1, &[5, 0], &claim, 1, None, 1),
            ix(2, &[5, 0], &[3, 1], 1, Some(0), 2),
            // Another program's instruction.
            ix(6, &[0], &[0], 2, None, 1),
        ];
        let trades = trades(&tx(swap.clone(), true, [0; 64]), &registry, 16);
        assert_eq!(trades.len(), 1, "{trades:?}");
        let t = &trades[0];
        assert_eq!(t.venue, KIT_VAULTS.info().id);
        assert_eq!(t.accounts, [key(4), key(5), key(7)], "each once, in order");
        assert_eq!(t.mints, [key(7)]);
        assert!(t.sampled);
        assert!(t.emptied.is_empty(), "five tokens left in it");
        let mut emptying = tx(swap.clone(), true, [0; 64]);
        emptying.balances[0].amount = 0;
        assert_eq!(super::trades(&emptying, &registry, 16)[0].emptied, [key(5)]);
        assert!(super::trades(&tx(swap, false, [0; 64]), &registry, 16).is_empty());

        // A sale on the curve a router's program called, inner.
        let routed = vec![
            ix(6, &[0], &[1], 0, None, 1),
            ix(3, &[4, 7], &[2], 0, Some(0), 2),
            ix(2, &[5, 0], &[12], 0, Some(1), 3),
        ];
        let trades = super::trades(&tx(routed, true, [1; 64]), &registry, 16);
        assert_eq!(trades.len(), 1);
        assert_eq!(trades[0].venue, KIT_CURVE.info().id);
        assert!(!trades[0].sampled, "1 in 16 by the signature");
    }

    /// The kit's vaults, their swaps told by the length of their data and
    /// its last byte.
    struct LastByte;

    impl Venue for LastByte {
        fn info(&self) -> &'static dad_venue::Info {
            KIT_VAULTS.info()
        }

        fn is_swap(&self, data: &[u8]) -> bool {
            matches!(data, [_, _, 9])
        }

        fn open(
            &self,
            at: &dad_venue::Candidate,
            accounts: &dyn dad_venue::Accounts,
        ) -> Result<Arc<dyn dad_venue::Pool>, dad_venue::Refusal> {
            KIT_VAULTS.open(at, accounts)
        }

        fn row(&self) -> dad_venue::Row {
            KIT_VAULTS.row()
        }
    }

    /// **A swap is what its module says of the whole data**: of a module
    /// that tells its own by their length and last byte, whatever they
    /// start with, such an instruction is a trade; one of another length,
    /// of another last byte, or that starts as a swap of the kit's vaults is
    /// not.
    ///
    /// Red (the first bytes alone asked): no trade.
    #[test]
    fn a_trade_is_what_its_module_says_of_the_whole_data() {
        let registry = Registry::new([&LastByte as &dyn Venue]).unwrap();
        let swaps = |data: &[u8]| {
            let of = vec![ix(1, &[4, 5], data, 0, None, 1)];
            trades(&tx(of, true, [0; 64]), &registry, 16).len()
        };
        assert_eq!((swaps(&[1, 2, 9]), swaps(&[0, 0, 9])), (1, 1));
        for data in [&[1, 2, 3][..], &[1, 9], &[0], &[]] {
            assert!(!LastByte.is_swap(data));
            assert_eq!(swaps(data), 0, "{data:?}");
        }
    }

    /// **The intake finds a venue by its program, offers the trades of a
    /// transaction, and keeps the slot of the last write of each venue's
    /// pools**; a write of an account that is no pool is not told.
    #[test]
    fn the_intake_offers_trades_and_keeps_the_last_pool_write() {
        let registry = Arc::new(registry());
        let (ledger, ids) = Ledger::new(None, &[PART]).unwrap();
        let queue = Arc::new(Queue::new(Arc::new(ledger), ids[0]));
        let intake = Intake::new(registry, 16, queue.clone());
        assert_eq!(intake.place(&KIT_VAULTS.info().program), Some(1));
        assert_eq!(intake.place(&KIT_CURVE.info().program), Some(0));
        assert_eq!(intake.place(&key(9)), None);
        intake.transaction(&tx(vec![ix(1, &[4], &[1], 0, None, 1)], true, [0; 64]));
        assert_eq!(queue.stats().offered, 1);
        let pool = dad_testkit::vaults::VaultsSpec::new(key(4), key(7), key(8), [1, 1]);
        let account = pool.account();
        intake.written(&account.owner, &account.data, 30);
        intake.written(&account.owner, &account.data, 20);
        intake.written(&account.owner, &[1, 2, 3], 40);
        assert_eq!((intake.last_written(1), intake.last_written(0)), (30, 0));
    }

    /// **A write is told to every venue whose pools its owner owns**, the
    /// program its swap calls or not: a venue reached through a wrapper,
    /// alone and beside another whose pools the same program owns.
    ///
    /// Red before: the owner was looked for among the programs the swaps
    /// call, and the venue of the wrapper was never told.
    #[test]
    fn a_write_is_told_to_the_venues_whose_pools_its_owner_owns() {
        let pool = dad_testkit::vaults::VaultsSpec::new(key(4), key(7), key(8), [1, 1]).account();
        let told = |venues: Vec<&'static dyn Venue>| {
            let (ledger, ids) = Ledger::new(None, &[PART]).unwrap();
            let queue = Arc::new(Queue::new(Arc::new(ledger), ids[0]));
            let many = venues.len();
            let intake = Intake::new(Arc::new(Registry::new(venues).unwrap()), 16, queue);
            intake.written(&pool.owner, &pool.data, 30);
            intake.written(&pool.owner, &[1, 2, 3], 40);
            intake.written(&dad_testkit::wrapped::WRAPPER, &pool.data, 50);
            (0..many)
                .map(|place| intake.last_written(place))
                .collect::<Vec<_>>()
        };
        assert_eq!(told(vec![&KIT_CURVE, &KIT_WRAPPED]), [0, 30]);
        assert_eq!(
            told(vec![&KIT_WRAPPED, &KIT_CURVE, &KIT_VAULTS]),
            [30, 0, 30]
        );
    }

    /// **The sample is one in `every` by the signature**, whatever else.
    #[test]
    fn one_transaction_in_every_is_sampled() {
        let mut n = 0;
        for i in 0..1_600u32 {
            let mut s = [0u8; 64];
            s[..4].copy_from_slice(&i.wrapping_mul(2_654_435_761).to_le_bytes());
            s[4..8].copy_from_slice(&i.to_le_bytes());
            n += u32::from(sampled(&s, 16));
        }
        assert!((60..=140).contains(&n), "{n}");
        assert!(sampled(&[0; 64], 1) && sampled(&[3; 64], 1));
    }

    /// **The queue holds its bound, drops what has no room and counts
    /// it, and says it drops past one in a hundred.**
    #[test]
    fn the_queue_drops_past_its_bound_and_says_so() {
        let part = PartSpec {
            bound: Bound::Bytes(10 * (TRADE_BYTES + 64)),
            ..PART
        };
        let (ledger, ids) = Ledger::new(None, &[part]).unwrap();
        let queue = Queue::new(Arc::new(ledger), ids[0]);
        let trade = Trade {
            venue: KIT_VAULTS.info().id,
            slot: 1,
            signature: [0; 8],
            sampled: true,
            accounts: vec![key(1)],
            mints: vec![key(2)],
            emptied: Vec::new(),
            unwritten: None,
        };
        for _ in 0..1_000 {
            queue.offer(trade.clone());
            let _ = queue.next(Duration::ZERO);
        }
        assert!(!queue.dropping());
        for _ in 0..12 {
            queue.offer(trade.clone());
        }
        let s = queue.stats();
        assert_eq!((s.held, s.dropped, s.offered), (10, 2, 1_012));
        assert!(s.bytes <= s.bound);
        assert!(!queue.dropping(), "two in 1,012");
        for _ in 0..20 {
            queue.offer(trade.clone());
        }
        assert!(queue.dropping(), "22 in 1,032");
        assert_eq!(queue.next(Duration::ZERO), Some(trade));
        queue.close();
        assert!(queue.next(Duration::from_secs(5)).is_some(), "what it held");
    }
}
