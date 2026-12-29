//! **What the router follows**: the profile.
//!
//! **The full profile** (`profile.kind = full`) follows every venue of
//! the build and every pool the feed brings: accounts by owner, each
//! venue's with the leading bytes and the length its module reads, and
//! the transactions that name a venue's program. Its vaults reach it
//! through those transactions alone: on a feed of record that did not
//! say it streams them it stops the start, named `profile.kind`. Its
//! mints' supplies come the same way, no feed streaming a mint: each
//! burn and mint those transactions' token calls make is put into the
//! mint held (`dad_ingest`). Where a
//! setting said so for the feed (`feed.transactions = true`), which the
//! start cannot check, and the feed keeps pushing accounts of the
//! venues' programs for [`UNSEEN_FOR`] with no transaction, readiness
//! warns `transactions_unseen` ([`Unseen`]).
//!
//! Under the full profile, `profile.mints` and `profile.pools` are
//! allowlists, and the feed is asked for the pools they let in alone
//! (`crate::allow`); under either, `profile.venues` and
//! `profile.exclude_venues` choose the venues of the build.
//!
//! **The light profile** (`profile.kind = light`) follows the coins
//! `profile.mints` names, for a small machine and a small subscription:
//! no account by owner and no venue's transactions. It asks the feed by
//! address, so what the feed does not take nobody streams; the whole of
//! this file is that nothing so held is quoted as if it were followed.
//!
//! - **The chosen coins' pools are looked for from the start**, as a
//!   request for a coin the router never saw looks for them (the cold
//!   path: derived pools, those the directory notes, what the provider
//!   finds, and successors when no market was found), each coin asked
//!   again every [`LOOK_EVERY`] until every pool it can have was looked
//!   at, and again whenever the store let one go. The provider's lookup
//!   and the build's sources are asked of each chosen coin besides,
//!   whatever already routes it, and what they find is read: a pool
//!   derived from the coin's mint routes it, and a request looks up only
//!   a coin nothing routes, so the coin's main pools would never be
//!   found. With them, its pools with each core hub at the fee tiers of
//!   the concentrated venues ([`Venue::tiers`](dad_venue::Venue::tiers)),
//!   the deepest of them: their addresses take both mints and a tier,
//!   and a provider's lookup may name none of them. Again [`LOOK_UP_AGAIN`] after a lookup that answered,
//!   [`LOOK_UP_FAILED`] after one that did not.
//! - **The router is not ready until they are read** (`chosen_unread`):
//!   each chosen coin looked at and looked up, the pools between the core
//!   hubs found, every account they read held; [`LOAD_MOST`] after the
//!   start at the latest. A quote before that is refused, or pays less
//!   than one a few seconds later.
//! - **What is asked of the feed, in this order**: the keys the router's
//!   other tasks ask for; then, coin by coin, the accounts of the chosen
//!   coins (the mint and the derived pools and successors held; each
//!   pool the index lists, every account its state reads, held or not,
//!   and its two mints). Absent candidates are asked for only while a
//!   stopped curve is waiting for its replacement: the first read at
//!   the stop can come before the new pool exists. Then the same of the
//!   coins a request brought that are not chosen, the one asked for last
//!   first. A coin not chosen can take no place from a chosen one. The
//!   order is worked out again when a key comes to the store, when a new
//!   coin is asked for, when a pool's state reads other accounts than it
//!   did (looked at every [`TICK`]: the next array of a price that
//!   walks), and every [`REFRESH`]. Where the feed streams transactions,
//!   those that name a pool of a chosen coin are asked for too.
//! - **What a chosen coin's pool reads and the store does not hold is
//!   read**, with no request asking ([`Light::lacking`]): the pool is
//!   whole in memory as soon as the node answers, followed or not.
//! - **Coins not chosen are [`OTHER_COINS`] at most** (the part
//!   `profile.coins` of the ledger: its size, its bound, what it forgot
//!   to make room): one more lets go of the one asked for longest ago,
//!   and one not asked for [`OTHER_FOR`] is let go. A coin let go leaves the
//!   subscription at once, and its pools are from then on pools the feed
//!   does not follow (below); the store reclaims their rows as it does
//!   any, by age. Nothing is refused because the list is full, and no
//!   answer needs a coin to be in it.
//! - **A key is followed only on the feed's word.** The feed says which
//!   keys of a want it subscribed, after its own ranking and limits
//!   ([`dad_source::Took`]); a key it did not name is followed by
//!   nothing. Once the provider said it applied the subscription
//!   ([`Heard::Answered`]) the key is read once more from the node, at a
//!   slot past the head as it was then: what the chain wrote between the
//!   read that brought the key and the moment the provider applied the
//!   subscription was streamed to nobody. A read that fails, or is of an
//!   earlier slot, is made again every [`READ_AGAIN`] until one is not.
//!   A source that cannot tell when a subscription is taken
//!   ([`Heard::Untold`]) is given [`CONFIRM_AFTER`] instead, then read.
//!   Only then is the key followed; a key the feed drops later is not,
//!   from the feed's word on ([`View`]). Keys the provider never answers
//!   for stay unfollowed, and readiness warns `subscription_unanswered`
//!   after [`UNANSWERED_FOR`].
//! - **A key followed was in every subscription since its read.** The
//!   feed's words are numbered, and so are its subscriptions
//!   ([`dad_source::Took::sent`]). Where more than one subscription lies
//!   between the word the keys followed came from and the feed's present
//!   word, one of them was seen by nobody here and may have left any key
//!   out: a quote follows no key ([`serves`]), and the profile's next
//!   look puts every key back to asked, to be read past the provider's
//!   word again ([`Light::take`]). No time between two subscriptions is
//!   asked of the feed, and none between two looks of the profile.
//! - **A key followed is read a second time**, [`CONFIRM_SLOTS`] slots
//!   after the first at the earliest: the provider's word says its
//!   session's filter changed, not that it already receives the key.
//!   What the second read finds that the feed did not bring is landed
//!   and counted (`profile_keys_repaired_total`).
//! - **A state is followed when every account it reads is, and it is
//!   judged when it is read.** A search under this profile reads the
//!   index through a [`View`]: each state it pins is judged there and
//!   then on the accounts that state reads and its pool's two mints, so
//!   a state that starts to read an account the feed does not follow is
//!   not followed from its first quote, with no list kept beside the
//!   index to go stale. A state that is not followed is served only
//!   while at most [`FRESH_SLOTS`] slots old (its `state_slot`, the
//!   oldest slot among the accounts it holds by value, against the
//!   head); past that it is behind the gate: the search prices nothing
//!   on it and refuses nothing on its word.
//! - **A quote from memory covers the pools so served**
//!   ([`Profile::quote`]): the others are left out, those its search
//!   reads counted (`profile_pools_left_out_total`), and where no route
//!   is left the answer is `reread_gate`. Ranks that hold a pool behind
//!   the gate rank nothing ([`View`]'s `top`): the leg is priced on
//!   every pool of its pair. **A request that may read
//!   brings every such pool of its pair up to date first** ([`reread`]):
//!   [`REREAD_POOLS`] pools a read, `profile.reread_limit` pools a
//!   request (64 by default); where a read
//!   fails or a pool is still behind after it was read the request is
//!   refused (`reread_gate`), and where the pair has more pools behind
//!   than a request reads it is refused by name (`reread_limit`): never
//!   answered on a search that left a pool out.
//! - **A build of routes no quote of its request read** (a pinned plan,
//!   a ticket) reads the pools of its routes behind the gate first, and
//!   is refused `reread_gate` where one is still behind
//!   ([`reread_pools`]).
//! - **A search reads a leg's pools only where the legs after it reach
//!   the other end** (`dad_search`'s route): a pool behind the gate on
//!   a leg no route of the ask can end on is not read, so it is neither
//!   counted nor read for a request, and refuses none. An ask that ends
//!   in a refusal no route explains is searched with every first leg
//!   priced, and the pools that search reads are.
//! - **The pools between the core hubs** (SOL, USDC, USDT against each
//!   other) are looked for at the start ([`hub_pools`]) and read, never
//!   asked of the feed: behind the gate once [`FRESH_SLOTS`] old, they
//!   are read for the requests whose search reaches them, as any pool
//!   the feed does not follow, so that a route `coin → SOL → USDC` has
//!   its second leg. One the store lets go is read again. Of two core
//!   hubs a search reads the [`HUB_POOLS`] deepest pools: the chain has
//!   dozens, nearly all dust, and they alone would be more than a
//!   request reads.
//!
//! A light profile names coins: one that names none, more than
//! [`MOST_COINS`], a hub (a hub's pools are never found from the hub:
//! name the coins traded against it), or pools (`profile.pools`, the full
//! profile's allowlist) stops the start, named. On
//! a feed that streams no transaction it runs, with the warning
//! `feed_without_transactions`. Where accounts of the chosen coins are
//! not in the feed's subscription [`UNTAKEN_FOR`] after they were asked
//! for, readiness warns `chosen_unfollowed` with the counts.

use std::cell::Cell as Slot;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::task::Poll;
use std::time::{Duration, Instant};

use dad_api::{Code, ReadyView, Said, Warning};
use dad_budget::{Bound, PartSpec, Tier};
use dad_cells::Cell;
use dad_index::{Index, IndexPin};
use dad_ingest::{AccountWrite, Ask as Post, Writer};
use dad_metrics::Report;
use dad_search::guard::Limits;
use dad_search::market::{
    Edge, Edges, Held, Looked, Market, MintId, MintInfo, Pinned, Pins, PoolId, Reading, Status,
    HELD, TOP,
};
use dad_search::route::{Answer, Ask, NoAnswer, Scratch, VenueSet, CORE_HUBS};
use dad_source::{Abilities, Event, Heard, Lane, OwnerFilter, PoolNote, ReadError, Took, Want};
use dad_store::{Got, Put};
use dad_token::address::{CLOCK_SYSVAR, RENT_SYSVAR};
use dad_venue::{Address, Clock, Mode, Registry};

use crate::ctx::{Ctx, Task};
use crate::quote::{Asked, Facts};
use crate::settings::{ProfileKind, Settings};
use crate::start::StartError;
use crate::tasks::cold::{land, LANDING_MOST};
use crate::tasks::trial::Served;
use crate::threads::{Signal, Threads};

/// **The most coins a light profile names.**
pub const MOST_COINS: usize = 64;

/// How often the light profile looks at what it follows.
pub const TICK: Duration = Duration::from_millis(250);

/// **A chosen coin not looked at in full is looked for again this
/// often.**
pub const LOOK_EVERY: Duration = Duration::from_secs(1);

/// **What is asked of the feed is worked out again this often**, whatever
/// came: a key the store let go leaves it.
pub const REFRESH: Duration = Duration::from_secs(5);

/// **A source that cannot tell when its subscription is taken is given
/// this long**, then the key is read ([`Heard::Untold`]). A guess, and
/// said to be one: a feed that hears its provider needs none.
pub const CONFIRM_AFTER: Duration = Duration::from_secs(5);

/// **A confirming read that failed, or was of too early a slot, is made
/// again this long after.**
pub const READ_AGAIN: Duration = Duration::from_secs(1);

/// **A key followed is read a second time this many slots after the
/// read that made it followed.** The provider's word that it applied a
/// subscription says that its session's filter changed; a provider that
/// opens a key on its own upstream only when a client asks for it may
/// say so before that upstream carries the key, and what the chain
/// wrote between the first read and that moment was streamed to nobody.
/// The router does not know which provider it has: every key gets the
/// second read.
///
/// Sixteen slots, about six seconds. On the default endpoint a
/// subscription that added a key took one slot from sent to applied
/// (0.41 s, 0.48 s at most over sixteen of them) and every write from
/// that slot on was streamed, so sixteen slots are over ten times what
/// a provider was seen to need; and a pool judged followed on its first
/// read is held on a lost write until its second read, not for as long
/// as nothing writes it again.
///
/// Sixteen slots are the least that takes, not the most. Second reads
/// are made [`CHUNK`] keys at a time, one read at a time, a batch each
/// [`TICK`]: the next is asked for as soon as the node answered the one
/// before, while that one waits to be compared ([`CONFIRM_SETTLE`]),
/// up to [`SECOND_WAITING`] keys waiting. About four hundred keys a
/// second; of many keys followed at once the last are read that much
/// later, and later still on a node that answers slowly.
pub const CONFIRM_SLOTS: u64 = 16;

/// **The second read is compared with the store once the feed's head is
/// this many slots past the slot read**: what the feed had to bring of
/// that slot and before, it brought.
pub const CONFIRM_SETTLE: u64 = 2;

/// The search's work a look is allowed: a route.work's default.
const LOOK_WORK: u32 = 1_024;

/// The keys one read asks for.
pub const CHUNK: usize = 100;

/// The most bytes of accounts one read for a request asks for, as the store
/// holds them: 350 KB of an answer. A provider may cap an answer at 512 KB,
/// and a request's read refused for its size is not asked again in pieces.
const CHUNK_BYTES: usize = 256 * 1024;

/// **What an account not held yet is taken to weigh** in a request's read:
/// as much as the longest array a pool's walk reads, the one thing a state
/// names that the store may not hold. Counted as nothing, a read of a
/// coin's pools not read before passed the provider's cap and was refused.
const UNREAD_BYTES: usize = 10 * 1024;

/// `keys`, in order, as the reads a request asks for them in: [`CHUNK`]
/// keys and [`CHUNK_BYTES`] each at most, where `len` says how long each
/// account is. One longer than that is alone.
fn chunks(keys: &[Address], len: impl Fn(&Address) -> usize) -> Vec<&[Address]> {
    let (mut all, mut from, mut bytes) = (Vec::new(), 0, 0);
    for (at, key) in keys.iter().enumerate() {
        let more = len(key);
        if at > from && (at - from == CHUNK || bytes + more > CHUNK_BYTES) {
            all.push(&keys[from..at]);
            (from, bytes) = (at, 0);
        }
        bytes += more;
    }
    if from < keys.len() {
        all.push(&keys[from..]);
    }
    all
}

/// `keys` read for a request, in their order, its reads ([`chunks`]) all at
/// once; why not, where one was not sent ([`NoAnswer::RereadBusy`]), or
/// failed or was not answered by `until`
/// ([`NoAnswer::RereadUnanswered`]).
async fn read_now(
    ctx: &Ctx,
    keys: &[Address],
    until: Instant,
) -> Result<Vec<dad_source::Read>, Unread> {
    let len = |key: &Address| match ctx.store.get(key) {
        Got::Present(account, ..) => account.data.len(),
        Got::Absent(_) => 0,
        Got::NotHeld => UNREAD_BYTES,
    };
    let mut reading: Vec<_> = (chunks(keys, len).into_iter())
        .map(|chunk| (ctx.reader.accounts(chunk, Lane::Immediate), None))
        .collect();
    let mut every = std::future::poll_fn(|cx| {
        for (read, done) in reading.iter_mut().filter(|(_, done)| done.is_none()) {
            if let Poll::Ready(out) = read.as_mut().poll(cx) {
                *done = Some(out);
            }
        }
        match reading.iter().all(|(_, done)| done.is_some()) {
            true => Poll::Ready(()),
            false => Poll::Pending,
        }
    });
    crate::tasks::cold::within(&mut every, &ctx.threads.timer(), until)
        .await
        .ok_or(Unread::Unanswered)?;
    let mut reads = Vec::with_capacity(keys.len());
    for (_, done) in reading {
        match done {
            Some(Ok(read)) => reads.extend(read),
            Some(Err(ReadError::Busy)) => return Err(Unread::Busy),
            _ => return Err(Unread::Unanswered),
        }
    }
    match reads.len() == keys.len() {
        true => Ok(reads),
        false => Err(Unread::Unanswered),
    }
}

/// **Why a read made for a request brought nothing.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unread {
    /// The pacer did not let it go: the calls a second are spent.
    Busy,
    /// The node failed, or did not answer in time, or the writer did not
    /// take the answer in time.
    Unanswered,
    /// Every account was read, and a pool is behind still: the node reads
    /// behind the feed.
    Behind,
}

impl From<Unread> for NoAnswer {
    fn from(why: Unread) -> NoAnswer {
        match why {
            Unread::Busy => NoAnswer::RereadBusy,
            Unread::Unanswered => NoAnswer::RereadUnanswered,
            Unread::Behind => NoAnswer::Gated,
        }
    }
}

/// **The most second reads made and waiting for the feed's head to be
/// compared**: four batches. The node is asked for the next while they
/// wait, and not past them.
pub const SECOND_WAITING: usize = 4 * CHUNK;

/// **How old, in slots, the state of a pool the feed does not follow may
/// be when a quote from memory serves it**: the slots between the read
/// that brought it and the head. Eight slots are about three seconds.
pub const FRESH_SLOTS: u64 = 8;

/// **The pools of two core hubs a search under the light profile
/// reads**, the deepest by what each holds as last read. No feed follows
/// them, so a request pays a read for each: the chain has dozens between
/// SOL, USDC and USDT, of which a few hold nearly everything.
pub const HUB_POOLS: usize = 8;

/// **The most accounts the quotes of a pool between two core hubs at a
/// venue's fee tier read.** A request reads the pool again within its
/// deadline, with the arrays its price walks, ten kilobytes each: one that
/// walks twenty of them is more than a provider answers in one call.
const HUB_TIER_READS: usize = 16;

/// **How many times a request reads again** the pools the feed does not
/// follow: what it read may move a pool's price into an array it did not
/// read, name an account the store does not hold, or bring the search to
/// another such pool, twice.
pub const REREADS: usize = 3;

/// **The most pools one of those reads brings up to date**: a request
/// reads `profile.reread_limit` pools at most (64 by default, two reads
/// of this many), and is refused (`reread_limit`) where its pair has
/// more behind.
pub const REREAD_POOLS: usize = 32;

/// **The reads a request makes at most** for a `limit` of pools: as
/// many of [`REREAD_POOLS`] as it takes, and never fewer than
/// [`REREADS`].
fn rereads(limit: usize) -> usize {
    limit.div_ceil(REREAD_POOLS).max(REREADS)
}

