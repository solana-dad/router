//! **A made-up node**, and a feed a test says each word of.
//!
//! [`Node`] holds what the made-up chain wrote, as a node does: each
//! account at the slot of its last write, the keys each slot's successful
//! transactions wrote, the head. It answers at its head, and makes the
//! faults a test sets: slow answers, a provider limited for a while, calls
//! that fail, a provider down. It counts what it was asked, and how many
//! calls were out at once.
//!
//! [`Hand`] is a feed that pushes what the test hands it, in order, and
//! ends as the test says.

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use dad_source::{
    Abilities, Blockhash, Event, Feed, FeedError, Head, Lane, PoolNote, Pushed, Read, ReadError,
    Reader, Reading, ScanFilter, Sink, Stop, WantCell, Why,
};
use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR};
use dad_venue::{Account, Address};

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the node holds of the chain.
#[derive(Debug, Default)]
struct Held {
    accounts: BTreeMap<Address, (u64, Option<Account>)>,
    written: BTreeMap<u64, Vec<Address>>,
    slots: BTreeSet<u64>,
    head: u64,
    /// The latest block the chain made, where one was said.
    block: Option<dad_source::BlockSeen>,
}

/// How the node answers now.
#[derive(Debug, Default)]
struct Faults {
    /// Every call answers after this.
    slow: Option<Duration>,
    /// No call answers until this many were out at once ([`together`]).
    together: u32,
    /// Every call answers limited, asking to wait so many ms, for so long
    /// from the first call made after it was set (then the end is known).
    limited: Option<(Option<Instant>, Duration, u64)>,
    /// The next calls fail, as many.
    failing: u32,
    /// After this many more answers of accounts, the next `.1` calls fail:
    /// a provider that goes down part way.
    down_after: Option<(u32, u32)>,
    /// The next answer of accounts states a slot this far past the head.
    ahead: u64,
    /// The blocks of these slots fail.
    lost_blocks: BTreeSet<u64>,
    /// Every call of the background lane fails, and every block: a repair
    /// that cannot end, while the requests' own reads are answered.
    background_fails: bool,
    /// The background's calls for any of these fail: accounts a repair has
    /// not come to.
    not_reached: Vec<Address>,
    /// What a transaction run comes to; not offered where none is said.
    runs: Option<dad_source::Simulated>,
}

/// **The made-up node.** See [the module](self).
#[derive(Debug)]
pub struct Node {
    abilities: Abilities,
    held: Mutex<Held>,
    faults: Mutex<Faults>,
    /// Every key asked, in order, and every call.
    asked: Mutex<Vec<Address>>,
    calls: AtomicU32,
    /// Calls out now, and the most at once.
    out: AtomicU32,
    most_out: AtomicU32,
    /// Calls answered limited.
    limited: AtomicU64,
    /// When each key was last answered limited, and the shortest time a
    /// key so answered took to be asked again: of a repair's keys, not the
    /// watched inputs', which their own task asks.
    limited_at: Mutex<BTreeMap<Address, Instant>>,
    soonest_again: Mutex<Option<Duration>>,
    /// Blockhashes asked, and whether they fail.
    hashes: AtomicU64,
    hashes_fail: std::sync::atomic::AtomicBool,
}

impl Node {
    /// A node of `abilities` that holds the kit's reference deploy of the
    /// `swap` program, and nothing of the kit's venues' programs
    /// ([`super::deployed`]).
    pub fn new(abilities: Abilities) -> Arc<Node> {
        let mut held = Held::default();
        for read in super::deployed() {
            held.accounts.insert(read.key, (read.slot, read.account));
        }
        Arc::new(Node {
            abilities,
            held: Mutex::new(held),
            faults: Mutex::default(),
            asked: Mutex::default(),
            calls: AtomicU32::new(0),
            out: AtomicU32::new(0),
            most_out: AtomicU32::new(0),
            limited: AtomicU64::new(0),
            limited_at: Mutex::default(),
            soonest_again: Mutex::default(),
            hashes: AtomicU64::new(0),
            hashes_fail: std::sync::atomic::AtomicBool::new(false),
        })
    }