/// **How long the light profile's look for the pools between the core
/// hubs, and the read of what it found, are waited for**: past it a
/// lookup is a failure, looked for again at the next look, and a read
/// runs to its end.
pub const HUB_LOOK: Duration = Duration::from_secs(10);

/// **A chosen coin is looked up again this long after a lookup that
/// answered**: the provider's lookup and the build's sources, whatever
/// already routes the coin, so that a pool made since is found.
pub const LOOK_UP_AGAIN: Duration = Duration::from_secs(600);

/// **The longest the start waits for the chosen coins' pools**
/// (`chosen_unread`): past it a router whose provider does not answer what
/// they read says ready, and refuses by name what it does not hold.
pub const LOAD_MOST: Duration = Duration::from_secs(120);

/// **A lookup that failed is made again this long after.**
pub const LOOK_UP_FAILED: Duration = Duration::from_secs(10);

/// **An account a chosen coin's pool reads and the store does not hold
/// is read again this long after** a read that did not bring it.
pub const BRING_AGAIN: Duration = Duration::from_secs(5);

/// **The most coins not chosen that are asked of the feed.**
pub const OTHER_COINS: usize = 256;

/// **A coin not chosen and not asked for this long is let go.**
pub const OTHER_FOR: Duration = Duration::from_secs(600);

/// **Accounts of the chosen coins left out of the feed's subscription
/// this long are warned of** (`chosen_unfollowed`).
pub const UNTAKEN_FOR: Duration = Duration::from_secs(10);

/// **Keys the feed subscribed whose provider did not say it applied the
/// subscription for this long are warned of**
/// (`subscription_unanswered`).
pub const UNANSWERED_FOR: Duration = Duration::from_secs(10);

/// **Accounts of the venues' programs that come this long with no
/// transaction, on a feed stated to stream them, are warned of**
/// (`transactions_unseen`).
pub const UNSEEN_FOR: Duration = Duration::from_secs(60);

/// **What a feed stated to stream transactions streamed**
/// (`feed.transactions = true`, which the router cannot check at the
/// start): the accounts of the venues' programs the feed pushed since
/// its last transaction, and over how long. An account a venue's program
/// owns is written by a transaction that names the program, which a full
/// profile asks for: where the feed keeps pushing such accounts for
/// [`UNSEEN_FOR`] and no transaction, it streams none. Only what the
/// feed pushed is counted ([`Task::pushed`]): a read of the node, which
/// the writer lands as it does a write, comes with no transaction on
/// any feed, and a cluster where nothing trades pushes no account.
#[derive(Default)]
struct Unseen {
    /// The moments of the first and the last such account since the
    /// last transaction, in milliseconds from the start and one more; 0:
    /// none.
    first: AtomicU64,
    last: AtomicU64,
    accounts: AtomicU64,
}

impl Unseen {
    /// An account of a venue's program came, `at` from the start.
    fn account(&self, at: Duration) {
        let at = u64::try_from(at.as_millis()).unwrap_or(u64::MAX - 1) + 1;
        let _ = self
            .first
            .compare_exchange(0, at, Ordering::AcqRel, Ordering::Acquire);
        self.last.fetch_max(at, Ordering::AcqRel);
        self.accounts.fetch_add(1, Ordering::Relaxed);
    }

    /// A transaction came: the feed streams them.
    fn transaction(&self) {
        if self.first.load(Ordering::Acquire) != 0 {
            self.first.store(0, Ordering::Release);
            self.last.store(0, Ordering::Release);
            self.accounts.store(0, Ordering::Relaxed);
        }
    }

    /// How many accounts came with no transaction, and over how long,
    /// where that is `long` or more ([`UNSEEN_FOR`]).
    fn unseen(&self, long: Duration) -> Option<(u64, Duration)> {
        let first = self.first.load(Ordering::Acquire);
        let last = self.last.load(Ordering::Acquire);
        let over = Duration::from_millis(last.checked_sub(first).filter(|_| first != 0)?);
        (over >= long).then(|| (self.accounts.load(Ordering::Relaxed), over))
    }
}

/// What a coin not chosen is counted at: its address, when it was asked
/// for, and the pools it derives.
pub const COIN_BYTES: u64 = 1_024;

/// **The part the coins not chosen are**: fixed, at [`OTHER_COINS`].
pub const PART: PartSpec = PartSpec {
    name: "profile.coins",
    tier: Tier::Fixed,
    bound: Bound::Bytes(OTHER_COINS as u64 * COIN_BYTES),
};

/// **When a coin not chosen was last asked for**: written with no lock
/// by a request that names a coin already held ([`Light::brought`]),
/// read under the lock of [`Others`].
#[derive(Default)]
struct Stamp {
    /// The number of the last ask: the lowest is the least fresh.
    turn: AtomicU64,
    /// When, in milliseconds from [`Others`]' start.
    used: AtomicU64,
}

impl Stamp {
    fn set(&self, turn: u64, used: u64) {
        self.turn.fetch_max(turn, Ordering::Relaxed);
        self.used.fetch_max(used, Ordering::Relaxed);
    }
}

/// One coin not chosen that a request brought.
struct Coin {
    stamp: Arc<Stamp>,
    /// The pools it derives, worked out once.
    derived: Option<Vec<Address>>,
}

/// **The coins not chosen held, as last published**, by address: what a
/// request finds a coin's [`Stamp`] in, with no lock. A coin let go is
/// gone from it at the next publication; one touched in between was
/// being let go.
struct Known {
    coins: Vec<(Address, Arc<Stamp>)>,
    turns: Arc<AtomicU64>,
    start: Instant,
}

impl Known {
    /// Marks `coin` asked for now, where it is held: whether it was.
    fn touch(&self, coin: &Address, now: Instant) -> bool {
        let Ok(at) = self.coins.binary_search_by(|(key, _)| key.cmp(coin)) else {
            return false;
        };
        let turn = self.turns.fetch_add(1, Ordering::Relaxed) + 1;
        self.coins[at].1.set(turn, millis(self.start, now));
        true
    }
}

fn millis(start: Instant, now: Instant) -> u64 {
    u64::try_from(now.saturating_duration_since(start).as_millis()).unwrap_or(u64::MAX)
}

/// **The coins not chosen**, bounded by count and by age.
struct Others {
    coins: BTreeMap<Address, Coin>,
    turns: Arc<AtomicU64>,
    start: Instant,
}

impl Others {
    fn new(start: Instant) -> Others {
        Others {
            coins: BTreeMap::new(),
            turns: Arc::default(),
            start,
        }
    }

    /// `coin` was asked for at `now`: whether it is new, and the coin let
    /// go to keep `most`, the one asked for longest ago.
    fn touch(&mut self, coin: Address, now: Instant, most: usize) -> (bool, Option<Address>) {
        let turn = self.turns.fetch_add(1, Ordering::Relaxed) + 1;
        let used = millis(self.start, now);
        if let Some(held) = self.coins.get(&coin) {
            held.stamp.set(turn, used);
            return (false, None);
        }
        let mut gone = None;
        if self.coins.len() >= most.max(1) {
            gone = self
                .coins
                .iter()
                .min_by_key(|(_, held)| held.stamp.turn.load(Ordering::Relaxed))
                .map(|(key, _)| *key);
            if let Some(key) = &gone {
                self.coins.remove(key);
            }
        }
        let stamp = Arc::new(Stamp::default());
        stamp.set(turn, used);
        self.coins.insert(
            coin,
            Coin {
                stamp,
                derived: None,
            },
        );
        (true, gone)
    }

    /// Lets go of the coins not asked for since `age` before `now`: how
    /// many.
    fn expire(&mut self, now: Instant, age: Duration) -> u32 {
        let before = self.coins.len();
        let (now, age) = (millis(self.start, now), age.as_millis());
        self.coins.retain(|_, held| {
            u128::from(now.saturating_sub(held.stamp.used.load(Ordering::Relaxed))) < age
        });
        u32::try_from(before - self.coins.len()).unwrap_or(u32::MAX)
    }

    /// The coins, the one asked for last first.
    fn freshest_first(&self) -> Vec<Address> {
        let mut coins: Vec<(u64, Address)> = (self.coins.iter())
            .map(|(k, held)| (held.stamp.turn.load(Ordering::Relaxed), *k))
            .collect();
        coins.sort_unstable_by(|a, b| b.cmp(a));
        coins.into_iter().map(|(_, key)| key).collect()
    }

    /// What a request finds the coins in, to publish.
    fn known(&self) -> Known {
        Known {
            coins: (self.coins.iter())
                .map(|(key, held)| (*key, held.stamp.clone()))
                .collect(),
            turns: self.turns.clone(),
            start: self.start,
        }
    }
}

/// **How far a key asked of the feed is from followed.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    /// Asked for; the feed did not say it took it.
    Asked,
    /// The feed subscribed it, and its provider was not heard since.
    Taken,
    /// To be read from the node at `at`, at the slot `past` or later.
    Read { at: Instant, past: u64 },
    /// Being read.
    Reading { past: u64 },
    /// Subscribed, the provider heard, and read past that moment.
    Followed,
}

/// **Where the second confirming read of a key followed stands**
/// ([`CONFIRM_SLOTS`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Second {
    /// None owed: the key is not followed, or its second read was made.
    #[default]
    No,
    /// To be read at `at` or after, once the head is at `past`, at the
    /// slot `past` or later.
    Due { at: Instant, past: u64 },
    /// Being read, or read and waiting for the feed's head to pass it.
    Reading { past: u64 },
}

/// One key asked of the feed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Key {
    /// The number of the want that first asked for it, without a break
    /// since: what the feed says of an earlier want is not of this ask.
    since: u64,
    state: State,
    second: Second,
}

impl Key {
    /// A key asked for by the want numbered `since`.
    fn asked(since: u64) -> Key {
        Key {
            since,
            state: State::Asked,
            second: Second::No,
        }
    }
}

/// What a pass counted, for readiness and the metrics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Counted {
    /// Keys asked for, subscribed by the feed, and followed; and those
    /// subscribed whose provider was not heard since.
    asked: usize,
    taken: usize,
    followed: usize,
    unanswered: usize,
    /// The chosen coins' keys asked for, and those of them the feed did
    /// not subscribe.
    chosen: usize,
    chosen_untaken: usize,
    /// The keys the feed last said it subscribed.
    feed_keys: usize,
    /// Pools of the coins asked for, and those followed.
    pools: usize,
    pools_followed: usize,
}

/// What the light profile asks for, and what the feed said of it.
#[derive(Default)]
struct Followed {
    /// What the other tasks ask for, as the start left it.
    base: Option<Want>,
    /// The pools each chosen coin derives, worked out once.
    derived: Vec<Vec<Address>>,
    /// The keys asked, in the order asked; the first `ranks.0` are the
    /// other tasks', the next up to `ranks.1` the chosen coins'.
    asked: Vec<Address>,
    ranks: (usize, usize),
    programs: Vec<Address>,
    keys: BTreeMap<Address, Key>,
    /// The pools of the coins asked for, each with what its state read
    /// when the keys were last worked out; the first `chosen_pools` are
    /// the chosen coins'. What is asked of the feed comes from it; no
    /// quote is judged on it ([`View`]).
    pools: Vec<(Address, Vec<Address>)>,
    chosen_pools: usize,
    /// Accounts the chosen coins' pools read that the store did not
    /// hold, and when each was last read for it.
    brought: BTreeMap<Address, Instant>,
    /// The accounts the pools of the coins asked for read, each with the
    /// earliest slot a pool that lists it was held at when it was looked
    /// at: it was on chain there ([`Light::named_at`]).
    named: BTreeMap<Address, u64>,
    /// Since when chosen coins' keys are not all subscribed, and since
    /// when keys subscribed wait for the provider's word.
    untaken_since: Option<Instant>,
    unanswered_since: Option<Instant>,
    counted: Counted,
    /// The numbers of the feed's word the keys' states were last worked
    /// out from ([`Took::said`], [`Took::sent`]); zeros before the first.
    word: (u64, u64),
}

/// The light profile's part.
struct Light {
    mints: Vec<Address>,
    /// Whether the feed of record streams transactions.
    streams: AtomicBool,
    /// A key came to the store, or a coin was asked for, since what is
    /// asked of the feed was worked out.
    dirty: AtomicBool,
    followed: Mutex<Followed>,
    others: Mutex<Others>,
    /// The coins of `others` as last published: a request that names one
    /// marks it asked for with no lock ([`Light::brought`]).
    known: Cell<Known>,
    /// **The keys followed**, in the order of the addresses, published
    /// whole at each pass: what a quote judges the state it reads on,
    /// with no lock.
    keys: Cell<Keys>,
    /// Quotes from memory refused for the pools left out, the pools left
    /// out of quotes from memory, the reads made for requests, the
    /// accounts brought for the chosen coins' pools, and the accounts a
    /// second confirming read found the feed had not brought.
    gated: AtomicU64,
    left_out: AtomicU64,
    reread: AtomicU64,
    brought: AtomicU64,
    repaired: AtomicU64,
    /// Accounts read not on chain below their bound, not landed
    /// ([`Light::fresh`]).
    stale: AtomicU64,
    /// Requests refused because their pair has more pools behind the
    /// gate than a request reads.
    limited: AtomicU64,
    /// The most pools behind the gate one request reads
    /// (`profile.reread_limit`), and the reads it makes at most.
    reread_limit: usize,
    rereads: usize,
    /// When each chosen coin is next looked up ([`LOOK_UP_AGAIN`]).
    lookups: Mutex<BTreeMap<Address, Instant>>,
    /// The reads being made for requests ([`bring`]).
    bringing: Mutex<Vec<Arc<Bringing>>>,
    /// When the start began, and whether the chosen coins' pools and those
    /// between the core hubs were all read since: readiness waits for it,
    /// [`LOAD_MOST`] at most.
    born: Instant,
    loaded: AtomicBool,
}

/// The profile's task.
pub(crate) struct Profile {
    registry: Arc<Registry>,
    light: Option<Light>,
    /// Under the full profile on a feed stated to stream transactions:
    /// the programs of the venues, in the order of the addresses, the
    /// start, and what came.
    stated: Option<(Vec<Address>, Instant, Unseen)>,
    /// The full profile's allowlists, where it has any.
    allow: Option<Arc<crate::allow::Allow>>,
    /// Reads made for requests of the pools behind the gate their search
    /// met, and requests refused for one still behind ([`read_gated`]).
    gated_reads: AtomicU64,
    gated_refused: AtomicU64,
}

fn setting(key: &'static str, why: &str) -> StartError {
    StartError::Setting {
        key,
        why: why.to_string(),
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Profile {
    pub fn new(settings: &Settings, registry: &Arc<Registry>) -> Result<Profile, StartError> {
        let p = &settings.profile;
        let light = match p.kind {
            ProfileKind::Full => None,
            ProfileKind::Light => {
                if !p.pools.is_empty() {
                    return Err(setting(
                        "profile.pools",
                        "an allowlist of pools is the full profile's: profile.kind = light \
                         follows the coins profile.mints names",
                    ));
                }
                if p.mints.is_empty() {
                    return Err(setting(
                        "profile.mints",
                        "profile.kind = light follows the coins this names, and it names none",
                    ));
                }
                if p.mints.len() > MOST_COINS {
                    return Err(StartError::Setting {
                        key: "profile.mints",
                        why: format!(
                            "{} coins, and profile.kind = light follows {MOST_COINS} at most",
                            p.mints.len()
                        ),
                    });
                }
                if let Some(hub) = p.mints.iter().find(|m| settings.route.hubs.contains(m)) {
                    return Err(StartError::Setting {
                        key: "profile.mints",
                        why: format!(
                            "{hub} is a hub (route.hubs): a hub's pools are not found from \
                             the hub, name the coins traded against it"
                        ),
                    });
                }
                if settings.route.hubs.is_empty() {
                    return Err(setting(
                        "route.hubs",
                        "profile.kind = light looks for each coin's pools against a hub, and \
                         there is none",
                    ));
                }
                // In the order of the addresses: the settings refuse a
                // coin named twice.
                let mut mints = p.mints.clone();
                mints.sort_unstable();
                Some(Light {
                    mints,
                    streams: AtomicBool::new(false),
                    dirty: AtomicBool::new(true),
                    followed: Mutex::new(Followed::default()),
                    others: Mutex::new(Others::new(Instant::now())),
                    known: Cell::new(None),
                    keys: Cell::new(None),
                    gated: AtomicU64::new(0),
                    left_out: AtomicU64::new(0),
                    reread: AtomicU64::new(0),
                    brought: AtomicU64::new(0),
                    stale: AtomicU64::new(0),
                    repaired: AtomicU64::new(0),
                    limited: AtomicU64::new(0),
                    reread_limit: p.reread_limit as usize,
                    rereads: rereads(p.reread_limit as usize),
                    lookups: Mutex::new(BTreeMap::new()),
                    bringing: Mutex::new(Vec::new()),
                    born: Instant::now(),
                    loaded: AtomicBool::new(false),
                })
            }
        };
        let stated = (light.is_none() && settings.feed.transactions == Some(true)).then(|| {
            let mut programs: Vec<Address> = registry
                .venues()
                .iter()
                .flat_map(|venue| writers(venue.info()))
                .collect();
            programs.sort_unstable();
            programs.dedup();
            (programs, Instant::now(), Unseen::default())
        });
        Ok(Profile {
            registry: registry.clone(),
            light,
            stated,
            allow: crate::allow::Allow::of(p),
            gated_reads: AtomicU64::new(0),
            gated_refused: AtomicU64::new(0),
        })
    }

    /// **The quote from memory, on the pools the profile serves from
    /// memory.** The full profile searches the index as it is. The light
    /// profile notes the coins of the ask that are not chosen (with no
    /// lock for one already held: [`Known`]), and
    /// searches the index through its [`View`]: a pool whose state the
    /// feed does not follow and is older than [`FRESH_SLOTS`] is behind
    /// the gate for this search, whatever it would have answered, so no
    /// route and no refusal is worked out on it. Where no route is left
    /// the answer is `reread_gate`, which a request that may read answers
    /// by reading ([`reread`]).
    #[expect(
        clippy::result_large_err,
        reason = "the search's own answer, carried in place with no allocation"
    )]
    pub fn quote(&self, ctx: &Ctx, asked: &Asked, s: &mut Scratch) -> Result<Answer, NoAnswer> {
        // A venue back on the router's own proof of its build is served
        // with the pools that showed it alone.
        let own = ctx.tasks.trial.own();
        let own = own.as_deref();
        let Some(light) = &self.light else {
            let market = &*ctx.index;
            return match own {
                None => crate::quote::on(ctx, market, asked, s),
                Some(own) => crate::quote::on(ctx, &Served { market, own }, asked, s),
            };
        };
        light.brought(ctx, &[asked.ask.input, asked.ask.output]);
        let view = light.view(ctx);
        let answer = match own {
            None => crate::quote::on(ctx, &view, asked, s),
            Some(own) => {
                let market = &view;
                crate::quote::on(ctx, &Served { market, own }, asked, s)
            }
        };
        let left = view.left.count();
        if left > 0 {
            light.left_out.fetch_add(left as u64, Ordering::Relaxed);
            if matches!(answer, Err(NoAnswer::Gated)) {
                light.gated.fetch_add(1, Ordering::Relaxed);
            }
        }
        answer
    }

    /// Whether the profile is the light one.
    pub(crate) fn is_light(&self) -> bool {
        self.light.is_some()
    }

    /// The index as the light profile serves it now; `None` under the
    /// full profile, which serves the index as it is.
    #[cfg(test)]
    pub(crate) fn view<'a>(&self, ctx: &'a Ctx) -> Option<View<'a>> {
        self.light.as_ref().map(|light| light.view(ctx))
    }

    /// **What the feed follows now**, for the self-check to hold a trade
    /// to once it is looked at; `None` under the full profile, whose feed
    /// brings every pool.
    pub(crate) fn following(&self, ctx: &Ctx) -> Option<Following> {
        let light = self.light.as_ref()?;
        let (keys, word) = light.word(ctx);
        Some(Following { keys, word })
    }

    /// A key came to the store: what is asked of the feed is worked out
    /// again.
    fn came(&self, put: &Put) {
        if let (Some(light), Put::New(_)) = (&self.light, put) {
            light.dirty.store(true, Ordering::Release);
        }
    }
}

/// **What the feed followed at a moment** ([`Profile::following`]).
#[derive(Clone)]
pub(crate) struct Following {
    keys: Option<Arc<Keys>>,
    word: Option<Arc<Took>>,
}

impl Following {
    /// Whether each account of `reads` was followed: a state of them
    /// lacks no write the chain had made.
    pub(crate) fn all(&self, reads: impl Iterator<Item = Address>) -> bool {
        serves(u64::MAX, reads, self.keys.as_deref(), self.word.as_deref())
    }
}

/// **A read being made for requests**: the accounts it asks for, and how it
/// ended, told to those that wait for it.
struct Bringing {
    keys: Vec<Address>,
    ended: Mutex<Option<Result<(), Unread>>>,
    done: Signal,
}

/// **`keys` read for a request and taken by the writer**, waited for until
/// `until`; why not, where they were not by then. What is answered not on
/// chain below what `held_at` says of it is not landed ([`Light::fresh`]).
///
/// **A read later than its request still lands**: it is a task of its own,
/// so the next request, within [`FRESH_SLOTS`] of it, is answered on it. On
/// a line slower than a request waits, each would else start again from
/// nothing and none would ever be answered.
///
/// **Requests that want the same accounts at once share one read**: a
/// request whose keys are all among those of a read under way waits for
/// that one, and spends no call.
async fn bring(
    ctx: &Arc<Ctx>,
    light: &Light,
    keys: Vec<Address>,
    held_at: impl Fn(&Address) -> u64 + Send + 'static,
    until: Instant,
) -> Result<(), Unread> {
    let bringing = {
        let mut under_way = lock(&light.bringing);
        let shared = (under_way.iter()).find(|b| keys.iter().all(|key| b.keys.contains(key)));
        match shared {
            Some(bringing) => bringing.clone(),
            None => {
                let bringing = Arc::new(Bringing {
                    keys,
                    ended: Mutex::new(None),
                    done: Signal::default(),
                });
                under_way.push(bringing.clone());
                let read = read_and_land(ctx.clone(), bringing.clone(), held_at);
                ctx.threads.task(read);
                bringing
            }
        }
    };
    let mut done = bringing.done.after(0);
    crate::tasks::cold::within(&mut done, &ctx.threads.timer(), until).await;
    let ended = *lock(&bringing.ended);
    ended.unwrap_or(Err(Unread::Unanswered))
}

/// The read of [`bring`], [`LANDING_MOST`] at most.
async fn read_and_land(
    ctx: Arc<Ctx>,
    bringing: Arc<Bringing>,
    held_at: impl Fn(&Address) -> u64 + Send + 'static,
) {
    let Some(light) = &ctx.tasks.profile.light else {
        return;
    };
    let ended = match read_now(&ctx, &bringing.keys, Instant::now() + LANDING_MOST).await {
        Err(why) => Err(why),
        Ok(reads) => {
            let (reads, _) = light.fresh(&ctx, reads, held_at);
            match land(&ctx, &ctx.threads.timer(), vec![Post::Read(reads)]).await {
                true => Ok(()),
                false => Err(Unread::Unanswered),
            }
        }
    };
    if ended.is_ok() {
        light.reread.fetch_add(1, Ordering::Relaxed);
    }
    lock(&light.bringing).retain(|b| !Arc::ptr_eq(b, &bringing));
    *lock(&bringing.ended) = Some(ended);
    bringing.done.give();
}

/// **A request that may read, under the light profile**: before it is
/// answered, every pool of its pair the feed does not follow and whose
/// state is older than [`FRESH_SLOTS`] is read from the node, taken by
/// the writer, and the search run again on what was read, at the slot
/// read, within `until`.
///
/// The pools are those the search read and was not let through (on the
/// legs a route of the ask can end on; on every first leg where the ask
/// ends in a refusal no route explains), then those of the pair itself,
/// then those of the request's two coins (each coin's own list and its
/// pools with each hub; a hub's are reached from the other coin): the
/// ones the answer would go through are read first.
/// One read brings [`REREAD_POOLS`] pools at most and a request reads
/// `profile.reread_limit` pools at most, in as many reads as that takes
/// and never fewer than [`REREADS`]: an account a state read again names
/// and the store does not hold is read with the next.
///
/// **The answer given back is worked out after the pools behind were
/// listed, on the same view**: `answer`, worked out before, says only
/// whether its fetch still runs. Where nothing is behind it is that
/// search's; so is every answer of the full profile, `answer` itself.
///
/// **A request is never answered on a search that left a pool out.** A
/// read that fails or is late, or that the writer takes in past
/// `until`, refuses it (`reread_gate`), and so does a
/// pool still behind with every account it reads read by this request (a
/// node that reads more than [`FRESH_SLOTS`] behind the feed). A pool read
/// whose price moved meanwhile reads another array than the one this
/// request read: that one alone is read next. A pair with more pools behind than
/// a request reads refuses it by name (`reread_limit`, with how many are
/// still behind and how many it read): what it read is held, fresh for
/// [`FRESH_SLOTS`] slots, so a request within them reads the next ones,
/// and the pair is answered once all were read within that many slots.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
pub(crate) async fn reread(
    ctx: &Arc<Ctx>,
    asked: &Asked,
    answer: Result<Answer, NoAnswer>,
    until: Instant,
) -> Result<Answer, NoAnswer> {
    let Some(light) = &ctx.tasks.profile.light else {
        return answer;
    };
    let fetching = answer.is_ok_and(|answer| answer.looked == Looked::Fetching);
    // The pools this request read, by their addresses, and every account.
    let mut read: Vec<Address> = Vec::new();
    let mut asked_for: Vec<Address> = Vec::new();
    let (limit, rounds) = (light.reread_limit, light.rereads);
    for round in 0..=rounds {
        // The pools this read may bring: what the limit leaves, one
        // read's worth at most. The last round reads nothing.
        let room = limit.saturating_sub(read.len());
        let take = if round == rounds || room == 0 {
            REREAD_POOLS
        } else {
            room.min(REREAD_POOLS)
        };
        let (raw, behind) = light.behind(ctx, asked, take);
        // What no list the profile worked out names (a coin asked for the
        // first time is not in them yet) is judged against the slot the
        // store holds the pool read again that names it at; an account
        // none of them names, against the newest of their slots.
        let newest_held = (behind.listed.iter())
            .filter_map(|p| match ctx.store.get(p) {
                Got::Present(_, slot, _) => Some(slot),
                _ => None,
            })
            .max()
            .unwrap_or(0);
        let named_by = behind.named.clone();
        let held_at = move |key: &Address| {
            (named_by.iter())
                .find(|(k, _)| k == key)
                .map_or(newest_held, |(_, slot)| *slot)
        };
        let mut keys = behind.keys;
        if round > 0 {
            // What a state read again reads and the store does not hold.
            if let Err(NoAnswer::Fetching(fetching)) = &raw {
                if !fetching.discovering {
                    keys.extend(fetching.accounts.iter().copied());
                    keys.sort_unstable();
                    keys.dedup();
                }
            }
        }
        if keys.is_empty() || (round == rounds && behind.pools == 0) {
            return raw.map(|mut answer| {
                if fetching {
                    answer.looked = Looked::Fetching;
                }
                answer
            });
        }
        // What this request did not read yet. Nothing: the pools it read
        // are still behind, as the node reads behind the feed.
        keys.retain(|key| !asked_for.contains(key));
        if keys.is_empty() {
            break;
        }
        if round == rounds || (room == 0 && behind.pools > 0) {
            // As many pools were read as a request reads, and pools it
            // did not read are left: the pair has more than that.
            if read.len() >= limit {
                light.limited.fetch_add(1, Ordering::Relaxed);
                let count = |n: usize| u32::try_from(n).unwrap_or(u32::MAX);
                return Err(NoAnswer::GatedPast {
                    behind: count(behind.pools),
                    read: count(read.len()),
                });
            }
            break;
        }
        light.brought(ctx, &behind.coins);
        let new = |pool: &Address| !read.contains(pool);
        let listed: Vec<Address> = behind.listed.into_iter().filter(new).collect();
        read.extend(listed);
        asked_for.extend(&keys);
        // What is answered not on chain below the slot it was named at
        // is no absence ([`Light::fresh`]), nor, of what no list the
        // profile worked out names, below the slot of the pool read
        // again that names it: not landed.
        bring(ctx, light, keys, held_at, until).await?;
    }
    Err(NoAnswer::Gated)
}

/// **The pools of a build no quote of this request read, under the
/// light profile**: a pinned plan's or a ticket's. Each pool `pools`
/// names (its number and its address) whose state is behind the gate is
/// read from the node with the accounts its state reads and its two
/// mints, [`CHUNK`] at a time, taken by the writer within `until`; then
/// judged again: whether every pool is served. A read that fails or is
/// late, or a pool still behind after it (a node more than
/// [`FRESH_SLOTS`] behind the feed), is not, and the build is refused
/// (`reread_gate`): no swap names the accounts of a state the view would
/// not serve. Nothing to do under the full profile, or where every pool
/// is served.
pub(crate) async fn reread_pools(
    ctx: &Arc<Ctx>,
    pools: &[(PoolId, Address)],
    until: Instant,
) -> Result<(), Unread> {
    let Some(light) = &ctx.tasks.profile.light else {
        return Ok(());
    };
    // The pools behind, their accounts, and the slot each pool's own
    // account is held at: what no list of the profile names is judged
    // against it ([`Light::fresh`]).
    let behind = |ctx: &Ctx| {
        let index = &*ctx.index;
        let _reading = Reading::new(index);
        let view = light.view(ctx);
        let mut keys: Vec<(Address, u64)> = Vec::new();
        for (id, key) in pools {
            let Some(pin) = index.pool(*id).filter(|pin| pin.key() == *key) else {
                continue;
            };
            if !view.gates(&pin) {
                continue;
            }
            let at = match ctx.store.get(key) {
                Got::Present(_, slot, _) => slot,
                _ => 0,
            };
            for account in pin.keys().chain(pin.mints()) {
                match keys.iter_mut().find(|(k, _)| *k == account) {
                    Some((_, slot)) => *slot = (*slot).min(at),
                    None => keys.push((account, at)),
                }
            }
        }
        keys
    };
    let mut asked_for: Vec<Address> = Vec::new();
    for _ in 0..REREADS {
        let mut named = behind(ctx);
        if named.is_empty() {
            return Ok(());
        }
        // What this build did not read yet, as [`reread`] has it.
        named.retain(|(key, _)| !asked_for.contains(key));
        if named.is_empty() {
            return Err(Unread::Behind);
        }
        let keys: Vec<Address> = named.iter().map(|(key, _)| *key).collect();
        asked_for.extend(&keys);
        let held_at = move |key: &Address| {
            (named.iter())
                .find(|(k, _)| k == key)
                .map_or(0, |(_, at)| *at)
        };
        bring(ctx, light, keys, held_at, until).await?;
    }
    match behind(ctx).is_empty() {
        true => Ok(()),
        false => Err(Unread::Behind),
    }
}

/// **The reads a request makes at most of the pools behind the gate its
/// search met** ([`read_gated`]), [`REREAD_POOLS`] pools each.
pub const GATED_READS: usize = 2;

/// **A request whose search met pools behind the gate**, under either
/// profile. While a hole in the feed is repaired, or a slot the chain left
/// is not read again, a pool that holds an account written before it is
/// behind the gate ([`Status::Gated`]) and nothing is priced on it: the
/// request would be refused `reread_gate`, or answered on the pools left,
/// however far below the one left out. Instead the pools behind the
/// index's gate that its search met are read from the node, each pool's
/// accounts and its two mints, [`REREAD_POOLS`] pools a read and
/// [`GATED_READS`] reads at most, on the immediate lane, taken by the
/// writer within `until`, and the search is run again on what was read:
/// read at or past the hole's end, a pool is priced as any other. Those
/// the light profile's view holds back are [`reread`]'s.
///
/// **A request is never answered on a search that left such a pool
/// out**: a read that fails or is late refuses it (`reread_busy`,
/// `reread_unanswered`), and so does a pool still behind once read (a node
/// behind the feed) or more pools behind than the reads bring
/// (`reread_gate`). The answer given back is the last search's. While the
/// gate is down nothing is done but to look at it.
///
/// **"No route" is not said on a pool the hole may have made**: one a coin
/// of the ask derives, on the ask's venues, read not on chain before the
/// hole ([`Index::unproven`]). No search meets it, and the coin says it was
/// looked for in full. It is read with the others, what a pool so found
/// names in the read after, and the request is refused the same way where
/// it cannot be. An absence read at or past the hole's end is one, and "no
/// route" is then said as on a healthy feed. A route is served as it is.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
pub(crate) async fn read_gated(
    ctx: &Arc<Ctx>,
    asked: &Asked,
    answer: Result<Answer, NoAnswer>,
    until: Instant,
) -> Result<Answer, NoAnswer> {
    if !ctx.index.gate_up() {
        return answer;
    }
    let profile = &ctx.tasks.profile;
    let mut asked_for: Vec<Address> = Vec::new();
    // Of the pools the hole may have made: those it did not, and what
    // those it made name.
    let mut absent: Vec<Address> = Vec::new();
    let mut named: Vec<Address> = Vec::new();
    for round in 0..=GATED_READS {
        let mut met = Vec::new();
        let answer = crate::quote::from_memory_gated(ctx, asked, &mut met);
        let mut keys: Vec<Address> = Vec::new();
        let mut behind = 0;
        {
            let index = &*ctx.index;
            let _reading = Reading::new(index);
            for id in met {
                let Some(pin) = index.pool(id) else {
                    continue;
                };
                if !matches!(pin.held().status, Status::Gated) {
                    continue;
                }
                behind += 1;
                if behind <= REREAD_POOLS {
                    keys.extend(pin.keys().chain(pin.mints()));
                }
            }
        }
        let mut unproven = match no_route(&answer) {
            true => unproven(ctx, &asked.ask),
            false => Vec::new(),
        };
        unproven.retain(|key| !absent.contains(key));
        // What one names is asked for once: what the chain has not of it, the
        // search says.
        named.retain(|key| !asked_for.contains(key));
        if behind == 0 && unproven.is_empty() && named.is_empty() {
            return answer;
        }
        keys.extend(unproven.iter().chain(&named));
        keys.sort_unstable();
        keys.dedup();
        keys.retain(|key| !asked_for.contains(key));
        if keys.is_empty() || round == GATED_READS {
            profile.gated_refused.fetch_add(1, Ordering::Relaxed);
            return Err(NoAnswer::Gated);
        }
        asked_for.extend(&keys);
        let reads = read_now(ctx, &keys, until).await?;
        profile.gated_reads.fetch_add(1, Ordering::Relaxed);
        named.clear();
        let covered = ctx.store.coverage().covered_since;
        for read in reads.iter().filter(|read| unproven.contains(&read.key)) {
            match &read.account {
                Some(account) => named.extend(names(ctx, account)),
                None if read.slot >= covered && !ctx.store.unverified(read.slot) => {
                    absent.push(read.key);
                }
                None => {}
            }
        }
        let mut asks = Vec::with_capacity(2);
        if !unproven.is_empty() {
            // One the store let go is wanted again by a look at its coin.
            let mut look = dad_index::Look::new();
            ctx.index
                .look(&[asked.ask.input, asked.ask.output], &mut look);
            asks.extend(look.work(&ctx.index).map(Post::Opened));
        }
        asks.push(Post::Read(reads));
        let timer = ctx.threads.timer();
        if !crate::tasks::cold::land_by(ctx, &timer, asks, until).await {
            return Err(NoAnswer::RereadUnanswered);
        }
    }
    Err(NoAnswer::Gated)
}