    /// **The chain wrote `e`**: the node holds it.
    pub fn apply(&self, e: &Event) {
        let mut held = lock(&self.held);
        match e {
            Event::Account(w) => {
                let account = (w.lamports != 0).then(|| Account {
                    data: w.data.clone(),
                    owner: w.owner,
                    lamports: w.lamports,
                });
                let at = held.accounts.entry(w.key).or_insert((w.slot, None));
                if at.0 <= w.slot {
                    *at = (w.slot, account);
                }
            }
            Event::Transaction(tx) if tx.ok => {
                let keys = held.written.entry(tx.slot).or_default();
                for (key, writable) in tx.keys.iter().zip(&tx.writable) {
                    if *writable && !keys.contains(key) {
                        keys.push(*key);
                    }
                }
            }
            Event::Slot(s) => {
                held.slots.insert(s.slot);
                held.head = held.head.max(s.slot);
            }
            Event::Block(b) if held.block.is_none_or(|was| was.height < b.height) => {
                held.block = Some(*b);
            }
            _ => {}
        }
    }

    /// The account the node holds at `key`, and its slot.
    pub fn get(&self, key: &Address) -> Option<(u64, Option<Account>)> {
        lock(&self.held).accounts.get(key).cloned()
    }

    /// Every call answers `delay` late.
    pub fn slow(&self, delay: Duration) {
        lock(&self.faults).slow = Some(delay);
    }

    /// No call answers until `calls` were out at once, or [`TOGETHER`] is
    /// over: a machine slow to make them is waited for, not measured.
    pub fn slow_until(&self, calls: u32) {
        lock(&self.faults).together = calls;
    }

    /// Every call answers limited for `time`, asking to wait `wait_ms`,
    /// from the first call made after this: a router slow to ask meets the
    /// whole of it.
    pub fn limited_for(&self, time: Duration, wait_ms: u64) {
        lock(&self.faults).limited = Some((None, time, wait_ms));
    }

    /// The next `n` calls fail.
    pub fn fail_next(&self, n: u32) {
        lock(&self.faults).failing = n;
    }

    /// After `answers` more answers of accounts, the next `calls` fail.
    pub fn down_after(&self, answers: u32, calls: u32) {
        lock(&self.faults).down_after = Some((answers, calls));
    }

    /// The next answer of accounts states a slot `slots` past the head:
    /// one wrong answer.
    pub fn answer_ahead(&self, slots: u64) {
        lock(&self.faults).ahead = slots;
    }

    /// How often a blockhash was asked.
    pub fn hashes(&self) -> u64 {
        self.hashes.load(Ordering::Relaxed)
    }

    /// Every blockhash asked from now fails (`true`), or is answered.
    pub fn fail_hashes(&self, fail: bool) {
        self.hashes_fail.store(fail, Ordering::Relaxed);
    }

    /// The block of `slot` fails, every time.
    pub fn lose_block(&self, slot: u64) {
        lock(&self.faults).lost_blocks.insert(slot);
    }

    /// Every call of the background lane and every block fails (`true`),
    /// or is answered.
    pub fn fail_background(&self, fail: bool) {
        lock(&self.faults).background_fails = fail;
    }

    /// The background's calls for any of `keys` fail from here on.
    pub fn not_reached(&self, keys: &[Address]) {
        lock(&self.faults).not_reached = keys.to_vec();
    }

    /// A transaction run from here on comes to `ran`.
    pub fn runs(&self, ran: dad_source::Simulated) {
        lock(&self.faults).runs = Some(ran);
    }