/// The pools of the coins of `ask`, on its venues, that a hole may have
/// made ([`Index::unproven`]).
fn unproven(ctx: &Ctx, ask: &Ask) -> Vec<Address> {
    let mut pools = Vec::new();
    for coin in [ask.input, ask.output] {
        ctx.index.unproven(&coin, ask.venues, &mut pools);
    }
    pools
}

/// The mints and the vaults the pool `account` names in its own bytes.
fn names(ctx: &Ctx, account: &dad_venue::Account) -> Vec<Address> {
    (ctx.registry.roles(&account.owner, &account.data))
        .filter_map(|(venue, role)| venue.names(role, &account.data))
        .flat_map(|pair| {
            pair.mints
                .into_iter()
                .chain(pair.vaults.into_iter().flatten())
        })
        .collect()
}

/// **"No route" from memory alone, while a hole may have made a pool of the
/// ask** (of no pool of the pair, or of an amount too small for the pools on
/// the way): said `reread_gate`, as no read is made here. Any other answer is
/// given back.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
pub(crate) fn proven(
    ctx: &Ctx,
    ask: &Ask,
    answer: Result<Answer, NoAnswer>,
) -> Result<Answer, NoAnswer> {
    match no_route(&answer) && !unproven(ctx, ask).is_empty() {
        true => Err(NoAnswer::Gated),
        false => answer,
    }
}

/// Whether `answer` says that no pool trades the pair.
pub(crate) fn no_route(answer: &Result<Answer, NoAnswer>) -> bool {
    matches!(
        answer,
        Err(NoAnswer::NoRoute
            | NoAnswer::NothingToSell {
                pools_of_pair: false,
            })
    )
}

/// The pools a search was not let through, [`REREAD_POOLS`] at most, by
/// their numbers: read under the ask that noted them.
struct Left {
    ids: [Slot<PoolId>; REREAD_POOLS],
    count: Slot<usize>,
}

impl Left {
    fn new() -> Left {
        Left {
            ids: std::array::from_fn(|_| Slot::new(PoolId(0))),
            count: Slot::new(0),
        }
    }

    /// Notes `id`, once; past [`REREAD_POOLS`] the pool is counted and
    /// not listed.
    fn note(&self, id: PoolId) {
        let listed = self.count.get().min(REREAD_POOLS);
        if self.ids[..listed].iter().any(|held| held.get() == id) {
            return;
        }
        if let Some(place) = self.ids.get(self.count.get()) {
            place.set(id);
        }
        self.count.set(self.count.get().saturating_add(1));
    }

    /// How many pools were noted: those listed, and one more for each
    /// note past the list, which may be of a pool noted before.
    fn count(&self) -> usize {
        self.count.get()
    }

    fn listed(&self) -> impl Iterator<Item = PoolId> + '_ {
        self.ids
            .iter()
            .take(self.count.get())
            .map(|held| held.get())
    }
}

/// **The index as a light profile serves it**: every state a search
/// reads through it is judged as it is read, on the accounts that very
/// state reads ([`IndexPin::keys`]) and its pool's two mints. A state
/// every account of which is followed is served as the index holds it; so
/// is one at most [`FRESH_SLOTS`] slots old; any other is behind the gate
/// ([`Status::Gated`]), whatever its own status, and the search prices
/// nothing on it and refuses nothing on its word.
///
/// There is no list of pools judged beforehand: a state the index
/// published a moment ago, reading an account it did not read before, is
/// judged on that account. What is published beforehand is the keys
/// followed, which only the feed's word and a read change.
///
/// **The keys followed never outlive the feed's word.** The profile
/// publishes them at each pass with the numbers of the word they came
/// from; a view reads the number as it is now, one atomic load, and
/// where the feed spoke since it takes the feed's present word beside
/// them: a key that word does not name is followed no more, from the
/// moment the feed said so and before the provider is told, whatever the
/// profile's pass is waiting for. Where that word is more than one
/// subscription past the keys', no key is followed: a subscription the
/// profile never saw lies between the two, and a key both words name may
/// have been left out of it.
///
/// A judgement is a comparison of slots, then for a state older than
/// that one binary search among the keys followed for each account the
/// state reads, and one more among the feed's keys between a word of
/// the feed and the pass that takes it: no allocation, no lock.
pub(crate) struct View<'a> {
    index: &'a Index,
    keys: Option<Arc<Keys>>,
    /// The feed's present word, where it is not the keys' own.
    word: Option<Arc<Took>>,
    head: u64,
    left: Left,
}

/// A state read through a [`View`], and whether it is behind the gate.
pub(crate) struct ViewPin {
    pin: IndexPin,
    gated: bool,
}

impl Pinned for ViewPin {
    fn held(&self) -> Held<'_> {
        let mut held = self.pin.held();
        if self.gated {
            held.status = &Status::Gated;
        }
        held
    }
}

/// **The keys followed, as a quote looks one up**: in the order of the
/// addresses, with the first eight bytes of each as a number beside
/// them. An address is found by a binary search among the numbers, then
/// compared whole with the few that share its eight bytes: the answer
/// is exact, and a search among numbers is a fifth of the time of one
/// among addresses.
///
/// **They are the feed's word as it was when they were worked out**:
/// `said` and `sent` are that word's own numbers ([`Took::said`],
/// [`Took::sent`]), read from the word itself. A feed says what it
/// subscribes before it sends the subscription, so while the cell's
/// number is `said` ([`dad_source::WantCell::said`]) every key here is
/// subscribed; once it moved, a key is followed only where the feed's
/// present word names it too, and is at most one subscription past
/// `sent` ([`View`]).
#[derive(Debug, Default, PartialEq, Eq)]
struct Keys {
    keys: Vec<Address>,
    leads: Vec<u64>,
    said: u64,
    sent: u64,
}

/// The first eight bytes of an address, as a number that orders as the
/// address does.
fn lead(key: &Address) -> u64 {
    let bytes = key.to_bytes();
    let [a, b, c, d, e, f, g, h, ..] = bytes;
    u64::from_be_bytes([a, b, c, d, e, f, g, h])
}

impl Keys {
    /// `keys`, which are in the order of the addresses, each once,
    /// worked out from the feed's word numbered `said`, of its
    /// subscription numbered `sent`.
    fn new(keys: Vec<Address>, said: u64, sent: u64) -> Keys {
        let leads = keys.iter().map(lead).collect();
        Keys {
            keys,
            leads,
            said,
            sent,
        }
    }

    /// Whether `key` is one of them.
    fn has(&self, key: &Address) -> bool {
        let lead = lead(key);
        let from = self.leads.partition_point(|held| *held < lead);
        let same = self.leads.iter().zip(&self.keys).skip(from);
        same.take_while(|(held, _)| **held == lead)
            .any(|(_, held)| held == key)
    }
}

/// **Whether a state is served from memory**: `age` slots old, reading
/// `reads`, of the keys `followed`; `word` is the feed's present word
/// where it is not the one the keys were worked out from, and a key it
/// does not name is followed no more. Where `word` is more than one
/// subscription past the keys' own, no key is followed: both words may
/// name a key that a subscription between them left out, whose writes
/// nobody streamed meanwhile.
fn serves(
    age: u64,
    mut reads: impl Iterator<Item = Address>,
    followed: Option<&Keys>,
    word: Option<&Took>,
) -> bool {
    age <= FRESH_SLOTS
        || followed.is_some_and(|keys| {
            word.is_none_or(|word| word.sent <= keys.sent.saturating_add(1))
                && reads.all(|key| keys.has(&key) && word.is_none_or(|word| word.has(&key)))
        })
}

impl View<'_> {
    /// Whether the state `pin` holds is behind the gate.
    fn gates(&self, pin: &IndexPin) -> bool {
        let age = self.head.saturating_sub(pin.state_slot());
        let reads = pin.keys().chain(pin.mints());
        !serves(age, reads, self.keys.as_deref(), self.word.as_deref())
    }

    /// Whether `mint` is one of the core hubs.
    fn core(&self, mint: MintId) -> bool {
        self.index.hubs().iter().take(CORE_HUBS).any(|h| *h == mint)
    }
}

impl Market for View<'_> {
    type Pin<'m>
        = ViewPin
    where
        Self: 'm;

    fn mint(&self, key: &Address) -> Option<MintId> {
        self.index.mint(key)
    }

    fn mint_info(&self, mint: MintId) -> MintInfo {
        self.index.mint_info(mint)
    }

    fn edges(&self, mint: MintId, out: &mut Edges) -> usize {
        self.index.edges(mint, out)
    }

    /// The pools of a pair; of two core hubs, the [`HUB_POOLS`] deepest,
    /// in the order the index lists them.
    fn pair(&self, a: MintId, b: MintId, out: &mut Edges) -> usize {
        let n = self.index.pair(a, b, out);
        if n <= HUB_POOLS || !(self.core(a) && self.core(b)) {
            return n;
        }
        // The deepest so far, deepest first, each with its place.
        let mut kept = [(0, 0, Edge::default()); HUB_POOLS];
        let mut held = 0;
        for (place, edge) in out.iter().enumerate() {
            let depth = self.index.depth(edge.pool, a);
            let at = kept[..held].partition_point(|(d, ..)| *d >= depth);
            if at < HUB_POOLS {
                held = (held + 1).min(HUB_POOLS);
                kept[at..held].rotate_right(1);
                kept[at] = (depth, place, *edge);
            }
        }
        kept.sort_unstable_by_key(|(_, place, _)| *place);
        out.clear();
        for (.., edge) in kept {
            out.push(edge);
        }
        HUB_POOLS
    }

    /// **Ranks that hold a pool behind the gate rank nothing**: the
    /// search then reads every pool of the pair, those followed below
    /// the ranks with them, and notes the ones behind. Ranks of old
    /// pools would otherwise hold every ranked place of a pair, and a
    /// quote from memory answer `reread_gate` where a followed pool
    /// ranked lower serves.
    fn top(&self, a: MintId, b: MintId, input: MintId, band: u8, out: &mut [PoolId; TOP]) -> usize {
        let n = self.index.top(a, b, input, band, out).min(TOP);
        let gated = |at: &PoolId| self.index.pool(*at).is_some_and(|pin| self.gates(&pin));
        match out[..n].iter().any(gated) {
            true => 0,
            false => n,
        }
    }

    fn near(&self, mint: MintId, out: &mut [MintId]) -> usize {
        self.index.near(mint, out)
    }

    fn near_any(&self, mint: MintId, out: &mut [MintId]) -> usize {
        self.index.near_any(mint, out)
    }

    fn depth(&self, pool: PoolId, mint: MintId) -> u64 {
        self.index.depth(pool, mint)
    }

    fn degree(&self, mint: MintId) -> usize {
        self.index.degree(mint)
    }

    fn hubs(&self) -> &[MintId] {
        self.index.hubs()
    }

    /// The state the index holds, judged as it is read; one behind the
    /// gate is noted.
    fn pool(&self, at: PoolId) -> Option<ViewPin> {
        let pin = self.index.pool(at)?;
        let gated = self.gates(&pin);
        if gated {
            self.left.note(at);
        }
        Some(ViewPin { pin, gated })
    }

    /// Reached for, and none held: each state is judged where it is read.
    fn hold(&self, pools: &[PoolId], from: MintId, amount: u64, _pins: &mut Pins<ViewPin>) {
        self.index
            .hold(pools, from, amount, &mut [const { None }; HELD]);
    }

    fn looked(&self, mint: &Address) -> Looked {
        self.index.looked(mint)
    }

    /// No impact is measured against a state behind the gate.
    fn stopped(&self, a: MintId, b: MintId) -> Option<ViewPin> {
        let pin = self.index.stopped(a, b)?;
        (!self.gates(&pin)).then_some(ViewPin { pin, gated: false })
    }

    fn migrating(&self, mint: MintId) -> bool {
        self.index.migrating(mint)
    }

    fn epoch(&self, mint: MintId) -> u32 {
        self.index.epoch(mint)
    }

    fn clock(&self) -> Option<Clock> {
        self.index.clock()
    }

    /// The head every state of this view was judged against.
    fn head(&self) -> u64 {
        self.head
    }

    fn used(&self, pool: PoolId) {
        self.index.used(pool);
    }

    fn read_begin(&self) -> u64 {
        self.index.read_begin()
    }

    fn read_done(&self, begun: u64) {
        self.index.read_done(begun);
    }
}

/// What a request has to read before it is answered ([`Light::behind`]).
struct Behind {
    /// The accounts of the first pools behind the gate a read takes,
    /// each once.
    keys: Vec<Address>,
    /// The mints of those pools.
    coins: Vec<Address>,
    /// Those pools, by their addresses, and how many are behind in all.
    listed: Vec<Address>,
    pools: usize,
    /// Each account of those pools with the slot the store holds the
    /// pool that names it at, the least where two name it.
    named: Vec<(Address, u64)>,
}

/// **What a light profile asks the feed for**: what the other tasks ask
/// (`base`), then every key of `ranked` that is not among their keys, in
/// the order given, each once; no account by owner of its own; and the
/// transactions that name one of `pools` beside the other tasks'.
fn light_want(base: &Want, ranked: Vec<Address>, pools: Vec<Address>) -> Want {
    let mut keys = base.keys.clone();
    let mut seen: std::collections::BTreeSet<Address> = keys.iter().copied().collect();
    keys.extend(ranked.into_iter().filter(|key| seen.insert(*key)));
    let mut programs = base.programs.clone();
    for pool in pools {
        if !programs.contains(&pool) {
            programs.push(pool);
        }
    }
    Want {
        owners: base.owners.clone(),
        keys,
        programs,
    }
}

/// **Whether a second confirming read found what the feed did not
/// bring**: the store holds the account as of a slot before the read's,
/// and not as the node read it. Judged once the feed's head is past the
/// read's slot ([`CONFIRM_SETTLE`]): a write the feed brought of that
/// slot or a later one is the newer word, and nothing is missing; an
/// account the store does not hold has nothing to repair.
fn missed(held: &Got, read: &dad_source::Read) -> bool {
    match (held, &read.account) {
        (Got::Present(account, slot, _), Some(node)) => *slot < read.slot && account != node,
        (Got::Present(_, slot, _), None) => *slot < read.slot,
        (Got::Absent(slot), Some(_)) => *slot < read.slot,
        (Got::Absent(_), None) | (Got::NotHeld, _) => false,
    }
}

/// **What the feed's word makes of a key**: `taken` is whether the feed
/// said it subscribed it for a want that asked for it; `heard`, what its
/// provider said; `head`, the newest slot held.
fn next_state(state: State, taken: bool, heard: Heard, now: Instant, head: u64) -> State {
    match (taken, state) {
        (false, _) => State::Asked,
        (true, State::Asked | State::Taken) => match heard {
            Heard::Sent => State::Taken,
            Heard::Answered => State::Read {
                at: now,
                past: head.saturating_add(1),
            },
            Heard::Untold if state == State::Asked => State::Read {
                at: now + CONFIRM_AFTER,
                past: 0,
            },
            Heard::Untold => state,
        },
        (true, kept) => kept,
    }
}

impl Light {
    fn followed(&self) -> MutexGuard<'_, Followed> {
        lock(&self.followed)
    }

    /// **Coins a request named**: those that are neither chosen nor hubs
    /// are asked of the feed from now on, the least fresh let go where
    /// they are too many. A coin already held is marked asked for with no
    /// lock ([`Known`]); a new one takes the lock of the coins not chosen.
    fn brought(&self, ctx: &Ctx, coins: &[Address]) {
        for coin in coins {
            if self.mints.binary_search(coin).is_ok() || ctx.settings.route.hubs.contains(coin) {
                continue;
            }
            if self.touched(coin) {
                continue;
            }
            let (new, gone) = {
                let mut others = lock(&self.others);
                let touched = others.touch(*coin, Instant::now(), OTHER_COINS);
                self.known.replace(Some(Arc::new(others.known())));
                touched
            };
            if !new {
                continue;
            }
            self.dirty.store(true, Ordering::Release);
            if let Some(part) = ctx.ledger.part(PART.name) {
                if gone.is_some() {
                    ctx.ledger.evicted(part, 1, COIN_BYTES);
                }
                ctx.ledger.charge(part, 1, COIN_BYTES);
            }
        }
    }

    /// Marks `coin` asked for now where the coins published hold it,
    /// with no lock: whether they did.
    fn touched(&self, coin: &Address) -> bool {
        (self.known).with(|known| known.is_some_and(|known| known.touch(coin, Instant::now())))
    }

    /// The keys followed, and the feed's present word where it is not
    /// theirs. The keys first, then the number of the word: a word said
    /// between the two is seen.
    fn word(&self, ctx: &Ctx) -> (Option<Arc<Keys>>, Option<Arc<Took>>) {
        let keys = self.keys.load();
        let said = ctx.want.said();
        let word = keys
            .as_ref()
            .filter(|keys| keys.said != said)
            .map(|_| ctx.want.took());
        (keys, word)
    }

    /// The index as this profile serves it now.
    fn view<'a>(&self, ctx: &'a Ctx) -> View<'a> {
        let (keys, word) = self.word(ctx);
        View {
            index: &ctx.index,
            keys,
            word,
            head: ctx.index.head(),
            left: Left::new(),
        }
    }

    /// **The search of `asked` as the profile serves it, and what is
    /// behind the gate for it**, each pool once, in the order it is read
    /// in: the pools the search read and was not let through, then
    /// those of the pair, then those of its two coins that are not hubs
    /// (each coin's list and its pools with each hub), whichever route
    /// would have won. The accounts are those of the first `take` of
    /// them.
    fn behind(&self, ctx: &Ctx, asked: &Asked, take: usize) -> (Result<Answer, NoAnswer>, Behind) {
        let index = &*ctx.index;
        // One ask around the search, the lists and the pools noted: a
        // number noted names its pool until the accounts are listed.
        let _reading = Reading::new(index);
        let view = self.view(ctx);
        let own = ctx.tasks.trial.own();
        let raw = match own.as_deref() {
            None => crate::quote::on_kept(ctx, &view, asked),
            Some(own) => crate::quote::on_kept(ctx, &Served { market: &view, own }, asked),
        };
        let mut ids: Vec<PoolId> = view.left.listed().collect();
        let mut edges = Edges::new();
        let ends = [index.mint(&asked.ask.input), index.mint(&asked.ask.output)];
        let mut look = |edges: &Edges| {
            for edge in edges.iter() {
                let gated = index.pool(edge.pool).is_some_and(|pin| view.gates(&pin));
                if gated && !ids.contains(&edge.pool) {
                    ids.push(edge.pool);
                }
            }
        };
        if let [Some(input), Some(output)] = ends {
            view.pair(input, output, &mut edges);
            look(&edges);
        }
        for mint in ends.into_iter().flatten() {
            if index.hubs().contains(&mint) {
                continue;
            }
            index.edges(mint, &mut edges);
            look(&edges);
            for hub in index.hubs() {
                index.pair(mint, *hub, &mut edges);
                look(&edges);
            }
        }
        let (mut keys, mut coins, mut listed) = (Vec::new(), Vec::new(), Vec::new());
        let mut named: Vec<(Address, u64)> = Vec::new();
        for id in ids.iter().take(take) {
            let Some(pin) = index.pool(*id) else {
                continue;
            };
            // A pool whose account the store does not hold bounds nothing:
            // its slot would be none, and the least of two none at all.
            let at = match ctx.store.get(&pin.key()) {
                Got::Present(_, slot, _) => Some(slot),
                _ => None,
            };
            for key in pin.keys().chain(pin.mints()) {
                keys.push(key);
                let Some(at) = at else {
                    continue;
                };
                match named.iter_mut().find(|(k, _)| *k == key) {
                    Some((_, slot)) => *slot = (*slot).min(at),
                    None => named.push((key, at)),
                }
            }
            coins.extend(pin.mints());
            listed.push(pin.key());
        }
        keys.sort_unstable();
        keys.dedup();
        let behind = Behind {
            keys,
            coins,
            listed,
            pools: ids.len(),
            named,
        };
        (raw, behind)
    }

    /// The pools the index lists for `coin`, each with what its state
    /// reads now and the accounts of its two mints, held or not: its own
    /// list, and its pools with each hub, which a coin of too many pools
    /// to list still gives.
    fn pools_of(&self, ctx: &Ctx, coin: &Address, out: &mut Vec<(Address, Vec<Address>)>) {
        let index = &*ctx.index;
        let _reading = Reading::new(index);
        let Some(mint) = index.mint(coin) else {
            return;
        };
        let mut edges = Edges::new();
        let mut ids = Vec::new();
        index.edges(mint, &mut edges);
        ids.extend(edges.iter().map(|edge| edge.pool));
        for hub in index.hubs() {
            edges.clear();
            index.pair(mint, *hub, &mut edges);
            ids.extend(edges.iter().map(|edge| edge.pool));
        }
        for id in ids {
            let Some(pin) = index.pool(id) else {
                continue;
            };
            let key = pin.key();
            if out.iter().any(|(pool, _)| *pool == key) {
                continue;
            }
            // Its two mints' accounts with what its state reads: what a
            // mint says of its transfers is part of the pool's price.
            let mut reads: Vec<Address> = pin.keys().chain(pin.mints()).collect();
            reads.sort_unstable();
            reads.dedup();
            out.push((key, reads));
        }
    }

    /// The pools `coin` derives, on every venue.
    fn derive(&self, registry: &Registry, coin: &Address) -> Vec<Address> {
        let mut derived: Vec<Address> = registry
            .venues()
            .iter()
            .flat_map(|venue| venue.derive(coin))
            .map(|candidate| candidate.pool)
            .collect();
        derived.sort_unstable();
        derived.dedup();
        derived
    }

    /// **Works out what to ask the feed for** from what the store holds,
    /// in the order of the [module](self), and asks for it where it
    /// changed. A key asked for before keeps what the feed said of it; a
    /// new one starts as asked.
    fn rank(&self, ctx: &Ctx, registry: &Registry, now: Instant) {
        // The coins not chosen: the old ones let go, the rest's pools
        // derived once.
        let others: Vec<(Address, Vec<Address>)> = {
            let mut others = lock(&self.others);
            let gone = others.expire(now, OTHER_FOR);
            if gone > 0 {
                self.known.replace(Some(Arc::new(others.known())));
            }
            // Let go for their age, not to make room: a credit.
            if let (Some(part), true) = (ctx.ledger.part(PART.name), gone > 0) {
                ctx.ledger.credit(part, gone, u64::from(gone) * COIN_BYTES);
            }
            let coins = others.freshest_first();
            coins
                .into_iter()
                .filter_map(|coin| {
                    let entry = others.coins.get_mut(&coin)?;
                    let derived = entry
                        .derived
                        .get_or_insert_with(|| self.derive(registry, &coin));
                    Some((coin, derived.clone()))
                })
                .collect()
        };
        let mut f = self.followed();
        if f.derived.is_empty() {
            f.derived = self
                .mints
                .iter()
                .map(|coin| self.derive(registry, coin))
                .collect();
        }
        let base = f
            .base
            .get_or_insert_with(|| (*ctx.want.get().1).clone())
            .clone();
        let mut ranked: Vec<Address> = Vec::new();
        let mut pools: Vec<(Address, Vec<Address>)> = Vec::new();
        let mut chosen_pools: Vec<Address> = Vec::new();
        let chosen = self.mints.iter().zip(f.derived.iter());
        // A coin's mint, held candidates, and absent candidates while
        // it migrates. A successor that appears after the first read
        // reaches the store through the subscription or the confirming
        // read. The accounts a listed pool reads are asked for even
        // before they are held ([`Light::lacking`], the confirming read).
        let mut put = |coin: &Address, derived: &[Address], ranked: &mut Vec<Address>| {
            let from = pools.len();
            self.pools_of(ctx, coin, &mut pools);
            let (waiting, successors) = ctx.index.successor_watches(coin);
            if !matches!(ctx.store.get(coin), Got::NotHeld) {
                ranked.push(*coin);
            }
            ranked.extend(derived.iter().copied().chain(successors).filter(|key| {
                match ctx.store.get(key) {
                    Got::Present(..) => true,
                    Got::Absent(_) => waiting,
                    Got::NotHeld => false,
                }
            }));
            for (_, reads) in &pools[from..] {
                ranked.extend(reads);
            }
            pools[from..]
                .iter()
                .map(|(key, _)| *key)
                .collect::<Vec<_>>()
        };
        for (coin, derived) in chosen {
            chosen_pools.extend(put(coin, derived, &mut ranked));
        }
        let chosen_end = ranked.len();
        let chosen_count = chosen_pools.len();
        for (coin, derived) in &others {
            put(coin, derived, &mut ranked);
        }
        // How many of the keys asked are the chosen coins', once the
        // doubles are out: a key of a chosen coin is never counted as
        // another's.
        let chosen_only = light_want(&base, ranked[..chosen_end].to_vec(), Vec::new());
        chosen_pools.sort_unstable();
        chosen_pools.dedup();
        let programs = if self.streams.load(Ordering::Relaxed) {
            chosen_pools
        } else {
            Vec::new()
        };
        let want = light_want(&base, ranked, programs);
        f.pools = pools;
        f.chosen_pools = chosen_count;
        f.ranks = (base.keys.len(), chosen_only.keys.len());
        if want.keys == f.asked && want.programs == f.programs {
            return;
        }
        f.asked.clone_from(&want.keys);
        f.programs.clone_from(&want.programs);
        let version = ctx.want.set(want);
        let mut was = std::mem::take(&mut f.keys);
        let mut keys = BTreeMap::new();
        for key in &f.asked {
            let fresh = Key::asked(version);
            keys.insert(*key, was.remove(key).unwrap_or(fresh));
        }
        f.keys = keys;
    }

    /// **Takes the feed's word**: each key's state from what the feed
    /// said it subscribed, the pools followed from their keys', and the
    /// counts. One load: the word carries its numbers, so the keys
    /// published are of the very word they came from.
    fn pass(&self, ctx: &Ctx, now: Instant) {
        self.take(&ctx.want.took(), now, ctx.store.head());
    }

    /// [`Light::pass`], on the word `took`.
    ///
    /// **The states move forward with the feed's words, and with no
    /// subscription unseen.** A word older than the last one taken
    /// changes nothing: of two tasks that pass, the one that loaded its
    /// word first may come second. A word more than one subscription
    /// past the last one taken leaves a subscription nobody here saw: a
    /// key that both words name may have been left out of it, so every
    /// key starts again from asked, and is followed only once this word
    /// is answered and the key read past it; the second read is owed
    /// from that read.
    fn take(&self, took: &Took, now: Instant, head: u64) {
        let mut f = self.followed();
        let (said, sent) = f.word;
        if took.said < said {
            return;
        }
        let unseen = took.sent > sent.saturating_add(1);
        f.word = (took.said, took.sent);
        let mut counted = Counted {
            asked: f.keys.len(),
            feed_keys: took.keys.len(),
            pools: f.pools.len(),
            ..Counted::default()
        };
        let mut keys = Vec::new();
        for (key, held) in &mut f.keys {
            let taken = took.version >= held.since && took.has(key);
            let state = if unseen { State::Asked } else { held.state };
            held.state = next_state(state, taken, took.heard, now, head);
            if held.state != State::Followed {
                held.second = Second::No;
            }
            counted.taken += usize::from(held.state != State::Asked);
            counted.unanswered += usize::from(held.state == State::Taken);
            if held.state == State::Followed {
                keys.push(*key);
            }
        }
        counted.followed = keys.len();
        let (base, chosen) = f.ranks;
        for key in f.asked.iter().take(chosen).skip(base) {
            counted.chosen += 1;
            let untaken = f.keys.get(key).is_none_or(|k| k.state == State::Asked);
            counted.chosen_untaken += usize::from(untaken);
        }
        // A gauge, of the lists as they were last worked out: a quote
        // judges the state it reads ([`View`]).
        counted.pools_followed = f
            .pools
            .iter()
            .filter(|(_, reads)| reads.iter().all(|key| keys.binary_search(key).is_ok()))
            .count();
        let since = |count: usize, since: Option<Instant>| match (count, since) {
            (0, _) => None,
            (_, None) => Some(now),
            (_, since) => since,
        };
        f.untaken_since = since(counted.chosen_untaken, f.untaken_since);
        f.unanswered_since = since(counted.unanswered, f.unanswered_since);
        f.counted = counted;
        // Published whole, in the order of the addresses, where the keys
        // or the word's number moved; before the lock is let go, so that
        // of two passes the later one's keys are the ones left.
        let same = self
            .keys
            .with(|held| held.is_some_and(|held| held.keys == keys && held.said == took.said));
        if !same {
            let keys = Keys::new(keys, took.said, took.sent);
            self.keys.replace(Some(Arc::new(keys)));
        }
        drop(f);
    }

    /// **Whether a pool of the coins asked for reads other accounts than
    /// when the keys were last worked out**, or the coins have other
    /// pools: looked at every [`TICK`], so that an account a state starts
    /// to read is asked of the feed then, not at the next [`REFRESH`].
    fn moved(&self, ctx: &Ctx) -> bool {
        let others = lock(&self.others).freshest_first();
        let mut pools = Vec::new();
        for coin in self.mints.iter().chain(&others) {
            self.pools_of(ctx, coin, &mut pools);
        }
        pools != self.followed().pools
    }

    /// **The accounts the chosen coins' pools read that the store does
    /// not hold**, [`CHUNK`] at most, each once every [`BRING_AGAIN`]:
    /// what the profile reads so that a chosen pool is whole in memory
    /// with no request asking (the next array of a price that walks).
    /// One the node says is not on chain is held as absent from then on,
    /// where the node read it at the slot it was named at or past it
    /// ([`Light::fresh`]).
    fn lacking(&self, ctx: &Ctx, now: Instant) -> Vec<Address> {
        let mut f = self.followed();
        let f = &mut *f;
        let mut lacking = Vec::new();
        let chosen = f.pools.iter().take(f.chosen_pools);
        for key in chosen.flat_map(|(_, reads)| reads.iter()) {
            if !matches!(ctx.store.get(key), Got::NotHeld) {
                f.brought.remove(key);
                continue;
            }
            let due = f
                .brought
                .get(key)
                .is_none_or(|at| now.saturating_duration_since(*at) >= BRING_AGAIN);
            if due && lacking.len() < CHUNK && !lacking.contains(key) {
                lacking.push(*key);
            }
        }
        // No more than the lists name is kept.
        let pools = &f.pools;
        f.brought
            .retain(|key, _| pools.iter().any(|(_, reads)| reads.contains(key)));
        f.named
            .retain(|key, _| pools.iter().any(|(_, reads)| reads.contains(key)));
        for key in &lacking {
            f.brought.insert(*key, now);
        }
        lacking
    }

    /// **The slot each of `keys` was named at**: the earliest slot the
    /// store held the account of a pool whose list reads it at, as first
    /// looked at (kept while a list names it, so that a pool written every
    /// slot does not raise it); 0 where no pool lists it.
    fn named_at(&self, ctx: &Ctx, keys: &[Address]) -> Vec<u64> {
        let mut f = self.followed();
        let f = &mut *f;
        keys.iter()
            .map(|key| {
                if let Some(slot) = f.named.get(key) {
                    return *slot;
                }
                let slot = (f.pools.iter())
                    .filter(|(_, reads)| reads.contains(key))
                    .filter_map(|(pool, _)| match ctx.store.get(pool) {
                        Got::Present(_, slot, _) => Some(slot),
                        _ => None,
                    })
                    .min()
                    .unwrap_or(0);
                if slot > 0 {
                    f.named.insert(*key, slot);
                }
                slot
            })
            .collect()
    }

    /// **What of `reads` lands**: all but an account read not on chain
    /// below the slot it was named at ([`Light::named_at`]), or below the
    /// end of the last hole in the feed where later (a making in a hole
    /// is not fed), which a node behind answers of an account made since;
    /// those are returned apart, to be read again. One no list the
    /// profile worked out names is judged against `otherwise` of it, so
    /// raised (0: kept).
    fn fresh(
        &self,
        ctx: &Ctx,
        reads: Vec<dad_source::Read>,
        otherwise: impl Fn(&Address) -> u64,
    ) -> (Vec<dad_source::Read>, Vec<Address>) {
        let keys: Vec<Address> = reads.iter().map(|r| r.key).collect();
        let named = self.named_at(ctx, &keys);
        // An account made in a hole of the feed was not fed: none it names
        // is absent below the end of the last hole.
        let covered = ctx.store.coverage().covered_since;
        let mut stale = Vec::new();
        let mut kept = Vec::with_capacity(reads.len());
        for (read, at) in reads.into_iter().zip(named) {
            let at = match if at == 0 { otherwise(&read.key) } else { at } {
                0 => 0,
                at => at.max(covered),
            };
            if read.account.is_none() && read.slot < at {
                stale.push(read.key);
            } else {
                kept.push(read);
            }
        }
        self.stale.fetch_add(stale.len() as u64, Ordering::Relaxed);
        (kept, stale)
    }

    /// The keys to read now, [`CHUNK`] at most: those the feed took and
    /// its provider answered for, whose time came. Each is being read
    /// until [`Light::read`] or [`Light::again`] says how it went.
    fn due(&self, now: Instant) -> Vec<Address> {
        let mut f = self.followed();
        let mut keys = Vec::new();
        for (key, held) in &mut f.keys {
            if keys.len() == CHUNK {
                break;
            }
            if let State::Read { at, past } = held.state {
                if at <= now {
                    held.state = State::Reading { past };
                    keys.push(*key);
                }
            }
        }
        keys
    }

    /// **A read the writer took**: each key read at its slot. A key read
    /// at the slot it had to be read past, or later, is followed, and
    /// owed a second read [`CONFIRM_SLOTS`] slots after this one; one
    /// read earlier is read again [`READ_AGAIN`] after.
    fn read(&self, reads: &[(Address, u64)], now: Instant) {
        let mut f = self.followed();
        for (key, slot) in reads {
            let Some(held) = f.keys.get_mut(key) else {
                continue;
            };
            if let State::Reading { past } = held.state {
                if *slot >= past {
                    held.state = State::Followed;
                    held.second = Second::Due {
                        at: now,
                        past: slot.saturating_add(CONFIRM_SLOTS),
                    };
                } else {
                    held.state = State::Read {
                        at: now + READ_AGAIN,
                        past,
                    };
                }
            }
        }
    }

    /// **The keys followed whose second read is due**, [`CHUNK`] at
    /// most: the head is at the slot each has to be read at. Each is
    /// being read until [`Light::seconded`] says how it went.
    fn second_due(&self, now: Instant, head: u64) -> Vec<(Address, u64)> {
        let mut f = self.followed();
        let mut keys = Vec::new();
        for (key, held) in &mut f.keys {
            if keys.len() == CHUNK {
                break;
            }
            if let (State::Followed, Second::Due { at, past }) = (held.state, held.second) {
                if at <= now && head >= past {
                    held.second = Second::Reading { past };
                    keys.push((*key, past));
                }
            }
        }
        keys
    }

    /// **How a second read went**: `made` is whether the key was read at
    /// its slot or later and compared; where not, it is read again
    /// [`READ_AGAIN`] after.
    fn seconded(&self, key: &Address, made: bool, now: Instant) {
        let mut f = self.followed();
        let Some(held) = f.keys.get_mut(key) else {
            return;
        };
        if let Second::Reading { past } = held.second {
            held.second = match made {
                true => Second::No,
                false => Second::Due {
                    at: now + READ_AGAIN,
                    past,
                },
            };
        }
    }

    /// A read that failed: its keys are read again [`READ_AGAIN`] after.
    fn again(&self, keys: &[Address], now: Instant) {
        let mut f = self.followed();
        for key in keys {
            let Some(held) = f.keys.get_mut(key) else {
                continue;
            };
            if let State::Reading { past } = held.state {
                held.state = State::Read {
                    at: now + READ_AGAIN,
                    past,
                };
            }
        }
    }

    /// The chosen coins whose lookup is due.
    fn lookups_due(&self, now: Instant) -> Vec<Address> {
        let next = lock(&self.lookups);
        self.mints
            .iter()
            .filter(|coin| next.get(coin).is_none_or(|at| *at <= now))
            .copied()
            .collect()
    }

    /// `coin` looked up: next [`LOOK_UP_AGAIN`] after a lookup that
    /// answered, [`LOOK_UP_FAILED`] after one that did not.
    fn looked_up(&self, coin: Address, answered: bool, now: Instant) {
        let wait = if answered {
            LOOK_UP_AGAIN
        } else {
            LOOK_UP_FAILED
        };
        lock(&self.lookups).insert(coin, now + wait);
    }

    /// **Whether the pools a chosen coin's quote reads are all in memory**
    /// since the start: each coin looked at in full and its lookup
    /// answered, `hubs`, the pools between the core hubs, found and held,
    /// and every account the coins' pools read held, or not on chain.
    fn whole(&self, ctx: &Ctx, hubs: Option<&[PoolNote]>, now: Instant) -> bool {
        let looked_up = |coin: &Address| {
            let next = lock(&self.lookups).get(coin).copied();
            next.is_some_and(|at| at > now + LOOK_UP_FAILED)
        };
        let held = |key: &Address| !matches!(ctx.store.get(key), Got::NotHeld);
        let mut pools = Vec::new();
        for coin in &self.mints {
            self.pools_of(ctx, coin, &mut pools);
        }
        self.mints.iter().all(looked_up)
            && self.unlooked(ctx).is_empty()
            && hubs.is_some_and(|notes| notes.iter().all(|n| held(&n.pool)))
            && pools.iter().all(|(_, reads)| reads.iter().all(held))
    }

    /// The chosen coins not looked at in full.
    fn unlooked(&self, ctx: &Ctx) -> Vec<Address> {
        self.mints
            .iter()
            .filter(|coin| ctx.index.looked(coin) != Looked::Complete)
            .copied()
            .collect()
    }
}