    /// A call that fails at once, as a node down does.
    fn down<'a, T: Send + 'a>() -> Reading<'a, T> {
        Box::pin(async { Err(ReadError::Transient("the node is down".to_string())) })
    }

    /// The keys asked so far, in order, each as often as asked.
    pub fn asked(&self) -> Vec<Address> {
        lock(&self.asked).clone()
    }

    /// How often `key` was asked.
    pub fn asked_of(&self, key: &Address) -> usize {
        lock(&self.asked).iter().filter(|k| *k == key).count()
    }

    /// The most calls out at once.
    pub fn most_out(&self) -> u32 {
        self.most_out.load(Ordering::Relaxed)
    }

    pub fn limited(&self) -> u64 {
        self.limited.load(Ordering::Relaxed)
    }

    /// The shortest time a key answered limited took to be asked again.
    pub fn soonest_again(&self) -> Option<Duration> {
        *lock(&self.soonest_again)
    }

    /// `keys` are asked now: how soon after a limited answer, for those
    /// that had one.
    fn asked_again(&self, keys: &[Address], now: Instant) {
        let mut at = lock(&self.limited_at);
        for key in keys {
            if let Some(then) = at.remove(key) {
                let gap = now.duration_since(then);
                let mut soonest = lock(&self.soonest_again);
                *soonest = Some(soonest.map_or(gap, |s| s.min(gap)));
            }
        }
    }

    /// Numbers a call, makes its faults, and answers it from what the node
    /// holds when the answer comes.
    fn answer<'a, T: Send + 'a>(
        &'a self,
        keys: &[Address],
        f: impl FnOnce(&Held) -> Result<T, ReadError> + Send + 'a,
    ) -> Reading<'a, T> {
        let accounts = !keys.is_empty();
        let asked = Instant::now();
        self.asked_again(keys, asked);
        self.calls.fetch_add(1, Ordering::Relaxed);
        let now = self.out.fetch_add(1, Ordering::AcqRel) + 1;
        self.most_out.fetch_max(now, Ordering::AcqRel);
        let (delay, least, refused) = {
            let mut faults = lock(&self.faults);
            let refused = match faults.limited.as_mut() {
                Some((until, time, wait_ms)) => {
                    let until = *until.get_or_insert(asked + *time);
                    (asked < until).then_some(ReadError::Limited { wait_ms: *wait_ms })
                }
                None => None,
            };
            let refused = refused.or_else(|| {
                if faults.failing > 0 {
                    faults.failing -= 1;
                    return Some(ReadError::Transient("the node failed".to_string()));
                }
                None
            });
            (faults.slow, faults.together, refused)
        };
        if matches!(refused, Some(ReadError::Limited { .. })) {
            self.limited.fetch_add(1, Ordering::Relaxed);
            let mut at = lock(&self.limited_at);
            for key in keys
                .iter()
                .filter(|k| ![CLOCK_SYSVAR, RENT_SYSVAR].contains(k))
            {
                at.insert(*key, asked);
            }
        }
        Box::pin(async move {
            if let Some(d) = delay {
                Delay::new(d).await;
            }
            together(&self.most_out, least).await;
            self.out.fetch_sub(1, Ordering::AcqRel);
            if let Some(e) = refused {
                return Err(e);
            }
            if accounts {
                let mut faults = lock(&self.faults);
                if let Some((answers, calls)) = faults.down_after {
                    if answers == 0 {
                        faults.down_after = None;
                        faults.failing = calls;
                        return Err(ReadError::Transient("the node went down".to_string()));
                    }
                    faults.down_after = Some((answers - 1, calls));
                }
            }
            f(&lock(&self.held))
        })
    }
}

impl Reader for Node {
    fn abilities(&self) -> Abilities {
        self.abilities.clone()
    }

    /// Each account at the node's head, or at its own write where that is
    /// later; one the chain never wrote, absent.
    fn accounts<'a>(&'a self, keys: &'a [Address], lane: Lane) -> Reading<'a, Vec<Read>> {
        let not_reached = |f: &Faults| f.not_reached.iter().any(|key| keys.contains(key));
        if lane == Lane::Background
            && (lock(&self.faults).background_fails || not_reached(&lock(&self.faults)))
        {
            return Node::down();
        }
        lock(&self.asked).extend_from_slice(keys);
        let ahead = std::mem::take(&mut lock(&self.faults).ahead);
        self.answer(keys, move |held| {
            Ok(keys
                .iter()
                .map(|key| {
                    let (slot, account) = held.accounts.get(key).cloned().unwrap_or((0, None));
                    Read {
                        key: *key,
                        slot: held.head.max(slot) + ahead,
                        account,
                    }
                })
                .collect())
        })
    }