/// The ask a chosen coin is looked for with: a thousand atoms of the
/// first hub that is not the coin, for it, in one step, on every venue.
fn look_for(ctx: &Ctx, coin: Address) -> Option<Asked> {
    let hub = *ctx.settings.route.hubs.iter().find(|h| **h != coin)?;
    Some(one_step(hub, coin))
}

/// A thousand atoms of `input` for `output`, in one step, on every venue.
fn one_step(input: Address, output: Address) -> Asked {
    Asked {
        ask: Ask {
            input,
            output,
            amount: 1_000,
            mode: Mode::ExactIn,
            slippage_bps: 50,
            max_steps: 1,
            venues: VenueSet::ALL,
            split: false,
            deposit: None,
            reserve_keys: 0,
            limits: Limits::NONE,
            work: LOOK_WORK,
            until: None,
            sample_deep: false,
        },
        facts: Facts::default(),
    }
}

/// **The pools between the core hubs** (the first [`CORE_HUBS`] of
/// `route.hubs`: SOL, USDC, USDT), looked for as a coin never seen is:
/// the directory's notes of each pair of them, the provider's lookup of
/// each core hub's pools and the build's sources, of which those between
/// two core hubs are kept, each once. First, of each hub with the others,
/// the deepest pool at the venues' fee tiers
/// ([`tiers`](crate::tasks::cold::discover::tiers)) that reads
/// [`HUB_TIER_READS`] accounts at most: a lookup may name none of a
/// concentrated venue.
/// `None` where a read or a lookup failed, or a lookup was not answered
/// within [`HUB_LOOK`]: they are looked for again at the next look.
async fn hub_pools(ctx: &Arc<Ctx>) -> Option<Vec<PoolNote>> {
    use crate::tasks::cold::discover::tiers;
    let core: Vec<Address> = (ctx.settings.route.hubs.iter())
        .take(CORE_HUBS)
        .copied()
        .collect();
    let mut at_tiers = Vec::new();
    for (n, hub) in core.iter().enumerate() {
        let others = core[n + 1..].to_vec();
        at_tiers.extend(tiers(ctx, *hub, others, 1, HUB_TIER_READS).await?);
    }
    let (timer, until) = (ctx.threads.timer(), Instant::now() + HUB_LOOK);
    let (dir, pairs) = (ctx.dir.clone(), core.clone());
    let mut noted = ctx.threads.blocking(move || {
        let (mut all, mut out) = (Vec::new(), Vec::new());
        for (n, a) in pairs.iter().enumerate() {
            for b in &pairs[n + 1..] {
                if dir.pools_of(a, Some(b), &mut out).is_ok() {
                    all.append(&mut out);
                }
            }
        }
        all
    });
    let mut found: Vec<PoolNote> = (crate::tasks::cold::within(&mut noted, &timer, until).await)
        .flatten()
        .unwrap_or_default();
    found.extend(at_tiers);
    let mut failed = false;
    let lookup = ctx.reader.abilities().market_lookup;
    for hub in &core {
        if lookup {
            let mut asked = ctx.reader.pools_of(hub);
            match crate::tasks::cold::within(&mut asked, &timer, until).await {
                Some(Ok(notes)) => found.extend(notes.into_iter().flatten()),
                Some(Err(ReadError::NotOffered)) => {}
                _ => failed = true,
            }
        }
        for source in &ctx.extras.cold {
            let mut asked = source.pools_of(hub);
            match crate::tasks::cold::within(&mut asked, &timer, until).await {
                Some(Ok(notes)) => found.extend(notes),
                _ => failed = true,
            }
        }
    }
    if failed {
        return None;
    }
    found.retain(|n| {
        n.mints[0] != n.mints[1]
            && n.mints.iter().all(|mint| core.contains(mint))
            && ctx.registry.by_id(n.venue).is_some()
    });
    found.sort_unstable_by_key(|n| n.pool);
    found.dedup_by_key(|n| n.pool);
    Some(found)
}

/// **Reads the pools between the core hubs `notes` names**, as a
/// discovery reads what it found: the pools and the accounts their notes
/// name, in rounds, by the core hub each is of, waited for within
/// [`HUB_LOOK`]. Nothing of them is asked of the feed.
async fn read_hub_pools(ctx: &Arc<Ctx>, notes: &[PoolNote]) {
    let until = Instant::now() + HUB_LOOK;
    let mut left: Vec<&PoolNote> = notes.iter().collect();
    for hub in ctx.settings.route.hubs.iter().take(CORE_HUBS) {
        let (of, rest): (Vec<&PoolNote>, Vec<&PoolNote>) =
            left.into_iter().partition(|n| n.mints.contains(hub));
        left = rest;
        let Some(other) = of.first().and_then(|n| n.mints.iter().find(|m| *m != hub)) else {
            continue;
        };
        let of: Vec<PoolNote> = of.iter().map(|n| (*n).clone()).collect();
        let asked = one_step(*hub, *other);
        crate::tasks::cold::discover::read_found(ctx, *hub, &of, &asked, until).await;
    }
}

/// The venues' programs among `keys`, which the guard follows, and the
/// other keys.
fn guarded(ctx: &Ctx, keys: Vec<Address>) -> (Vec<Address>, Vec<Address>) {
    (keys.into_iter()).partition(|key| ctx.tasks.verify.follows(key))
}

/// **The venues' programs the feed took, read again** for the guard
/// ([`programs`](crate::tasks::verify::programs)), in a task of its own: no
/// pool reads them, and the code of one whose deploy nobody named is many
/// calls on an endpoint that caps its answers. `told` is given each with
/// the slot it was read at, or that it was not.
fn read_programs(
    ctx: &Arc<Ctx>,
    keys: Vec<Address>,
    told: impl Fn(&Light, Result<(Address, u64), Address>, Instant) + Send + 'static,
) {
    let task = ctx.clone();
    ctx.threads.task(async move {
        let ctx = task;
        let Some(light) = &ctx.tasks.profile.light else {
            return;
        };
        let read = crate::tasks::verify::programs(&ctx, &keys).await;
        let now = Instant::now();
        let slots = read.unwrap_or_default();
        for key in keys {
            let slot = slots.iter().find(|(of, _)| *of == key);
            told(light, slot.copied().ok_or(key), now);
        }
    });
}

/// **The programs whose transactions write a venue's pools**: the one its
/// swap calls, and those that own its pools where its swap is a wrapper's.
/// A fill is judged on what its pool held before it, which is known only
/// where every transaction that wrote the pool in the slot was streamed.
fn writers(info: &'static dad_venue::Info) -> impl Iterator<Item = Address> {
    std::iter::once(info.program).chain(info.pool_owners())
}

impl Task for Profile {
    /// The light profile's coins not chosen are a part of the ledger.
    fn parts(&self) -> Vec<PartSpec> {
        match self.light {
            Some(_) => vec![PART],
            None => Vec::new(),
        }
    }

    /// Every account a venue claims, by owner and bytes; every transaction
    /// that names a venue's program, or the one that owns its pools; the
    /// `Clock` and `Rent` sysvars.
    ///
    /// The light profile asks for the sysvars alone at the start: what it
    /// follows comes as it is found ([`Light::rank`]).
    fn watch(&self, want: &mut Want) {
        for key in [CLOCK_SYSVAR, RENT_SYSVAR] {
            if !want.keys.contains(&key) {
                want.keys.push(key);
            }
        }
        if self.light.is_some() {
            return;
        }
        if let Some(allow) = &self.allow {
            allow.watch(&self.registry, want);
        }
        for (_, w) in self.registry.watches().filter(|_| self.allow.is_none()) {
            let filter = OwnerFilter {
                owner: w.owner,
                prefix: w.prefix.to_vec(),
                len: w.len.and_then(|l| u32::try_from(l).ok()),
                at: None,
            };
            if !want.owners.contains(&filter) {
                want.owners.push(filter);
            }
        }
        for v in self.registry.venues() {
            for program in writers(v.info()) {
                if !want.programs.contains(&program) {
                    want.programs.push(program);
                }
            }
        }
    }

    /// The light profile keeps whether the feed of record streams
    /// transactions. The full profile stops the start on a feed of record
    /// that did not say it streams them: its vaults would be followed by
    /// nothing. The feed's abilities are what its endpoint said, or the
    /// baseline where it said nothing, so the refusal says both, and the
    /// setting that states them.
    fn feeds(&self, abilities: &[Abilities]) -> Result<(), StartError> {
        let Some(record) = abilities.first() else {
            return Ok(());
        };
        match &self.light {
            Some(light) => light.streams.store(record.transactions, Ordering::Relaxed),
            None if !record.transactions => {
                return Err(setting(
                    "profile.kind",
                    "the full profile follows its vaults through the feed's transactions, and \
                     the feed of record did not say it streams them: either its endpoint \
                     said it streams none, or it did not say what it streams (it answered no \
                     version), which the router cannot tell apart. If the endpoint streams \
                     transactions, say so with feed.transactions = true; if not, run \
                     profile.kind = light, which follows vaults by address",
                ));
            }
            None => {}
        }
        Ok(())
    }

    /// A key that comes to the store is one more to follow.
    fn written(&self, _w: &mut Writer<'_>, put: &Put, _write: &AccountWrite) {
        self.came(put);
    }

    /// On a feed stated to stream transactions, an account of a venue's
    /// program the feed pushes is counted until it pushes a transaction.
    /// What the writer lands of the node's reads does not come here.
    fn pushed(&self, e: &Event) {
        let Some((programs, start, unseen)) = &self.stated else {
            return;
        };
        match e {
            Event::Account(write) if programs.binary_search(&write.owner).is_ok() => {
                unseen.account(start.elapsed());
            }
            Event::Transaction(_) => unseen.transaction(),
            _ => {}
        }
    }

    /// The light profile's turns, in two tasks: what is asked of the
    /// feed worked out again and the feed's word taken; and what waits
    /// for the node, the chosen coins looked for and the keys due read.
    fn spawn(&self, ctx: &Arc<Ctx>, threads: &Threads) -> Result<(), StartError> {
        if self.light.is_none() {
            return Ok(());
        }
        let (task, timer) = (ctx.clone(), threads.timer());
        threads.task(async move {
            let ctx = task;
            let profile = &ctx.tasks.profile;
            let Some(light) = &profile.light else {
                return;
            };
            // What is asked of the feed and the feed's word, every tick:
            // nothing here waits for the node, so the keys followed are
            // the feed's word of at most a tick ago.
            let mut refresh_at = Instant::now();
            loop {
                if ctx.stop.is_stopped() {
                    return;
                }
                let now = Instant::now();
                let moved = light.moved(&ctx);
                if light.dirty.swap(false, Ordering::AcqRel) || moved || now >= refresh_at {
                    refresh_at = now + REFRESH;
                    light.rank(&ctx, &profile.registry, now);
                }
                light.pass(&ctx, now);
                timer.sleep(TICK).await;
            }
        });
        // The reads, in a task of their own: a node that answers late
        // holds back the next read and nothing else.
        let (task, timer) = (ctx.clone(), threads.timer());
        threads.task(async move {
            let ctx = task;
            let Some(light) = &ctx.tasks.profile.light else {
                return;
            };
            let mut look_at = Instant::now();
            // The pools between the core hubs, once a look found them.
            let mut hubs: Option<Vec<PoolNote>> = None;
            // Second reads made, waiting for the feed's head.
            let mut second: Vec<dad_source::Read> = Vec::new();
            loop {
                if ctx.stop.is_stopped() {
                    return;
                }
                let now = Instant::now();
                if now >= look_at {
                    look_at = now + LOOK_EVERY;
                    for coin in light.unlooked(&ctx) {
                        if let Some(asked) = look_for(&ctx, coin) {
                            let _ =
                                crate::tasks::cold::quote(&ctx, &asked, crate::quote::Kind::Quote)
                                    .await;
                        }
                    }
                    // The provider's lookup of each chosen coin, whatever
                    // already routes it.
                    for coin in light.lookups_due(Instant::now()) {
                        if let Some(asked) = look_for(&ctx, coin) {
                            let answered =
                                crate::tasks::cold::discover::chosen(&ctx, coin, &asked, HUB_LOOK)
                                    .await;
                            light.looked_up(coin, answered, Instant::now());
                        }
                    }
                    // The pools between the core hubs: looked for until a
                    // look answered, then read where the store does not
                    // hold them (all at first, one it let go later).
                    if hubs.is_none() {
                        hubs = hub_pools(&ctx).await;
                    }
                    if let Some(notes) = &hubs {
                        let gone: Vec<PoolNote> = (notes.iter())
                            .filter(|n| matches!(ctx.store.get(&n.pool), Got::NotHeld))
                            .cloned()
                            .collect();
                        if !gone.is_empty() {
                            read_hub_pools(&ctx, &gone).await;
                        }
                    }
                }
                // What a chosen pool reads and the store does not hold.
                let lacking = light.lacking(&ctx, Instant::now());
                if !lacking.is_empty() {
                    if let Ok(reads) = ctx.reader.accounts(&lacking, Lane::Background).await {
                        // What is answered not on chain below the slot it
                        // was named at waits for its next read.
                        let fresh =
                            (reads.len() == lacking.len()).then(|| light.fresh(&ctx, reads, |_| 0));
                        if let Some((reads, _)) = fresh {
                            let n = reads.len() as u64;
                            if land(&ctx, &timer, vec![Post::Read(reads)]).await {
                                light.brought.fetch_add(n, Ordering::Relaxed);
                            }
                        }
                    }
                }
                let (programs, keys) = guarded(&ctx, light.due(Instant::now()));
                if !programs.is_empty() {
                    read_programs(&ctx, programs, |light, read, now| match read {
                        Ok((key, slot)) => light.read(&[(key, slot)], now),
                        Err(key) => light.again(&[key], now),
                    });
                }
                if !keys.is_empty() {
                    match ctx.reader.accounts(&keys, Lane::Background).await {
                        Ok(reads) if reads.len() == keys.len() => {
                            let (reads, stale) = light.fresh(&ctx, reads, |_| 0);
                            light.again(&stale, Instant::now());
                            let slots: Vec<(Address, u64)> =
                                reads.iter().map(|r| (r.key, r.slot)).collect();
                            let asks = vec![Post::Read(reads)];
                            if land(&ctx, &timer, asks).await {
                                light.read(&slots, Instant::now());
                            } else {
                                light.again(&keys, Instant::now());
                            }
                        }
                        _ => light.again(&keys, Instant::now()),
                    }
                    light.pass(&ctx, Instant::now());
                }
                // The second reads: a batch a turn, asked for while the
                // batches before it wait for the feed's head, each
                // compared once the head is past its slot.
                let head = ctx.store.head();
                if second.len() < SECOND_WAITING {
                    let mut due = light.second_due(Instant::now(), head);
                    let (programs, _) = guarded(&ctx, due.iter().map(|(key, _)| *key).collect());
                    if !programs.is_empty() {
                        let pasts: BTreeMap<Address, u64> = due.iter().copied().collect();
                        due.retain(|(key, _)| !programs.contains(key));
                        read_programs(&ctx, programs, move |light, read, now| match read {
                            Ok((key, slot)) => {
                                light.seconded(&key, pasts.get(&key) <= Some(&slot), now)
                            }
                            Err(key) => light.seconded(&key, false, now),
                        });
                    }
                    if !due.is_empty() {
                        let keys: Vec<Address> = due.iter().map(|(key, _)| *key).collect();
                        let read = ctx.reader.accounts(&keys, Lane::Background).await;
                        let now = Instant::now();
                        match read {
                            Ok(reads) if reads.len() == keys.len() => {
                                for (read, (_, past)) in reads.into_iter().zip(&due) {
                                    if read.slot >= *past {
                                        second.push(read);
                                    } else {
                                        light.seconded(&read.key, false, now);
                                    }
                                }
                            }
                            _ => keys.iter().for_each(|key| light.seconded(key, false, now)),
                        }
                    }
                }
                let head = ctx.store.head();
                let settled =
                    |read: &dad_source::Read| head >= read.slot.saturating_add(CONFIRM_SETTLE);
                if second.iter().any(settled) {
                    let (ready, wait): (Vec<_>, Vec<_>) =
                        std::mem::take(&mut second).into_iter().partition(settled);
                    second = wait;
                    let (lost, same): (Vec<_>, Vec<_>) = ready
                        .into_iter()
                        .partition(|read| missed(&ctx.store.get(&read.key), read));
                    let now = Instant::now();
                    for read in &same {
                        light.seconded(&read.key, true, now);
                    }
                    if !lost.is_empty() {
                        let keys: Vec<Address> = lost.iter().map(|read| read.key).collect();
                        let landed = land(&ctx, &timer, vec![Post::Read(lost)]).await;
                        if landed {
                            light
                                .repaired
                                .fetch_add(keys.len() as u64, Ordering::Relaxed);
                        }
                        let now = Instant::now();
                        keys.iter().for_each(|key| light.seconded(key, landed, now));
                    }
                }
                if !light.loaded.load(Ordering::Relaxed)
                    && light.whole(&ctx, hubs.as_deref(), Instant::now())
                {
                    light.loaded.store(true, Ordering::Release);
                    ctx.ready.signal.give();
                }
                timer.sleep(TICK).await;
            }
        });
        Ok(())
    }