    fn block_writes<'a>(&'a self, slot: u64) -> Reading<'a, Option<Vec<Address>>> {
        if lock(&self.faults).background_fails {
            return Node::down();
        }
        let lost = lock(&self.faults).lost_blocks.contains(&slot);
        self.answer(&[], move |held| {
            if lost {
                return Err(ReadError::Transient(format!("the block of {slot} is lost")));
            }
            if slot > held.head {
                return Err(ReadError::Transient(format!("{slot} is not a block yet")));
            }
            match held.written.get(&slot) {
                Some(keys) => Ok(Some(keys.clone())),
                None if held.slots.contains(&slot) => Ok(Some(Vec::new())),
                None => Ok(None),
            }
        })
    }

    fn scan<'a>(&'a self, _f: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
        Box::pin(async { Err(ReadError::NotOffered) })
    }

    fn pools_of<'a>(&'a self, _mint: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
        Box::pin(async { Ok(None) })
    }

    /// The hash of the latest block the chain made, where one was said;
    /// not offered otherwise. Counted on its own, beside the calls.
    fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
        self.hashes.fetch_add(1, Ordering::Relaxed);
        let fail = self.hashes_fail.load(Ordering::Relaxed);
        let block = lock(&self.held).block;
        Box::pin(async move {
            match block {
                _ if fail => Err(ReadError::Transient("the node is silent".to_string())),
                Some(b) => Ok(Blockhash {
                    hash: b.blockhash,
                    last_valid_block_height: b.height + crate::tasks::fresh::BLOCKHASH_LIFE,
                    slot: b.slot,
                }),
                None => Err(ReadError::NotOffered),
            }
        })
    }

    fn priority_fees<'a>(&'a self, _accounts: &'a [Address]) -> Reading<'a, Vec<u64>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    fn simulate<'a>(&'a self, _transaction: &'a [u8]) -> Reading<'a, dad_source::Simulated> {
        let runs = lock(&self.faults).runs.clone();
        Box::pin(async move { runs.ok_or(ReadError::NotOffered) })
    }
}

/// The longest a call waits for others to be out with it.
const TOGETHER: Duration = Duration::from_secs(10);

/// Until `most` calls were out at once reaches `least`, or [`TOGETHER`] is
/// over.
async fn together(most: &AtomicU32, least: u32) {
    let until = Instant::now() + TOGETHER;
    while most.load(Ordering::Acquire) < least && Instant::now() < until {
        Delay::new(Duration::from_millis(5)).await;
    }
}

/// **A reader that counts the calls out at once** of the one it wraps:
/// the played provider's. None answers until `least` were.
pub struct Counted<R> {
    pub inner: R,
    out: AtomicU32,
    most: AtomicU32,
    least: u32,
}

impl<R> Counted<R> {
    pub fn new(inner: R, least: u32) -> Counted<R> {
        Counted {
            inner,
            least,
            out: AtomicU32::new(0),
            most: AtomicU32::new(0),
        }
    }

    pub fn most_out(&self) -> u32 {
        self.most.load(Ordering::Relaxed)
    }
}

impl<R: Reader> Counted<R> {
    fn count<'a, T: Send + 'a>(&'a self, r: Reading<'a, T>) -> Reading<'a, T> {
        let now = self.out.fetch_add(1, Ordering::AcqRel) + 1;
        self.most.fetch_max(now, Ordering::AcqRel);
        Box::pin(async move {
            let got = r.await;
            together(&self.most, self.least).await;
            self.out.fetch_sub(1, Ordering::AcqRel);
            got
        })
    }
}