    fn said(&self, ctx: &Ctx, view: &mut ReadyView) {
        let unseen = self.stated.as_ref();
        if let Some((count, over)) = unseen.and_then(|s| s.2.unseen(ctx.times.unseen)) {
            view.warnings.push(Said {
                code: Warning::TransactionsUnseen,
                name: None,
                detail: format!(
                    "the feed pushed {count} accounts of the venues' programs over {} s and no \
                     transaction: feed.transactions = true is stated and the feed streams \
                     none, so the full profile's vaults are followed by nothing",
                    over.as_secs()
                ),
            });
        }
        let Some(light) = &self.light else {
            return;
        };
        if !light.streams.load(Ordering::Relaxed) {
            view.warnings.push(Said {
                code: Warning::FeedWithoutTransactions,
                name: None,
                detail: "the light profile follows vaults by address".to_string(),
            });
        }
        if !light.loaded.load(Ordering::Acquire) && light.born.elapsed() < LOAD_MOST {
            view.reds.push(Said {
                code: Code::ChosenUnread,
                name: None,
                detail: String::new(),
            });
        }
        let f = light.followed();
        let c = f.counted;
        if f.untaken_since
            .is_some_and(|since| since.elapsed() >= UNTAKEN_FOR)
        {
            view.warnings.push(Said {
                code: Warning::ChosenUnfollowed,
                name: None,
                detail: format!(
                    "{} of the {} accounts of the chosen coins are not in the feed's \
                     subscription, which names {} keys of the {} asked for: a quote through \
                     their pools reads them at each request",
                    c.chosen_untaken, c.chosen, c.feed_keys, c.asked
                ),
            });
        }
        if f.unanswered_since
            .is_some_and(|since| since.elapsed() >= UNANSWERED_FOR)
        {
            view.warnings.push(Said {
                code: Warning::SubscriptionUnanswered,
                name: None,
                detail: format!(
                    "{} of the {} keys the feed subscribed wait for its provider to say it \
                     applied the subscription, and {} are followed: until it does their pools \
                     are quoted from memory only within {FRESH_SLOTS} slots of a read",
                    c.unanswered, c.taken, c.followed
                ),
            });
        }
    }

    fn report(&self, ctx: &Ctx, out: &mut dyn Report) {
        out.counter(
            "quotes_gated_read_total",
            "Reads made for a request of the pools behind the gate its search met (a hole in the feed being repaired, a slot the chain left not read again), 32 pools a read, two reads a request at most.",
            &[],
            self.gated_reads.load(Ordering::Relaxed),
        );
        out.counter(
            "quotes_gated_refused_total",
            "Requests refused (reread_gate) because a pool behind the gate their search met was still behind once read (a node behind the feed), or more were behind than two reads bring.",
            &[],
            self.gated_refused.load(Ordering::Relaxed),
        );
        let Some(light) = &self.light else {
            return;
        };
        let c = light.followed().counted;
        let n = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
        for (state, count) in [
            ("asked", c.asked),
            ("subscribed", c.taken),
            ("unanswered", c.unanswered),
            ("followed", c.followed),
        ] {
            out.gauge(
                "profile_keys",
                "Accounts the light profile asks the feed for by address, those the feed said it subscribed, those of them its provider did not yet say it applied, and those followed (subscribed, applied, read once more).",
                &[("state", state)],
                n(count),
            );
        }
        out.gauge(
            "profile_chosen_keys",
            "Accounts of the chosen coins asked of the feed.",
            &[],
            n(c.chosen),
        );
        out.gauge(
            "profile_chosen_keys_unfollowed",
            "Accounts of the chosen coins the feed did not subscribe; readiness warns chosen_unfollowed.",
            &[],
            n(c.chosen_untaken),
        );
        for (state, count) in [("held", c.pools), ("followed", c.pools_followed)] {
            out.gauge(
                "profile_pools",
                "Pools of the coins asked of the feed, and those every account of which was followed when the keys were last worked out: the others are quoted only on a read at most 8 slots old. A quote judges the state it reads, not this count.",
                &[("state", state)],
                n(count),
            );
        }
        out.gauge(
            "profile_coins_other",
            "Coins not chosen that requests brought and that are asked of the feed; 256 at most (the part profile.coins).",
            &[],
            n(lock(&light.others).coins.len()),
        );
        out.counter(
            "profile_quotes_gated_total",
            "Quotes from memory refused (reread_gate) because every route left goes through a pool the feed does not follow whose state is older than 8 slots.",
            &[],
            light.gated.load(Ordering::Relaxed),
        );
        out.counter(
            "profile_pools_left_out_total",
            "Pools the search of a quote from memory read and left out, counted once a quote: not followed by the feed and of a state older than 8 slots. A search reads a leg's pools only where the legs after it reach the other end: a pool on no route of the ask is not counted. Such a quote covers the pools the feed follows.",
            &[],
            light.left_out.load(Ordering::Relaxed),
        );
        out.counter(
            "profile_quotes_reread_total",
            "Reads made for a request of the pools of its pair that the feed does not follow, 32 pools a read, profile.reread_limit pools a request at most (64 by default, two reads).",
            &[],
            light.reread.load(Ordering::Relaxed),
        );
        out.counter(
            "profile_quotes_reread_limit_total",
            "Requests refused (reread_limit) because their pair has more pools the feed does not follow, older than 8 slots, than a request reads (profile.reread_limit, 64 by default). What a request read is held: one within 8 slots reads the next ones.",
            &[],
            light.limited.load(Ordering::Relaxed),
        );
        out.counter(
            "profile_keys_brought_total",
            "Accounts read with no request asking because a chosen coin's pool reads them and the store did not hold them.",
            &[],
            light.brought.load(Ordering::Relaxed),
        );
        out.counter(
            "profile_keys_stale_total",
            "Accounts read not on chain below the slot a pool named them at, or below the end of the last hole in the feed where later: a node behind the feed, no absence; not landed, read again.",
            &[],
            light.stale.load(Ordering::Relaxed),
        );
        out.counter(
            "profile_keys_repaired_total",
            "Accounts whose second confirming read, 16 slots after the read that made them followed, found the node holding what the feed had not brought: landed from that read. A provider that loses writes when a subscription changes shows here.",
            &[],
            light.repaired.load(Ordering::Relaxed),
        );
        let _ = ctx;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `word` as the feed's `said`th, of its `sent`th subscription.
    fn numbered(said: u64, sent: u64, word: Took) -> Took {
        Took { said, sent, ..word }
    }

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    /// **A request asks for no more bytes in one read than an answer
    /// holds**, nor more keys; an account longer than that is alone.
    #[test]
    fn a_requests_reads_are_cut_by_keys_and_by_bytes() {
        // Accounts not held yet weigh what they may be: sixty-four arrays
        // are three answers, where counted as nothing they were one, past
        // the provider's cap.
        let unread: Vec<Address> = (0..64).map(key).collect();
        assert_eq!(chunks(&unread, |_| UNREAD_BYTES).len(), 3);
        let cut = |lens: &[usize]| -> Vec<usize> {
            let keys: Vec<Address> = (0..lens.len())
                .map(|n| Address::new_from_array([u8::try_from(n).expect("few"); 32]))
                .collect();
            let reads = chunks(&keys, |key| lens[usize::from(key.as_array()[0])]);
            assert_eq!(reads.concat(), keys);
            reads.iter().map(|read| read.len()).collect()
        };
        assert_eq!(cut(&[]), [0; 0]);
        assert_eq!(cut(&[165; 250]), [100, 100, 50]);
        // Arrays of ten kilobytes: twenty-five of them are 256,000 bytes.
        assert_eq!(cut(&[10_240; 60]), [25, 25, 10]);
        assert_eq!(cut(&[165, CHUNK_BYTES + 1, 165]), [1, 1, 1]);
    }

    /// **A light profile asks for no account by owner of its own**: what
    /// the other tasks ask first, then each key once, in the order
    /// given, and the transactions of the pools beside the others'.
    #[test]
    fn a_light_want_is_the_other_tasks_then_each_key_once_in_its_rank() {
        let base = Want {
            owners: Vec::new(),
            keys: vec![key(9), key(1)],
            programs: vec![key(7)],
        };
        let want = light_want(
            &base,
            vec![key(3), key(1), key(2), key(3)],
            vec![key(2), key(7)],
        );
        assert!(want.owners.is_empty());
        assert_eq!(want.keys, [key(9), key(1), key(3), key(2)]);
        assert_eq!(want.programs, [key(7), key(2)]);
    }

    /// **A key is followed only on the feed's word, then a read**: asked
    /// while the feed did not say it took it; taken while its provider
    /// was not heard; read at once, past the head, when it was; and a key
    /// the feed drops is asked again, whatever it was.
    #[test]
    fn a_key_goes_from_asked_to_read_on_the_feeds_word_alone() {
        let now = Instant::now();
        let read = State::Read { at: now, past: 101 };
        for heard in [Heard::Sent, Heard::Answered, Heard::Untold] {
            assert_eq!(
                next_state(State::Asked, false, heard, now, 100),
                State::Asked
            );
            assert_eq!(
                next_state(State::Followed, false, heard, now, 100),
                State::Asked,
                "a key the feed dropped"
            );
            assert_eq!(
                next_state(State::Followed, true, heard, now, 100),
                State::Followed
            );
            assert_eq!(next_state(read, true, heard, now, 200), read);
        }
        assert_eq!(
            next_state(State::Asked, true, Heard::Sent, now, 100),
            State::Taken
        );
        assert_eq!(
            next_state(State::Taken, true, Heard::Sent, now, 100),
            State::Taken
        );
        assert_eq!(
            next_state(State::Asked, true, Heard::Answered, now, 100),
            read
        );
        assert_eq!(
            next_state(State::Taken, true, Heard::Answered, now, 100),
            read
        );
        // A source that cannot tell is given the wait, once.
        let waited = State::Read {
            at: now + CONFIRM_AFTER,
            past: 0,
        };
        assert_eq!(
            next_state(State::Asked, true, Heard::Untold, now, 100),
            waited
        );
        assert_eq!(
            next_state(waited, true, Heard::Untold, now + TICK, 100),
            waited
        );
    }

    /// **The coins not chosen are bounded by count and by age**: one more
    /// than the most lets go of the one asked for longest ago, a coin
    /// asked for again is the freshest, none is refused, and a coin not
    /// asked for the age is let go.
    #[test]
    fn the_coins_not_chosen_let_go_of_the_least_fresh_first() {
        let t0 = Instant::now();
        let at = |s: u64| t0 + Duration::from_secs(s);
        let mut others = Others::new(t0);
        assert_eq!(others.touch(key(1), at(0), 3), (true, None));
        assert_eq!(others.touch(key(2), at(1), 3), (true, None));
        assert_eq!(others.touch(key(3), at(2), 3), (true, None));
        // Asked for again: not new, and now the freshest.
        assert_eq!(others.touch(key(1), at(3), 3), (false, None));
        assert_eq!(others.freshest_first(), [key(1), key(3), key(2)]);
        // One more: the least fresh goes, and the new one is in.
        assert_eq!(others.touch(key(4), at(4), 3), (true, Some(key(2))));
        assert_eq!(others.freshest_first(), [key(4), key(1), key(3)]);
        assert_eq!(others.coins.len(), 3);
        // By age: asked for at 2, 3 and 4 s; at 12.5 s with 10 s the
        // first is let go.
        assert_eq!(
            others.expire(t0 + Duration::from_millis(12_500), Duration::from_secs(10)),
            1
        );
        assert_eq!(others.freshest_first(), [key(4), key(1)]);
        // A bound of none still takes the coin asked for.
        let mut one = Others::new(t0);
        assert_eq!(one.touch(key(1), at(0), 0), (true, None));
        assert_eq!(one.touch(key(2), at(1), 0), (true, Some(key(1))));
        assert_eq!(one.coins.len(), 1);
    }

    /// **A request that names a coin not chosen already held takes no
    /// lock** (review 3 of P2.1.19, N6): while the lock of the coins not
    /// chosen is held elsewhere, the coin is marked asked for, and is the
    /// freshest once the lock is let go; a coin not held is not marked
    /// so, and is for the lock to take.
    #[test]
    fn a_coin_not_chosen_already_held_is_marked_asked_for_with_no_lock() {
        let profile = light(&[key(9)]);
        let light = profile.light.as_ref().expect("light");
        let now = Instant::now();
        {
            let mut others = lock(&light.others);
            others.touch(key(1), now, 3);
            others.touch(key(2), now, 3);
            light.known.replace(Some(Arc::new(others.known())));
        }
        assert_eq!(lock(&light.others).freshest_first(), [key(2), key(1)]);
        let held = lock(&light.others);
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::scope(|s| {
            s.spawn(move || tx.send(light.touched(&key(1))));
            let marked = rx.recv_timeout(Duration::from_secs(2));
            drop(held);
            assert_eq!(marked, Ok(true), "waited for the lock");
        });
        assert_eq!(lock(&light.others).freshest_first(), [key(1), key(2)]);
        assert!(!light.touched(&key(3)), "a coin not held");
    }

    fn light(mints: &[Address]) -> Profile {
        let text: Vec<String> = mints.iter().map(Address::to_string).collect();
        let text = format!("[profile]\nkind = light\nmints = {}", text.join(","));
        let settings = Settings::read(&text, Vec::<(String, String)>::new()).expect("settings");
        let registry = Arc::new(Registry::new(Vec::new()).expect("an empty registry"));
        Profile::new(&settings, &registry).expect("a light profile")
    }

    /// **The full profile asks for the transactions of the program a venue's
    /// swap calls and of the one that owns its pools**, each once, and
    /// counts both among those a feed that streams transactions shows.
    ///
    /// Red before: the program that owns the pools was not asked for.
    #[test]
    fn a_wrapped_venues_transactions_are_asked_of_both_its_programs() {
        use dad_venue::Venue;
        let kit = dad_testkit::KIT_VAULTS.info().program;
        let wrapper = dad_testkit::wrapped::WRAPPER;
        let settings = "[feed]\ntransactions = true";
        let settings = Settings::read(settings, Vec::<(String, String)>::new()).expect("settings");
        let asked = |venues: Vec<&'static dyn Venue>| {
            let registry = Arc::new(Registry::new(venues).expect("a registry"));
            let profile = Profile::new(&settings, &registry).expect("a full profile");
            let mut want = Want::default();
            profile.watch(&mut want);
            let (mut stated, _, _) = profile.stated.expect("stated");
            stated.sort_unstable();
            let mut programs = want.programs.clone();
            programs.sort_unstable();
            assert_eq!(programs, stated);
            want.programs
        };
        assert_eq!(asked(vec![&dad_testkit::KIT_WRAPPED]), [wrapper, kit]);
        assert_eq!(
            asked(vec![&dad_testkit::KIT_VAULTS, &dad_testkit::KIT_WRAPPED]),
            [kit, wrapper]
        );
        // A venue of one program: as before.
        assert_eq!(asked(vec![&dad_testkit::KIT_VAULTS]), [kit]);
    }

    /// **A key that comes to the store is one more to ask for**: the put
    /// of a new key says the order is to be worked out again, and no
    /// other put does.
    #[test]
    fn a_new_key_in_the_store_has_the_subscription_worked_out_again() {
        let profile = light(&[key(1)]);
        let dirty = |p: &Profile| {
            let light = p.light.as_ref().expect("light");
            light.dirty.swap(false, Ordering::AcqRel)
        };
        assert!(dirty(&profile), "from the start");
        for put in [
            Put::Replaced(dad_store::RowId::NONE),
            Put::Older(dad_store::RowId::NONE),
            Put::Unwanted,
        ] {
            profile.came(&put);
            assert!(!dirty(&profile), "{put:?}");
        }
        profile.came(&Put::New(dad_store::RowId::NONE));
        assert!(dirty(&profile));
    }

    /// **A feed stated to stream transactions that streams none is
    /// seen**: accounts of the venues' programs that keep coming for a
    /// minute with no transaction; not before a minute, not from one
    /// account, and a transaction says the feed streams them, from which
    /// the minute is counted again.
    #[test]
    fn accounts_that_keep_coming_with_no_transaction_are_seen_after_a_minute() {
        let at = Duration::from_secs;
        let unseen = Unseen::default();
        assert_eq!(unseen.unseen(UNSEEN_FOR), None);
        unseen.account(at(0));
        assert_eq!(unseen.unseen(UNSEEN_FOR), None, "one account");
        unseen.account(at(59));
        assert_eq!(unseen.unseen(UNSEEN_FOR), None, "not a minute yet");
        unseen.account(at(60));
        assert_eq!(unseen.unseen(UNSEEN_FOR), Some((3, at(60))));
        // Said while nothing changes, and counted on.
        unseen.account(at(90));
        assert_eq!(unseen.unseen(UNSEEN_FOR), Some((4, at(90))));
        unseen.transaction();
        assert_eq!(unseen.unseen(UNSEEN_FOR), None, "it streams them");
        unseen.account(at(100));
        unseen.account(at(159));
        assert_eq!(
            unseen.unseen(UNSEEN_FOR),
            None,
            "a minute from the transaction on"
        );
        unseen.account(at(161));
        assert_eq!(unseen.unseen(UNSEEN_FOR), Some((3, at(61))));
        // Only a full profile on a feed stated to stream them counts.
        assert!(light(&[key(1)]).stated.is_none());
        let stated = |text: &str| {
            let settings = Settings::read(text, Vec::<(String, String)>::new()).expect("settings");
            let registry = Arc::new(Registry::new(Vec::new()).expect("an empty registry"));
            let profile = Profile::new(&settings, &registry).expect("a full profile");
            profile.stated.is_some()
        };
        assert!(stated("[feed]\ntransactions = true"));
        assert!(!stated("[feed]\ntransactions = false"));
        assert!(!stated(""));
    }

    /// **What the feed says of a want is not said of a later ask**: a key
    /// let go and asked for again is asked by a later want, and the keys
    /// the feed took of an earlier one, though they name it, do not make
    /// it taken; the feed's word of that want or a later one does.
    #[test]
    fn a_key_asked_again_is_not_taken_on_the_word_of_an_earlier_want() {
        let profile = light(&[key(1)]);
        let light = profile.light.as_ref().expect("light");
        let now = Instant::now();
        let asked = Key::asked;
        {
            let mut f = light.followed();
            f.keys.insert(key(2), asked(3));
            f.keys.insert(key(3), asked(5));
        }
        let state = |n: u8| light.followed().keys[&key(n)].state;
        let said = |version: u64| Took::new(version, vec![key(2), key(3)], Heard::Sent);
        light.take(&numbered(1, 1, said(4)), now, 100);
        assert_eq!((state(2), state(3)), (State::Taken, State::Asked));
        assert_eq!(light.followed().counted.unanswered, 1);
        light.take(&numbered(2, 2, said(5)), now, 100);
        assert_eq!((state(2), state(3)), (State::Taken, State::Taken));
        // Nothing is followed, and no key published as followed.
        assert!(light
            .keys
            .with(|keys| keys.is_none_or(|k| k.keys.is_empty())));
    }

    /// **The keys published say which word of the feed they are of**:
    /// the word's own numbers, published again when the number moves
    /// though the keys did not, so that a view compares its number with
    /// the feed's.
    #[test]
    fn the_keys_published_carry_the_number_of_the_feeds_word() {
        let profile = light(&[key(1)]);
        let light = profile.light.as_ref().expect("light");
        let now = Instant::now();
        let state = State::Followed;
        light.followed().keys.insert(
            key(2),
            Key {
                state,
                ..Key::asked(1)
            },
        );
        let word = Took::new(1, vec![key(2)], Heard::Answered);
        let published = || {
            let numbers = |k: &Keys| (k.keys.clone(), k.said, k.sent);
            light.keys.with(|k| k.map(numbers))
        };
        light.take(&numbered(3, 1, word.clone()), now, 100);
        assert_eq!(published(), Some((vec![key(2)], 3, 1)));
        light.take(&numbered(4, 1, word), now, 100);
        assert_eq!(published(), Some((vec![key(2)], 4, 1)));
        // A word that does not name the key: followed no more.
        let without = Took::new(1, Vec::new(), Heard::Sent);
        light.take(&numbered(5, 2, without), now, 100);
        assert_eq!(published(), Some((Vec::new(), 5, 2)));
    }

    /// **A subscription the profile did not see puts every key back to
    /// asked.** Four keys, one in each state past asked, and a second
    /// read owed. The next subscription, and its answer, keep each where
    /// it is. A word two subscriptions on, which names them all, makes
    /// none of them followed: not answered yet, each is taken and owes
    /// no second read; answered, each is to be read past the head, the
    /// one that was followed too, and no key is published as followed.
    #[test]
    fn a_word_more_than_one_subscription_on_puts_every_key_back_to_asked() {
        let profile = light(&[key(1)]);
        let light = profile.light.as_ref().expect("light");
        let now = Instant::now();
        let all = vec![key(2), key(3), key(4), key(5)];
        let read = State::Read { at: now, past: 50 };
        let reading = State::Reading { past: 50 };
        let states = [State::Followed, read, reading, State::Taken];
        let set = |light: &Light| {
            let mut f = light.followed();
            for (key, state) in all.iter().zip(states) {
                let second = match state {
                    State::Followed => Second::Due { at: now, past: 66 },
                    _ => Second::No,
                };
                let held = Key {
                    state,
                    second,
                    ..Key::asked(1)
                };
                f.keys.insert(*key, held);
            }
        };
        let held = |light: &Light| -> Vec<State> {
            let f = light.followed();
            all.iter().map(|key| f.keys[key].state).collect()
        };
        let published = |light: &Light| light.keys.with(|k| k.map(|k| k.keys.clone()));
        let word = |heard: Heard| Took::new(1, all.clone(), heard);
        set(light);
        light.followed().word = (7, 3);
        // The word the states are of, then the next subscription: one
        // subscription on, and each key keeps its state.
        light.take(&numbered(7, 3, word(Heard::Sent)), now, 100);
        assert_eq!(held(light), states);
        light.take(&numbered(8, 4, word(Heard::Sent)), now, 100);
        assert_eq!(held(light), states);
        assert_eq!(published(light), Some(vec![key(2)]));
        // Two subscriptions on: the fifth was said and never seen here.
        light.take(&numbered(10, 6, word(Heard::Sent)), now, 100);
        assert_eq!(held(light), [State::Taken; 4]);
        assert_eq!(light.followed().keys[&key(2)].second, Second::No);
        assert_eq!(published(light), Some(Vec::new()));
        // Its answer is of the same subscription: read past the head.
        light.take(&numbered(11, 6, word(Heard::Answered)), now, 100);
        let again = State::Read { at: now, past: 101 };
        assert_eq!(held(light), [again; 4]);
        assert_eq!(published(light), Some(Vec::new()));
        // A read made for the key before that word says nothing of it.
        light.read(&[(key(4), 101)], now);
        assert_eq!(held(light), [again; 4]);
        // Seen already answered, two subscriptions on, it is the same.
        set(light);
        light.take(&numbered(13, 8, word(Heard::Answered)), now, 200);
        let again = State::Read { at: now, past: 201 };
        assert_eq!(held(light), [again; 4]);
        assert_eq!(published(light), Some(Vec::new()));
    }

    /// **A word older than the last one taken changes nothing**: of two
    /// tasks that take the feed's word, the one that loaded its word
    /// first may come second, and its word, answered, would send a key
    /// to be read that the later word has not been answered for.
    #[test]
    fn a_word_older_than_the_last_taken_changes_nothing() {
        let profile = light(&[key(1)]);
        let light = profile.light.as_ref().expect("light");
        let now = Instant::now();
        light.followed().keys.insert(key(2), Key::asked(1));
        let state = || light.followed().keys[&key(2)].state;
        let published = || light.keys.with(|k| k.map(|k| k.said));
        let older = numbered(4, 2, Took::new(1, vec![key(2)], Heard::Answered));
        let newer = numbered(5, 3, Took::new(1, vec![key(2)], Heard::Sent));
        light.take(&newer, now, 100);
        assert_eq!((state(), published()), (State::Taken, Some(5)));
        light.take(&older, now, 100);
        assert_eq!((state(), published()), (State::Taken, Some(5)));
        assert_eq!(light.followed().word, (5, 3));
        // The later word's answer, when it comes, is taken.
        light.take(&numbered(6, 3, older), now, 100);
        assert_eq!(state(), State::Read { at: now, past: 101 });
    }

    /// **A state is served from memory within eight slots of its read,
    /// or where every account it reads is followed**: one account that
    /// is not, among those that are, and it is not; nine slots are too
    /// old; with no key followed nothing older than eight slots is. A
    /// key is found whole: one that shares its first eight bytes with a
    /// key followed, and only those, is not followed.
    #[test]
    fn a_state_is_served_when_fresh_or_when_all_it_reads_is_followed() {
        // Three keys that share their first eight bytes, in the order of
        // the addresses, between two that do not.
        let twin = |last: u8| {
            let mut bytes = [5; 32];
            bytes[31] = last;
            Address::new_from_array(bytes)
        };
        let held = vec![key(1), key(2), key(4), twin(1), twin(3), twin(9), key(7)];
        let keys = Keys::new(held, 0, 4);
        assert!(keys.keys.is_sorted());
        for held in &keys.keys {
            assert!(keys.has(held), "{held}");
        }
        for not in [
            key(0),
            key(3),
            key(5),
            key(6),
            key(8),
            twin(0),
            twin(2),
            twin(10),
        ] {
            assert!(!keys.has(&not), "{not}");
        }
        assert!(!Keys::default().has(&key(1)));
        let followed = Some(&keys);
        let reads = |keys: &[u8]| keys.iter().map(|n| key(*n)).collect::<Vec<_>>().into_iter();
        assert!(serves(1_000, reads(&[1, 2, 4]), followed, None));
        assert!(serves(1_000, reads(&[7]), followed, None));
        assert!(serves(1_000, [twin(3), key(1)].into_iter(), followed, None));
        assert!(!serves(1_000, reads(&[1, 2, 3]), followed, None));
        assert!(!serves(1_000, reads(&[3, 1]), followed, None));
        assert!(!serves(
            1_000,
            [key(1), twin(2)].into_iter(),
            followed,
            None
        ));
        assert!(serves(FRESH_SLOTS, reads(&[3]), followed, None));
        assert!(!serves(FRESH_SLOTS + 1, reads(&[3]), followed, None));
        assert!(serves(FRESH_SLOTS, reads(&[1]), None, None));
        assert!(!serves(FRESH_SLOTS + 1, reads(&[1]), None, None));
        let none = Keys::default();
        assert!(!serves(FRESH_SLOTS + 1, reads(&[1]), Some(&none), None));
        // The feed spoke since the keys were worked out: a key its
        // present word does not name is followed no more, one it names
        // still is, and its word alone makes no key followed.
        let word = Took::new(9, vec![key(1), key(2), key(3), key(7)], Heard::Sent);
        let word = Some(&word);
        assert!(serves(1_000, reads(&[1, 2, 7]), followed, word));
        assert!(!serves(1_000, reads(&[1, 2, 4]), followed, word));
        assert!(!serves(1_000, reads(&[4]), followed, word));
        assert!(!serves(1_000, reads(&[3]), followed, word));
        assert!(serves(FRESH_SLOTS, reads(&[4]), followed, word));
        assert!(!serves(FRESH_SLOTS + 1, reads(&[1]), None, word));
        // The keys are of the feed's fourth subscription. Its answer and
        // the next subscription are judged key by key, as above; a word
        // two subscriptions on makes no key followed, though it names
        // every one: the fifth, seen by nobody, may have left any out.
        let all = keys.keys.clone();
        let on = |sent: u64| numbered(9, sent, Took::new(9, all.clone(), Heard::Answered));
        assert!(serves(1_000, reads(&[1, 2, 7]), followed, Some(&on(4))));
        assert!(serves(1_000, reads(&[1, 2, 7]), followed, Some(&on(5))));
        assert!(!serves(1_000, reads(&[1, 2, 7]), followed, Some(&on(6))));
        assert!(!serves(1_000, reads(&[1]), followed, Some(&on(60))));
        assert!(serves(FRESH_SLOTS, reads(&[1]), followed, Some(&on(6))));
    }

    /// **The pools a search was not let through are each noted once**,
    /// and past the most a request reads they are counted, not listed.
    #[test]
    fn the_pools_left_out_are_noted_once_and_counted_past_the_list() {
        let left = Left::new();
        assert_eq!((left.count(), left.listed().count()), (0, 0));
        for id in [7, 3, 7, 3, 9] {
            left.note(PoolId(id));
        }
        let listed: Vec<u32> = left.listed().map(|id| id.0).collect();
        assert_eq!((left.count(), listed), (3, vec![7, 3, 9]));
        for id in 100..100 + REREAD_POOLS as u32 {
            left.note(PoolId(id));
        }
        assert_eq!(left.listed().count(), REREAD_POOLS);
        assert_eq!(left.count(), REREAD_POOLS + 3);
    }

    /// **The keys due are read once, and a read that failed or was too
    /// early is made again**: a key is being read from the moment it is
    /// due until its read is said; read at its slot or later it is
    /// followed, earlier or failed it is due again a second after.
    #[test]
    fn a_confirming_read_is_made_again_until_one_is_past_its_slot() {
        let profile = light(&[key(1)]);
        let light = profile.light.as_ref().expect("light");
        let now = Instant::now();
        {
            let mut f = light.followed();
            for n in 1..=3 {
                let state = State::Read { at: now, past: 50 };
                f.keys.insert(
                    key(n),
                    Key {
                        state,
                        ..Key::asked(1)
                    },
                );
            }
            let later = State::Read {
                at: now + Duration::from_secs(9),
                past: 50,
            };
            let later = Key {
                state: later,
                ..Key::asked(1)
            };
            f.keys.insert(key(4), later);
        }
        let state = |n: u8| light.followed().keys[&key(n)].state;
        assert_eq!(light.due(now), [key(1), key(2), key(3)]);
        assert_eq!(light.due(now), [], "being read: not due twice");
        // One read at its slot, one too early, one whose read failed.
        light.read(&[(key(1), 50), (key(2), 49)], now);
        light.again(&[key(3)], now);
        assert_eq!(state(1), State::Followed);
        let again = State::Read {
            at: now + READ_AGAIN,
            past: 50,
        };
        assert_eq!((state(2), state(3)), (again, again));
        assert_eq!(light.due(now), [], "not before a second passed");
        assert_eq!(light.due(now + READ_AGAIN), [key(2), key(3)]);
        light.read(&[(key(2), 51), (key(3), 50)], now);
        assert_eq!((state(2), state(3)), (State::Followed, State::Followed));
    }

    /// **A key followed is read a second time sixteen slots after its
    /// first read**: owed from the read that made it followed, due once
    /// the head is at that slot, read once, read again a second after a
    /// read that failed or was too early, and owed no more once made or
    /// once the feed lets the key go.
    #[test]
    fn a_key_followed_is_read_again_sixteen_slots_after_its_first_read() {
        let profile = light(&[key(1)]);
        let light = profile.light.as_ref().expect("light");
        let now = Instant::now();
        let reading = Key {
            state: State::Reading { past: 50 },
            ..Key::asked(1)
        };
        light.followed().keys.insert(key(2), reading);
        let held = || light.followed().keys[&key(2)];
        assert_eq!(light.second_due(now, 500), [], "not followed yet");
        light.read(&[(key(2), 53)], now);
        let past = 53 + CONFIRM_SLOTS;
        assert_eq!(past, 69);
        assert_eq!(held().state, State::Followed);
        assert_eq!(held().second, Second::Due { at: now, past });
        assert_eq!(light.second_due(now, past - 1), [], "the head is not there");
        assert_eq!(light.second_due(now, past), [(key(2), past)]);
        assert_eq!(light.second_due(now, past + 9), [], "being read");
        light.seconded(&key(2), false, now);
        assert_eq!(light.second_due(now, past + 9), [], "not before a second");
        assert_eq!(light.second_due(now + READ_AGAIN, past), [(key(2), past)]);
        light.seconded(&key(2), true, now);
        assert_eq!(held().second, Second::No);
        assert_eq!(light.second_due(now + READ_AGAIN, past + 99), [], "made");
        // A key the feed lets go owes none, and is owed one again from
        // the read that next makes it followed.
        light.followed().keys.insert(key(2), reading);
        light.read(&[(key(2), 60)], now);
        assert_ne!(held().second, Second::No);
        light.take(&Took::new(1, Vec::new(), Heard::Sent), now, 100);
        assert_eq!((held().state, held().second), (State::Asked, Second::No));
    }

    /// **A second read finds what the feed did not bring, and nothing
    /// else**: the store holds the account as of an earlier slot and
    /// not as the node read it. The same bytes, a write of the read's
    /// slot or a later one, and an account not held are not it.
    #[test]
    fn a_second_read_finds_only_what_the_feed_did_not_bring() {
        use dad_store::{Got, RowId};
        let account = |byte: u8| dad_venue::Account {
            data: vec![byte; 8].into(),
            owner: key(9),
            lamports: 1,
        };
        let read = |account: Option<dad_venue::Account>| dad_source::Read {
            key: key(1),
            slot: 100,
            account,
        };
        let held = |byte: u8, slot: u64| Got::Present(account(byte), slot, RowId::NONE);
        assert!(missed(&held(1, 99), &read(Some(account(2)))));
        assert!(!missed(&held(2, 99), &read(Some(account(2)))), "the same");
        assert!(!missed(&held(1, 100), &read(Some(account(2)))), "its slot");
        assert!(
            !missed(&held(1, 101), &read(Some(account(2)))),
            "a later one"
        );
        assert!(missed(&held(1, 99), &read(None)), "closed since");
        assert!(!missed(&held(1, 100), &read(None)));
        assert!(
            missed(&Got::Absent(99), &read(Some(account(2)))),
            "made since"
        );
        assert!(!missed(&Got::Absent(100), &read(Some(account(2)))));
        assert!(!missed(&Got::Absent(99), &read(None)));
        assert!(!missed(&Got::NotHeld, &read(Some(account(2)))));
        // A lamport is a difference too.
        let richer = dad_venue::Account {
            lamports: 2,
            ..account(1)
        };
        assert!(missed(&held(1, 99), &read(Some(richer))));
    }
}