impl<R: Reader> Reader for Counted<R> {
    fn abilities(&self) -> Abilities {
        self.inner.abilities()
    }
    fn accounts<'a>(&'a self, keys: &'a [Address], lane: Lane) -> Reading<'a, Vec<Read>> {
        self.count(self.inner.accounts(keys, lane))
    }
    fn heads<'a>(&'a self, keys: &'a [Address], most: usize) -> Reading<'a, Vec<Head>> {
        self.count(self.inner.heads(keys, most))
    }
    fn block_writes<'a>(&'a self, slot: u64) -> Reading<'a, Option<Vec<Address>>> {
        self.count(self.inner.block_writes(slot))
    }
    fn scan<'a>(&'a self, f: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
        self.inner.scan(f)
    }
    fn pools_of<'a>(&'a self, mint: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
        self.inner.pools_of(mint)
    }
    fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
        self.inner.blockhash()
    }
    fn priority_fees<'a>(&'a self, accounts: &'a [Address]) -> Reading<'a, Vec<u64>> {
        self.inner.priority_fees(accounts)
    }
}

/// A wait, woken by a thread of its own.
struct Delay {
    until: Instant,
    started: bool,
}

impl Delay {
    fn new(d: Duration) -> Delay {
        Delay {
            until: Instant::now() + d,
            started: false,
        }
    }
}

impl Future for Delay {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<()> {
        if Instant::now() >= self.until {
            return Poll::Ready(());
        }
        if !self.started {
            self.started = true;
            let (until, waker): (Instant, Waker) = (self.until, cx.waker().clone());
            std::thread::spawn(move || {
                if let Some(wait) = until.checked_duration_since(Instant::now()) {
                    std::thread::sleep(wait);
                }
                waker.wake();
            });
        }
        Poll::Pending
    }
}

/// What a test hands its feed.
enum Handed {
    Event(Event),
    End(Result<(), FeedError>),
}

/// **A feed that pushes what the test hands it** ([`hand`]), in order,
/// waiting while the router's queue is full; it ends as the test says,
/// or, told to stop, closes its session.
pub struct Hand {
    abilities: Abilities,
    handed: mpsc::Receiver<Handed>,
}

/// **The test's side of a [`Hand`]**, with the node the made-up chain
/// writes.
pub struct Hands {
    handed: mpsc::Sender<Handed>,
    pub node: Arc<Node>,
}

/// A feed of `abilities` the test says each word of, and a node of the
/// same.
pub fn hand(abilities: Abilities) -> (Hand, Hands) {
    let (handed, taken) = mpsc::channel();
    let node = Node::new(abilities.clone());
    (
        Hand {
            abilities,
            handed: taken,
        },
        Hands { handed, node },
    )
}

impl Hands {
    /// The chain wrote `e`, and the feed says it.
    pub fn chain(&self, e: Event) {
        self.node.apply(&e);
        self.say(e);
    }

    /// The chain wrote `e`, and the feed lost it.
    pub fn lose(&self, e: Event) {
        self.node.apply(&e);
    }

    /// The feed says `e` (a session's opening or end, a hole).
    pub fn say(&self, e: Event) {
        let _ = self.handed.send(Handed::Event(e));
    }

    /// Each event of `events`, as [`Hands::chain`].
    pub fn all(&self, events: impl IntoIterator<Item = Event>) {
        for e in events {
            self.chain(e);
        }
    }

    /// The feed's `run` returns `ended`.
    pub fn end(&self, ended: Result<(), FeedError>) {
        let _ = self.handed.send(Handed::End(ended));
    }
}

impl Feed for Hand {
    fn abilities(&self) -> Abilities {
        self.abilities.clone()
    }

    fn run(
        self: Box<Self>,
        _want: Arc<WantCell>,
        mut sink: Box<dyn Sink>,
        stop: Stop,
    ) -> Result<(), FeedError> {
        loop {
            if stop.is_stopped() {
                let _ = sink.push(Event::Closed(Why::Stopped));
                return Ok(());
            }
            match self.handed.recv_timeout(Duration::from_millis(5)) {
                Ok(Handed::Event(mut e)) => loop {
                    match sink.push(e) {
                        Pushed::Taken => break,
                        Pushed::Full(again) => {
                            if stop.sleep(Duration::from_millis(1)) {
                                return Ok(());
                            }
                            e = again;
                        }
                    }
                },
                Ok(Handed::End(ended)) => return ended,
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    stop.sleep(Duration::MAX);
                }
            }
        }
    }
}
