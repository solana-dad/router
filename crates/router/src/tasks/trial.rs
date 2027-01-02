//! **The router's own proof of a build**: a venue held out because its
//! program was upgraded comes back by itself, pool by pool, as this router
//! sees on the new build that its quotes are what the program pays and
//! that its own swaps run.
//!
//! The guard ([`super::verify`]) holds a venue out from the slot its
//! program is written; most upgrades change nothing a swap does, and some
//! change it for some pools only. For each venue held for a build no list
//! names, what is looked for, all of it after the upgrade:
//!
//! - **the prices**: other people's trades on the new build, judged by
//!   the self-check ([`super::selfcheck::fills`]) and quoted as well as on
//!   the build before ([`before`]): [`FILLS`] of them, [`FILLS_A_SIDE`] of
//!   each side, each one that shows a price
//!   ([`dad_selfcheck::accuracy::shows_price`]). One off by a gap the venue had
//!   not, any that passes the model's bar, or a state the module panics on,
//!   refuses the build;
//! - **each pool**: a trade of each side on it priced as before, and our
//!   own swaps on it.
//!   What the trader received is traded back, and a tenth of what it gave
//!   traded again, each exact-in and exact-out, by a transaction built as
//!   any build is, through the `swap` program, and run by the node on the
//!   chain's state now ([`dad_source::Reader::simulate`]): no signature,
//!   nothing sent. Where the program prices its caller it is built with
//!   next to no slippage, as the fills show what others pay. All four
//!   run, with a tenth of the compute limit to spare ([`SPARE_PERCENT`]),
//!   or the pool is not served. An exact-out one is excused where the pool
//!   says it quotes none that way.
//!
//! **The venue comes back with the pools that showed it, and with no
//! other** ([`Own`]): a search reads any other pool of it as one that does
//! not trade, and a plan pinned through one is refused. A kind of pool the
//! new build refuses never shows a trade on it, and stays out; a pool
//! nobody trades waits for its first trade. The others come in one by one
//! as they are shown, until a list names the build and the venue is whole.
//!
//! A venue that runs several new builds (its program's and another it
//! loads) shows them together. They are accepted for that venue alone
//! ([`dad_verify::Guard::proved`]), never in silence: readiness warns
//! `own_proof:<venue>` with the pools in, each step through it says
//! `unverified`, and its legs are declared more compute than their model
//! says ([`dad_assembler`]), which knows the build before.
//!
//! **A wrong price takes the whole venue out at once**, on trial or
//! served; one past the model's bar, or a panic, its pool for good.
//! Everything is shown again from nothing, on [`AGAIN`] times the fills,
//! and on as many times those once a second price was wrong. Our swaps refuse the venue where
//! one kind runs on no pool and fails on [`POOLS`]. Refused, it stays out
//! and readiness warns `build_refused:<venue>`.
//!
//! What was shown, what priced wrong and how each venue was priced before
//! are kept in `state.dir` ([`FILE`]): the next start serves the first at
//! once and forgets none of it.
//!
//! What cannot be shown (no fill the check can judge, a node that does not
//! simulate) proves nothing: the venue stays out, as without this task, and
//! the warning that holds it out (`held_out:<venue>`) says what is missing
//! ([`Trial::lacks`]).
//! The token programs and the `swap` program are not proved here.
//!
//! Nothing of it runs on the writer's thread: the fills are told on the
//! check's thread, and the swaps are built on the background workers. With
//! no venue held, a fill is counted for its venue's build and a search
//! costs one atomic load. While one is, the check judges the trades of every pool and not of one in
//! `selfcheck.sample`: a pool out of the sample would never be shown.

use std::collections::{BTreeMap, BTreeSet};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use dad_api::{ReadyView, Said, Warning};
use dad_assembler::{Declined, Priority, Request, WalletFacts};
use dad_cells::Cell;
use dad_metrics::Report;
use dad_search::market::{Edges, Market, Pinned, Status, VenueIx};
use dad_search::route::{Fixed, Route, Routes, Step};
use dad_selfcheck::bars::FLOOR_UNITS;
use dad_source::{Lane, ReadError, Simulated};
use dad_token::address::{SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_tx::wire::Version;
use dad_venue::{Address, Decline, Mode, Query, Walk};
use dad_verify::Verdict;

use crate::ctx::{Ctx, Task};
use crate::settings::{accepted_builds, OnUnverified, Settings};
use crate::start::StartError;
use crate::tasks::selfcheck::fills::Sig;
use crate::tasks::verify::hex;
use crate::threads::Threads;
use crate::wallet;

mod before;
mod served;

use before::{gap, Before};

pub(crate) use served::{Own, Served};

/// **The fills judged on the new build** that show its prices, and of
/// them those of each side.
pub const FILLS: u64 = 20;
pub const FILLS_A_SIDE: u64 = 5;

/// How many times [`FILLS`] are asked for after a price was wrong, or
/// where the venue's quotes had a gap before; and how many times that again
/// for a second of these.
pub const AGAIN: u64 = 10;

/// **The pools a swap of ours that runs on none has to fail on** for the
/// build to be refused: this many, or every pool the venue has.
pub const POOLS: usize = 3;

/// **How often in a row a swap of ours fails**, each time quoted afresh,
/// before it counts against the pool.
pub const TRIES: u32 = 3;

/// How long a swap that failed waits to be tried again.
pub const TRY_AGAIN: Duration = Duration::from_millis(800);

/// How long a pool our swaps failed on is left alone, doubled each time up
/// to the most.
pub const POOL_AGAIN: Duration = Duration::from_secs(10);
const POOL_AGAIN_MOST: Duration = Duration::from_secs(60);

/// How often the venues held out and the trades told are looked at.
pub const LOOK_EVERY: Duration = Duration::from_millis(500);

/// How long a node that did not answer is left alone.
pub const NODE_AGAIN: Duration = Duration::from_secs(5);

/// How many pools' swaps are tried at once.
const WORKERS: usize = 2;

/// **What a swap of ours leaves of its compute limit**, at least, in
/// hundredths: one that runs nearer to it than this fails the pool, as a
/// larger trade could run out.
pub const SPARE_PERCENT: u64 = 10;

/// The slippage our swap is built with: the state moves between the quote
/// and the node's slot, and the price is what the fills show.
const SLIPPAGE_BPS: u32 = 100;

/// The same where the program prices its caller
/// ([`dad_venue::Pool::prices_caller`]): no fill of others shows what it
/// asks of ours, and our swap runs only at the price quoted. It is quoted
/// afresh each time, and the pool waits for one that runs.
const CALLER_BPS: u32 = 2;

/// The trades kept for each venue, the newest, one for each pool and side.
const TRADES: usize = 256;

/// The lamports a wallet keeps beside a trade of native SOL: the fee and
/// the rent of the accounts the build opens.
const LAMPORTS_ASIDE: u64 = 10_000_000;

/// **The file of what was proved** in `state.dir`: a line for each pool
/// shown, of its venue's identifier, the SHA-256 of the executable (of
/// each, joined by `+`, where several are new) and the pool's address; one
/// that ends in [`WRONG`] for each that priced wrong; one with [`WAS`] in
/// the pool's place, of how the venue was priced before them; and for each
/// venue one with [`LISTED`] in the builds' place, its module
/// ([`Named::key`]), and how it is priced on the listed. How it is or was
/// priced is read back by the module's same revision alone.
pub const FILE: &str = "proved-builds";

/// The last word of the line of a pool that priced wrong.
const WRONG: &str = "wrong";

/// The word before how a venue was priced on the build before, and how
/// many gaps it had not took it out.
const WAS: &str = "was";

/// The word before how a venue is priced on the builds a list names.
const LISTED: &str = "listed";

/// How often that is written.
const LISTED_EVERY: Duration = Duration::from_secs(300);

/// The builds of a venue that no list names: each program, its build and
/// the slot it was written at.
type Runs = Vec<(Address, [u8; 32], u64)>;

/// Their hashes, by which a proof is kept.
type Builds = Vec<[u8; 32]>;

fn builds(runs: &Runs) -> Builds {
    runs.iter().map(|(_, build, _)| *build).collect()
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// **A trade the check read**, as the proof uses it: who paid, what it
/// gave and what it received.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Trade {
    pub wallet: Address,
    pub pool: Address,
    pub input: Address,
    pub amount_in: u64,
    pub output: Address,
    pub amount_out: u64,
    /// Whether it bought the pool's base coin.
    pub buy: bool,
    /// Whether it shows what the program charges
    /// ([`dad_selfcheck::accuracy::shows_price`]).
    pub shows: bool,
}

/// **What the check says of a fill**, for the proof.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Price {
    /// The quote against the fill.
    Read(Read),
    /// The module panicked: what it said.
    Wrong(String),
    /// Not judged, for the call or the state: the module prices none.
    Unread,
    /// Not judged, for what else the chain or the feed did.
    Unjudged,
}

/// **A quote against its fill**, in the sense of the bars.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Read {
    pub quoted: u64,
    pub real: u64,
    /// Whether it passes the model's bar.
    pub passed: bool,
    pub slot: u64,
    pub signature: Sig,
}

impl Read {
    /// What the quote is off by, in millionths: nothing, within the
    /// rounding.
    fn gap(&self) -> i64 {
        match self.quoted.abs_diff(self.real) <= FLOOR_UNITS {
            true => 0,
            false => gap(self.quoted, self.real),
        }
    }

    fn said(&self, pool: &Address) -> String {
        format!(
            "{pool} quoted {} and filled {} at slot {} ({})",
            self.quoted,
            self.real,
            self.slot,
            self.signature.said()
        )
    }
}

/// **One kind of swap of ours**: its side and its mode, by its place.
fn form(buy: bool, mode: Mode) -> usize {
    usize::from(!buy) * 2 + usize::from(mode == Mode::ExactOut)
}

const FORMS: [&str; 4] = ["buy", "buy exact-out", "sell", "sell exact-out"];

/// What one kind of swap of ours has shown on a pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shown {
    Not,
    /// The pool quotes no swap of the kind: nothing to show.
    Excused,
    Ran,
}

/// **What a pool has shown on the new build.**
#[derive(Debug, Clone)]
struct OfPool {
    /// Whether a sell and a buy on it were priced as before.
    exact: [bool; 2],
    forms: [Shown; 4],
    /// Of each kind of swap of ours the last that failed, by whose wallet
    /// and why; gone once one runs.
    failing: [Option<(Address, String)>; 4],
    fails: u32,
    /// When it is tried again.
    again: Instant,
}

impl OfPool {
    fn new() -> OfPool {
        OfPool {
            exact: [false; 2],
            forms: [Shown::Not; 4],
            failing: [const { None }; 4],
            fails: 0,
            again: Instant::now(),
        }
    }

    /// Whether nothing is left to try of the swap at `form`.
    fn shown(&self, form: usize) -> bool {
        self.forms[form] != Shown::Not
    }

    fn done(&self) -> bool {
        (0..4).all(|form| self.shown(form))
    }
}

/// **One venue's builds on trial**, or served on their own proof.
#[derive(Debug, Clone)]
struct Case {
    place: usize,
    runs: Runs,
    /// The slot the last of them was written at: only what ran later is of
    /// them all.
    slot: u64,
    /// The pools a refusal takes: [`POOLS`], or all the venue has.
    asked: usize,
    /// How the venue was priced on the build before, and is on these.
    was: Before,
    now: Before,
    /// The same of the last fills alone.
    lately: Before,
    fills: [u64; 2],
    /// Whether the prices were shown: before this start, where the file
    /// says so.
    priced: bool,
    /// What each pool not in yet has shown.
    pools: BTreeMap<Address, OfPool>,
    /// The pools in: served once the builds are.
    shown: BTreeSet<Address>,
    /// Which kinds of swap ran on some pool.
    ran: [bool; 4],
    /// The trades not tried, the oldest first.
    trades: Vec<Trade>,
    /// The pools that priced wrong, never served on these builds; how many
    /// times a gap the venue had not took it out; and what the last said.
    wrong: BTreeSet<Address>,
    misses: u32,
    last_wrong: String,
}

impl Case {
    /// The case of `runs`, with what was `kept` of them.
    fn new(place: usize, runs: Runs, kept: &OfBuilds) -> Case {
        let OfBuilds {
            shown,
            wrong,
            misses,
            was,
        } = kept.clone();
        Case {
            place,
            slot: runs.iter().map(|(.., slot)| *slot).max().unwrap_or(0),
            runs,
            asked: POOLS,
            was,
            now: Before::default(),
            lately: Before::default(),
            fills: [0; 2],
            priced: !shown.is_empty(),
            pools: BTreeMap::new(),
            // A pool in ran every kind it has.
            ran: [!shown.is_empty(); 4],
            shown,
            trades: Vec::new(),
            last_wrong: match (wrong.last(), misses) {
                (Some(pool), _) => format!("{pool} priced wrong before this start"),
                (None, 0) => String::new(),
                (None, _) => {
                    "a quote was off before this start by a gap the venue had not".to_string()
                }
            },
            wrong,
            misses,
        }
    }

    /// The fills asked for, of both sides and of each.
    fn asks(&self) -> (u64, u64) {
        let again = self.wrong.len() + self.misses as usize + usize::from(self.was.has_any());
        let times = AGAIN.pow(again.min(2) as u32);
        (FILLS * times, FILLS_A_SIDE * times)
    }

    /// Whether as many fills as are asked for were read.
    fn enough(&self) -> bool {
        let (all, each) = self.asks();
        self.fills.iter().sum::<u64>() >= all && self.fills.iter().all(|n| *n >= each)
    }

    /// **Why the prices read do not show the build**: worse on the whole
    /// than on the one before, or too many not read.
    fn unlike(&self) -> Option<String> {
        // One served is not taken out for what is not read of it: anybody
        // can send such trades.
        let unread = || Some(self.was.unread_by(&self.now).filter(|_| !self.priced)?.0);
        self.worse().or_else(unread)
    }

    /// Why the quotes are further off on the whole, over all the fills read
    /// or the last of them; `None` where they are not.
    fn worse(&self) -> Option<String> {
        (self.was.worse(&self.now)).or_else(|| self.was.worse(&self.lately))
    }

    /// A wrong price: everything is to be shown again.
    fn went_wrong(&mut self, why: String) -> bool {
        self.last_wrong = why;
        self.now = Before::default();
        self.lately = Before::default();
        self.fills = [0; 2];
        self.priced = false;
        self.pools.clear();
        self.shown.clear();
        self.ran = [false; 4];
        self.trades.clear();
        true
    }

    /// A trade on the builds, and what its fill said. Whether it was a
    /// wrong price that nobody knew of.
    fn told(&mut self, trade: Option<Trade>, pool: Address, price: Price) -> bool {
        if self.wrong.contains(&pool) {
            return false;
        }
        let side = trade.map(|t| usize::from(t.buy));
        let read = match price {
            Price::Wrong(why) => {
                self.wrong.insert(pool);
                return self.went_wrong(why);
            }
            Price::Read(read) if read.passed => {
                self.wrong.insert(pool);
                return self.went_wrong(read.said(&pool));
            }
            Price::Read(read) => Some(read),
            Price::Unread | Price::Unjudged => None,
        };
        if read.is_some() || price == Price::Unread {
            self.now.seen(side, read.is_some());
        }
        // One of several in a transaction shows no price either.
        let (Some(trade), Some(side)) = (trade.filter(|t| t.shows), side) else {
            return false;
        };
        if let Some(read) = read {
            let gap = read.gap();
            self.now.fill(side, gap);
            self.lately.fill_lately(side, gap);
            if self.was.wrong(&self.lately, side, gap) {
                self.misses += 1;
                let before = match self.was.is_unknown() {
                    true => "and nothing is known of the build before",
                    false => "as next to none was on the build before",
                };
                return self.went_wrong(format!(
                    "{}, off by {} millionths, {before}",
                    read.said(&pool),
                    gap.unsigned_abs()
                ));
            }
            self.fills[side] += 1;
            self.priced = match self.enough() {
                true => self.unlike().is_none(),
                false => self.priced,
            };
            if !self.shown.contains(&pool) && self.was.has(side, gap) {
                self.pools.entry(pool).or_insert_with(OfPool::new).exact[side] = true;
                self.settle(&pool);
            }
        }
        if !self.shown.contains(&pool) {
            self.trades
                .retain(|t| (t.pool, t.buy) != (trade.pool, trade.buy));
            if self.trades.len() >= TRADES {
                self.trades.remove(0);
            }
            self.trades.push(trade);
        }
        false
    }

    /// The pool in, where it has shown everything.
    fn settle(&mut self, pool: &Address) {
        let shown = |p: &OfPool| p.exact == [true; 2] && p.done();
        if self.pools.get(pool).is_some_and(shown) {
            self.pools.remove(pool);
            self.trades.retain(|t| t.pool != *pool);
            self.shown.insert(*pool);
        }
    }

    /// **The newest trade to try**: of a pool that is not left alone now.
    fn next(&mut self, now: Instant) -> Option<Trade> {
        let pools = &self.pools;
        let free = |t: &Trade| {
            pools
                .get(&t.pool)
                .is_none_or(|p| p.again <= now && !p.done())
        };
        let at = self.trades.iter().rposition(free)?;
        Some(self.trades.remove(at))
    }

    /// Whether the swap at `form` is still to be shown on `pool`.
    fn wants(&self, pool: &Address, form: usize) -> bool {
        !self.wrong.contains(pool)
            && !self.shown.contains(pool)
            && self.pools.get(pool).is_none_or(|p| !p.shown(form))
    }

    /// **What our swap of `trade` came to.**
    fn tried(&mut self, trade: &Trade, form: usize, did: Did) {
        if self.shown.contains(&trade.pool) || self.wrong.contains(&trade.pool) {
            return;
        }
        let pool = self.pools.entry(trade.pool).or_insert_with(OfPool::new);
        match did {
            Did::Ran => {
                pool.forms[form] = Shown::Ran;
                self.ran[form] = true;
                pool.failing[form] = None;
            }
            Did::Failed(why) => {
                pool.failing[form] = Some((trade.wallet, why));
                let wait = POOL_AGAIN * (1 << pool.fails.min(6));
                pool.again = Instant::now() + wait.min(POOL_AGAIN_MOST);
                pool.fails += 1;
            }
            Did::Excused => pool.forms[form] = Shown::Excused,
            Did::Unfit => {}
        }
        self.settle(&trade.pool);
    }

    /// **Why the build is refused**, where it is: a price, or a kind of
    /// swap of ours that ran on no pool and fails on as many as are asked
    /// for, of two wallets.
    fn refused(&self) -> Option<String> {
        if !self.priced {
            let worse = self.enough().then(|| self.worse()).flatten();
            let unread = || {
                let (why, sure) = self.was.unread_by(&self.now)?;
                sure.then_some(why)
            };
            if let Some(why) = worse.or_else(unread) {
                return Some(why);
            }
            if !self.last_wrong.is_empty() {
                return Some(self.last_wrong.clone());
            }
        }
        (0..FORMS.len()).filter(|f| !self.ran[*f]).find_map(|form| {
            let mut wallets = BTreeSet::new();
            let mut last = None;
            let mut pools = 0;
            for (key, pool) in &self.pools {
                if let Some((wallet, why)) = &pool.failing[form] {
                    wallets.insert(*wallet);
                    pools += 1;
                    last = Some((key, why));
                }
            }
            let (key, why) = last?;
            (pools >= self.asked && wallets.len() >= 2)
                .then(|| format!("our {} on {key} fails: {why}", FORMS[form]))
        })
    }

    /// **Whether the build is served**: its prices shown, and a pool in.
    fn proved(&self) -> bool {
        self.priced && !self.shown.is_empty() && self.refused().is_none()
    }

    /// **Why the build is not served yet**, for readiness: refused, or what
    /// is still to be shown and what our swaps came to.
    fn lacks(&self) -> String {
        if let Some(why) = self.refused() {
            return format!("this router's own proof refused it: {why}");
        }
        let (all, each) = self.asks();
        let [sells, buys] = self.fills;
        let prices = match (self.priced, self.unlike().filter(|_| self.enough())) {
            (true, _) => "its prices are shown".to_string(),
            (false, Some(why)) => format!("its prices do not show it: {why}"),
            (false, None) => format!(
                "{buys} buys and {sells} sells priced, of {all} asked for and {each} of each side"
            ),
        };
        format!(
            "this router's own proof is not done: {prices}; {}",
            self.said()
        )
    }

    /// Where it stands, for readiness.
    fn said(&self) -> String {
        let failing: Vec<_> = (self.pools.iter())
            .filter_map(|(key, p)| {
                let form = p.failing.iter().position(Option::is_some)?;
                Some((key, FORMS[form], p.failing[form].as_ref()?))
            })
            .collect();
        let why = failing
            .last()
            .map_or(String::new(), |(key, form, (_, why))| {
                format!(
                    ", {} of them on our swaps (our {} on {key}: {why})",
                    failing.len(),
                    form
                )
            });
        format!(
            "{} pools in; {} traded since and not in yet{why}; {} out for a wrong price; any other \
             waits for a trade on it",
            self.shown.len(),
            self.pools.len(),
            self.wrong.len(),
        )
    }
}

/// **What a swap of ours came to.**
#[derive(Debug, Clone, PartialEq, Eq)]
enum Did {
    Ran,
    /// It failed on the node [`TRIES`] times in a row, and why the last.
    Failed(String),
    /// The pool quotes no swap of the kind.
    Excused,
    /// Nothing: the wallet cannot trade it, the module does not quote it
    /// now, its state is not known whole, or the build is declined.
    Unfit,
}

/// A swap of ours to try.
#[derive(Debug, Clone, Copy)]
struct Swap {
    place: usize,
    pool: Address,
    wallet: Address,
    input: Address,
    output: Address,
    amount: u64,
    mode: Mode,
}

/// **What was shown of a venue's builds**: the pools in, those that priced
/// wrong, how many gaps the venue had not took it out, and how it was
/// priced on the build before.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct OfBuilds {
    shown: BTreeSet<Address>,
    wrong: BTreeSet<Address>,
    misses: u32,
    was: Before,
}

/// All of it, by the venue's place and its builds, as the file holds it.
type Kept = BTreeMap<(usize, Builds), OfBuilds>;

/// The task.
pub(crate) struct Trial {
    on: bool,
    path: Option<PathBuf>,
    /// `selfcheck.sample`, while no venue is on trial.
    every: u32,
    /// Whether a venue is on trial or served on its own proof: what a
    /// fill loads.
    open: AtomicBool,
    cases: Mutex<Vec<Case>>,
    /// Why the node ran no swap of ours when it was last asked; `None` once
    /// it ran one.
    node: Mutex<Option<ReadError>>,
    /// How each venue is priced on the builds a list names, by its place.
    listed: Mutex<Vec<Before>>,
    /// **What is served of the venues whose build no list names**: none
    /// while there is none.
    own: Cell<Own>,
    /// Everything proved, this start's and those before.
    proved: Mutex<Kept>,
    /// Whether the file is to be written, and the lock of who writes it.
    unsaved: AtomicBool,
    saving: Mutex<()>,
    /// Each venue's identifier, as the file names it, and its name.
    ids: Vec<(u16, &'static str)>,
    /// What tells each venue's module from the one before.
    named: Vec<Named>,
}

impl Trial {
    pub fn new(settings: &Settings, registry: &dad_venue::Registry) -> Trial {
        let ids: Vec<(u16, &'static str)> = (registry.venues().iter())
            .map(|v| (v.info().id.0, v.info().name))
            .collect();
        let named: Vec<Named> = (registry.venues().iter())
            .map(|v| Named {
                builds: names(v.info()),
                revision: v.revision(),
            })
            .collect();
        let path = settings.state.dir.as_ref().map(|dir| dir.join(FILE));
        let on = settings.verify.own_proof && settings.verify.on_unverified == OnUnverified::Stop;
        let (proved, listed) = match (&path, on) {
            (Some(path), true) => load(path, &ids, &named),
            _ => (Kept::new(), vec![Before::default(); ids.len()]),
        };
        Trial {
            // Under `warn` the venue is served whole, as the operator asks.
            on,
            path,
            every: settings.selfcheck.sample,
            open: AtomicBool::new(false),
            cases: Mutex::new(Vec::new()),
            node: Mutex::new(None),
            listed: Mutex::new(listed),
            own: Cell::new(None),
            proved: Mutex::new(proved),
            unsaved: AtomicBool::new(false),
            saving: Mutex::new(()),
            ids,
            named,
        }
    }

    /// Every case shown, with the pool at `pool` in: what the trades of a
    /// chain would show.
    #[cfg(test)]
    pub fn shown(&self, pool: Address) {
        for case in lock(&self.cases).iter_mut() {
            case.priced = true;
            case.shown.insert(pool);
        }
    }

    /// Whether the fills are told at all.
    pub fn on(&self) -> bool {
        self.on
    }

    /// Whether a venue is on trial, or served on its own proof.
    pub fn listens(&self) -> bool {
        self.open.load(Ordering::Relaxed)
    }

    /// **What is served of the venues whose build no list names**, read
    /// after the guard's verdicts ([`Trial::accept`]); `None` while there
    /// is none.
    pub fn own(&self) -> Option<Arc<Own>> {
        self.own.load()
    }

    /// **A trade of the venue at `place`**, which ran at `slot`, told on
    /// the check's thread: kept for its venue's build where one is on
    /// trial or served on its own proof and the trade ran on it, and
    /// counted for the builds a list names where the venue runs those. A
    /// price that is wrong takes the venue out here and now.
    pub fn told(
        &self,
        ctx: &Ctx,
        place: usize,
        slot: u64,
        pool: Address,
        trade: Option<Trade>,
        price: Price,
    ) {
        let Some(runs) = on_trial(ctx, place) else {
            // Held out for no build known yet, it says nothing of any.
            let guard = ctx.tasks.verify.follow().guard();
            if matches!(guard.verdict(place), Verdict::Verified | Verdict::Accepted) {
                if let Some(listed) = lock(&self.listed).get_mut(place) {
                    listed_fill(listed, trade, &price);
                }
            }
            return;
        };
        if runs.iter().any(|(.., since)| slot <= *since) {
            return;
        }
        let mut cases = lock(&self.cases);
        let at = match (cases.iter()).position(|c| c.place == place && c.runs == runs) {
            Some(at) => at,
            // The loop opens it; a price is not left to wait for it.
            None if matches!(
                price,
                Price::Wrong(_) | Price::Read(Read { passed: true, .. })
            ) =>
            {
                // The builds before are not accepted beside these.
                for before in cases.iter().filter(|c| c.place == place) {
                    let follow = ctx.tasks.verify.follow();
                    follow.proved(place, &builds(&before.runs), false);
                }
                cases.retain(|c| c.place != place);
                cases.push(self.open(place, runs));
                cases.len() - 1
            }
            None => return,
        };
        let case = &mut cases[at];
        if case.told(trade, pool, price) {
            let of = (place, builds(&case.runs));
            let mut proved = lock(&self.proved);
            let kept = proved.entry(of).or_default();
            (kept.wrong, kept.misses) = (case.wrong.clone(), case.misses);
            drop(proved);
            self.take_back(ctx, case);
            self.unsaved.store(true, Ordering::Relaxed);
        }
    }

    /// **Why the venue at `place` is not back on this router's own proof**,
    /// for the warning that holds it out; `None` where none is looked for.
    pub fn lacks(&self, ctx: &Ctx, place: usize) -> Option<String> {
        let lacks = (lock(&self.cases).iter())
            .find(|c| c.place == place)
            .map(Case::lacks)?;
        let row = u16::try_from(place)
            .is_ok_and(|at| ctx.tasks.deploy.view().state().rows().has(VenueIx(at)));
        let node = lock(&self.node).as_ref().map(ReadError::to_string);
        Some(match (row, node) {
            (false, _) => {
                format!("{lacks}; the deploy has no row for it, so none of our swaps is tried")
            }
            (true, Some(why)) => format!("{lacks}; the node ran none of our swaps: {why}"),
            (true, None) => lacks,
        })
    }

    /// The case of `runs`, from the file where that knows them, with how
    /// the venue was priced before them.
    fn open(&self, place: usize, runs: Runs) -> Case {
        let mut proved = lock(&self.proved);
        let kept = proved.entry((place, builds(&runs))).or_default();
        if kept.was.is_unknown() {
            kept.was = (lock(&self.listed).get(place).copied()).unwrap_or_default();
            self.unsaved.store(true, Ordering::Relaxed);
        }
        Case::new(place, runs, kept)
    }

    /// The proof of `case` taken back, under the lock of the cases: its
    /// builds are not accepted again meanwhile ([`Trial::accept`]).
    fn take_back(&self, ctx: &Ctx, case: &Case) {
        let builds = builds(&case.runs);
        ctx.tasks.verify.follow().proved(case.place, &builds, false);
        if let Some(kept) = lock(&self.proved).get_mut(&(case.place, builds)) {
            if !std::mem::take(&mut kept.shown).is_empty() {
                self.unsaved.store(true, Ordering::Relaxed);
            }
        }
    }

    /// **The cases, as the guard now holds the venues**: one for each held
    /// for a build no list names or served on its own proof, begun again
    /// where the build is another. The guard forgets the build of a case
    /// that ends: it is accepted again only once its pools are published
    /// ([`Trial::accept`]).
    fn follow(&self, ctx: &Ctx) {
        let mut pools = None;
        let mut cases = lock(&self.cases);
        let mut ended = Vec::new();
        for place in 0..self.ids.len() {
            let on = on_trial(ctx, place);
            cases.retain(|c| {
                let stays = c.place != place || on.as_ref() == Some(&c.runs);
                if !stays {
                    ended.push((place, builds(&c.runs)));
                }
                stays
            });
            let Some(runs) = on else {
                continue;
            };
            if !cases.iter().any(|c| c.place == place) {
                cases.push(self.open(place, runs));
            }
            let pools = pools.get_or_insert_with(|| ctx.index.pools_by_venue());
            let has = pools.get(place).map_or(0, |p| p.awake + p.asleep);
            let asked = usize::try_from(has).unwrap_or(POOLS).clamp(1, POOLS);
            for case in cases.iter_mut().filter(|c| c.place == place) {
                case.asked = asked;
            }
        }
        let open = !cases.is_empty();
        drop(cases);
        for (place, builds) in ended {
            ctx.tasks.verify.follow().proved(place, &builds, false);
        }
        let was = self.open.swap(open, Ordering::Relaxed);
        if self.every > 0 && (open || was) {
            // A pool out of the sample would never be shown.
            ctx.index.keep_befores(if open { 1 } else { self.every });
        }
    }

    /// **Tries our swaps of one trade**: whether the node answered, `None`
    /// where nothing is to be tried.
    async fn try_one(&self, ctx: &Arc<Ctx>, from: usize) -> Option<Result<(), ReadError>> {
        let rows = ctx.tasks.deploy.view().state().rows();
        let (trade, place, slot, runs) = {
            let mut cases = lock(&self.cases);
            let (now, n) = (Instant::now(), cases.len());
            (0..n).find_map(|at| {
                let case = &mut cases[(from + at) % n];
                // A venue the deploy has no row for is never built through.
                if !rows.has(VenueIx(case.place as u16)) {
                    return None;
                }
                let trade = case.next(now)?;
                Some((trade, case.place, case.slot, case.runs.clone()))
            })?
        };
        let of = |input, output, amount, mode| Swap {
            place,
            pool: trade.pool,
            wallet: trade.wallet,
            input,
            output,
            amount,
            mode,
        };
        for (buy, back) in [(!trade.buy, true), (trade.buy, false)] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let form = form(buy, mode);
                let ours = |c: &Case| c.place == place && c.runs == runs;
                if !(lock(&self.cases).iter()).any(|c| ours(c) && c.wants(&trade.pool, form)) {
                    continue;
                }
                let swap = match back {
                    true => of(trade.output, trade.input, trade.amount_out / 2, mode),
                    false => of(trade.input, trade.output, trade.amount_in / 10, mode),
                };
                let did = match tried(ctx, &swap, slot).await {
                    Ok(did) => did,
                    Err(e) => {
                        *lock(&self.node) = Some(e.clone());
                        return Some(Err(e));
                    }
                };
                if matches!(did, Did::Ran | Did::Failed(_)) {
                    *lock(&self.node) = None;
                }
                let failed = matches!(did, Did::Failed(_));
                let mut cases = lock(&self.cases);
                cases.iter_mut().find(|c| ours(c))?.tried(&trade, form, did);
                if failed {
                    return Some(Ok(()));
                }
            }
        }
        Some(Ok(()))
    }

    /// **What was shown, served**: the pools in first, then the builds
    /// accepted; and those refused since taken back. All of it under the
    /// lock of the cases, so that no price told meanwhile is passed over.
    ///
    /// A venue is served by the pool from the first look at its new build,
    /// before it is accepted, until a list names the build: a request that
    /// reads the guard first and [`Trial::own`] after it never finds the
    /// venue accepted and its pools not told.
    fn accept(&self, ctx: &Ctx) {
        let cases = lock(&self.cases);
        let none = BTreeSet::new();
        let served: Vec<_> = (cases.iter())
            .map(|c| (c.place, if c.proved() { &c.shown } else { &none }))
            .collect();
        if !self.own.with(|own| Own::is_of(own, &served)) {
            self.own.replace(Own::of(&served).map(Arc::new));
        }
        for case in cases.iter() {
            if case.refused().is_some() {
                self.take_back(ctx, case);
            } else if case.proved() {
                let builds = builds(&case.runs);
                let mut kept = lock(&self.proved);
                let of = kept.entry((case.place, builds.clone())).or_default();
                if of.shown.len() != case.shown.len() {
                    of.shown.clone_from(&case.shown);
                    self.unsaved.store(true, Ordering::Relaxed);
                }
                drop(kept);
                ctx.tasks.verify.follow().proved(case.place, &builds, true);
            }
        }
    }

    /// **The file written**, where something is to be: again at the next
    /// look where it does not write.
    fn write(&self) {
        let Some(path) = &self.path else {
            return;
        };
        let _one = lock(&self.saving);
        if self.unsaved.swap(false, Ordering::Relaxed) && save(path, &self.text()).is_err() {
            self.unsaved.store(true, Ordering::Relaxed);
        }
    }

    /// The file's text.
    fn text(&self) -> String {
        let mut text = String::new();
        let of = self.ids.iter().zip(&self.named);
        for (((id, name), named), listed) in of.zip(lock(&self.listed).iter()) {
            if !listed.is_unknown() {
                let (of, listed) = (named.key(), listed.text());
                text.push_str(&format!("# {name}\n{id} {LISTED} {of} {listed}\n"));
            }
        }
        for ((place, builds), of) in lock(&self.proved).iter() {
            let Some((id, name)) = self.ids.get(*place) else {
                continue;
            };
            text.push_str(&format!("# {name}\n"));
            let builds: Vec<String> = builds.iter().map(hex).collect();
            let builds = builds.join("+");
            let was = of.was.text();
            let revision = match self.named.get(*place).map_or(0, |n| n.revision) {
                0 => String::new(),
                n => format!(" {n}"),
            };
            text.push_str(&format!(
                "{id} {builds} {WAS} {was} {}{revision}\n",
                of.misses
            ));
            for pool in &of.shown {
                text.push_str(&format!("{id} {builds} {pool}\n"));
            }
            for pool in &of.wrong {
                text.push_str(&format!("{id} {builds} {pool} {WRONG}\n"));
            }
        }
        text
    }
}

/// A trade on a build a list names, counted in how its venue is priced.
/// One past the bar turned the venue red: it is no price of a venue served.
fn listed_fill(listed: &mut Before, trade: Option<Trade>, price: &Price) {
    let side = trade.map(|t| usize::from(t.buy));
    match (price, side) {
        (Price::Read(read), _) if read.passed => {}
        (Price::Read(read), side) => {
            listed.seen(side, true);
            if let (Some(side), Some(true)) = (side, trade.map(|t| t.shows)) {
                listed.fill(side, read.gap());
            }
        }
        (Price::Unread, side) => listed.seen(side, false),
        _ => {}
    }
}

/// **The builds the venue at `place` runs that no list names**, held out or
/// served on their own proof; `None` where there is none, or one is not
/// known yet.
fn on_trial(ctx: &Ctx, place: usize) -> Option<Runs> {
    let guard = ctx.tasks.verify.follow().guard();
    if guard.verdict(place) == Verdict::Verified {
        return None;
    }
    Some(guard.unlisted(place)).filter(|runs| !runs.is_empty())
}

/// What the builds `info` names come to, whatever their order.
fn names(info: &dad_venue::Info) -> u64 {
    let first = |build: &[u8; 32]| build[..8].iter().fold(0, |n, b| (n << 8) | u64::from(*b));
    (info.proved.iter()).fold(0, |n, build| n ^ first(&build.sha256))
}

/// **What tells a venue's module from the one before**: what the builds it
/// names come to ([`names`]), and its revision
/// ([`dad_venue::Venue::revision`]). A module corrected, for a new build or
/// for the same ones, prices otherwise than its history says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Named {
    builds: u64,
    revision: u32,
}

impl Named {
    /// As the file says it, a module never corrected by its builds alone.
    fn key(&self) -> String {
        match self.revision {
            0 => format!("{:x}", self.builds),
            n => format!("{:x}.{n}", self.builds),
        }
    }
}

/// What a line of the file says.
enum Line {
    /// How the venue was priced, unknown where another revision of its
    /// module says so, and the gaps that took it out.
    Was(Box<Before>, u32),
    Shown(Address),
    Wrong(Address),
}

/// What `path` holds. A line that does not read, or of a venue this router
/// has not, is left out: its pool is shown again.
fn load(path: &Path, ids: &[(u16, &'static str)], named: &[Named]) -> (Kept, Vec<Before>) {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut kept = Kept::new();
    let mut listed = vec![Before::default(); ids.len()];
    for line in text.lines() {
        let place = |id: &str| {
            let id: u16 = id.parse().ok()?;
            ids.iter().position(|(of, _)| *of == id)
        };
        if let [id, LISTED, of, was] = line.split(' ').collect::<Vec<_>>()[..] {
            if let (Some(place), Some(was)) = (place(id), Before::parse(was)) {
                if of == named[place].key() {
                    listed[place] = was;
                }
            }
            continue;
        }
        let read = || {
            let mut words = line.split(' ');
            let place = place(words.next()?)?;
            let builds: Option<Builds> = (words.next()?.split('+'))
                .map(|build| Some(*accepted_builds(build).ok()?.first()?))
                .collect();
            let of = (place, builds?);
            let line = match (words.next()?, words.next()) {
                (WAS, Some(was)) => {
                    let (was, misses) = (Before::parse(was)?, words.next()?.parse().ok()?);
                    let revision = words.next().map_or(Some(0), |n| n.parse().ok())?;
                    let same = revision == named[place].revision;
                    Line::Was(Box::new(if same { was } else { Before::default() }), misses)
                }
                (pool, None) => Line::Shown(pool.parse().ok()?),
                (pool, Some(WRONG)) => Line::Wrong(pool.parse().ok()?),
                _ => return None,
            };
            words.next().is_none().then_some((of, line))
        };
        if let Some((of, line)) = read() {
            let of = kept.entry(of).or_default();
            match line {
                Line::Was(was, misses) => (of.was, of.misses) = (*was, misses),
                Line::Shown(pool) => _ = of.shown.insert(pool),
                Line::Wrong(pool) => _ = of.wrong.insert(pool),
            }
        }
    }
    (kept, listed)
}

/// `text` in the file at `path`, whole or not at all.
fn save(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let new = path.with_extension("new");
    std::fs::write(&new, text)?;
    std::fs::rename(&new, path)
}

/// What a swap of ours needs of the wallet, or its transaction.
enum Made {
    /// The transaction, and the compute it is declared.
    Bytes(Vec<u8>, u32),
    /// The accounts of the wallet to read first.
    Reads(Vec<Address>),
    Not(Did),
}

/// **`swap` quoted on the pool as it is now and built** as any build is,
/// `read` what the wallet holds. Not on a state the feed may have lost a
/// write of: the pool may pay another price, and the swap fail for it.
fn made(ctx: &Ctx, swap: &Swap, read: Option<&wallet::Read>) -> Made {
    let index = &*ctx.index;
    let unfit = Made::Not(Did::Unfit);
    let mints = (index.mint(&swap.input), index.mint(&swap.output));
    let ((Some(a), Some(b)), Some(clock)) = (mints, index.clock()) else {
        return unfit;
    };
    let mut edges = Edges::new();
    index.pair(a, b, &mut edges);
    let found = edges.iter().find_map(|edge| {
        let pin = index.pool(edge.pool)?;
        let here = pin.held().key == swap.pool && usize::from(edge.venue.0) == swap.place;
        here.then_some((edge.pool, pin))
    });
    let Some((pool_id, pin)) = found else {
        return unfit;
    };
    let held = pin.held();
    if *held.status == Status::Gated {
        return unfit;
    }
    let quote = |amount, mode| {
        let query = Query {
            accounts: held.accounts,
            clock: &clock,
            input: swap.input,
            amount,
            mode,
            walk: Walk::WIDEST,
        };
        held.pool.quote(&query).ok().filter(|q| q.amount > 0)
    };
    if swap.mode == Mode::ExactOut && !held.pool.quotes_exact_out(&swap.input) {
        return Made::Not(Did::Excused);
    }
    let Some(sold) = quote(swap.amount, Mode::ExactIn) else {
        return unfit;
    };
    let (quoted, amount_in, amount_out) = match swap.mode {
        Mode::ExactIn => (sold, swap.amount, sold.amount),
        Mode::ExactOut => match quote(sold.amount, Mode::ExactOut) {
            Some(bought) => (bought, bought.amount, sold.amount),
            None => return unfit,
        },
    };
    let account = |mint, at| {
        let program = index.mint_info(at).mint.ok()?.program;
        dad_token::pda::ata(&swap.wallet, &program, mint)
    };
    let (Some(from), Some(to)) = (account(&swap.input, a), account(&swap.output, b)) else {
        return unfit;
    };
    let Some(read) = read else {
        let mut keys = vec![swap.wallet, from, to];
        keys.extend(held.pool.trader_reads(&swap.wallet));
        keys.extend(held.pool.trader_needs(&swap.wallet));
        return Made::Reads(keys);
    };
    let slippage_bps = match held.pool.prices_caller() {
        true => CALLER_BPS,
        false => SLIPPAGE_BPS,
    };
    // What an exact-out swap may take at most.
    let most = amount_in.saturating_add(amount_in / 10_000 * u64::from(slippage_bps) + 1);
    if !holds(read, swap, [&from, &to], most) {
        return unfit;
    }
    let mut steps = Fixed::new();
    let _ = steps.push(Step {
        pool: swap.pool,
        pool_id,
        venue: held.venue,
        input: swap.input,
        output: swap.output,
        amount_in,
        amount_out,
        fee_amount: quoted.fee_amount,
        fee_mint: quoted.fee_mint,
        walk: Walk::WIDEST,
        walk_steps: quoted.walk_steps,
        state_slot: held.state_slot,
        // As it is served: declared more compute than its model says.
        unverified: true,
    });
    let mut routes = Routes::new();
    let _ = routes.push(Route {
        steps,
        share_bps: 10_000,
    });
    let view = ctx.tasks.deploy.view();
    let (Ok(deploy), Ok(rent)) = (view.builds(), ctx.store.rent()) else {
        return unfit;
    };
    let images = ctx.tasks.verify.images();
    let request = Request {
        trader: swap.wallet,
        recipient: swap.wallet,
        payer: swap.wallet,
        mode: swap.mode,
        slippage_bps,
        min_profit: None,
        fee: None,
        tip: None,
        priority: Priority::None,
        wrap_sol: true,
        version: Version::V1,
        deploy,
        images: &images,
        // The node writes its own.
        blockhash: Some([7; 32]),
        wallet: read as &dyn WalletFacts,
        clock: &clock,
        rent,
    };
    let kept = [Some(pin.kept())];
    match crate::build::assemble(&routes, &kept, read, &request) {
        Ok(built) => {
            let units = built.compute_units;
            (built.transaction).map_or(unfit, |bytes| Made::Bytes(bytes, units))
        }
        // An account of the leg not read yet: with the wallet's.
        Err(Declined::Leg {
            why: Decline::NotHeld(key),
            ..
        }) if !read.0.contains_key(&key) => {
            let mut keys: Vec<Address> = read.0.keys().copied().collect();
            keys.push(key);
            Made::Reads(keys)
        }
        Err(_) => unfit,
    }
}

/// **Whether the wallet of `swap` can give `amount`**: an account of the
/// system's that holds the lamports, and the coins in its account of them
/// where they are not native SOL. An account of either coin (`from`, `to`)
/// that is there is the wallet's own and not frozen: one given away fails
/// our swap, and says nothing of the build.
fn holds(read: &wallet::Read, swap: &Swap, [from, to]: [&Address; 2], amount: u64) -> bool {
    let Some(Some(payer)) = read.0.get(&swap.wallet) else {
        return false;
    };
    let sol = swap.input == WRAPPED_SOL_MINT;
    let lamports = LAMPORTS_ASIDE.saturating_add(if sol { amount } else { 0 });
    if payer.owner != SYSTEM_PROGRAM || !payer.data.is_empty() || payer.lamports < lamports {
        return false;
    }
    // The coins in an account: none where it is not there, `None` where it
    // is not one the wallet trades with.
    let coins = |key: &Address| match read.0.get(key) {
        Some(Some(account)) => {
            let data = &account.data;
            let own = data.get(32..64) == Some(swap.wallet.as_ref()) && data.get(108) == Some(&1);
            let held = data.get(64..72)?.try_into().ok()?;
            own.then_some(u64::from_le_bytes(held))
        }
        _ => Some(0),
    };
    let (Some(given), Some(_)) = (coins(from), coins(to)) else {
        return false;
    };
    sol || given >= amount
}

/// **`swap` run by the node**, again and afresh while it fails, [`TRIES`]
/// times at most; only a run past `slot`, the build's, says anything.
async fn tried(ctx: &Arc<Ctx>, swap: &Swap, slot: u64) -> Result<Did, ReadError> {
    if swap.amount == 0 {
        return Ok(Did::Unfit);
    }
    // A module's code on what the chain wrote: a panic is a failure.
    let make = |read: Option<&wallet::Read>| {
        catch_unwind(AssertUnwindSafe(|| made(ctx, swap, read)))
            .unwrap_or_else(|_| Made::Not(Did::Failed("the module panicked".to_string())))
    };
    let mut why = String::new();
    for again in 0..TRIES {
        if again > 0 {
            ctx.threads.timer().sleep(TRY_AGAIN).await;
        }
        let mut step = make(None);
        let mut reads = 0;
        let (bytes, units) = loop {
            match step {
                Made::Not(did) => return Ok(did),
                Made::Bytes(bytes, units) => break (bytes, units),
                Made::Reads(_) if reads == 3 => return Ok(Did::Unfit),
                Made::Reads(keys) => {
                    reads += 1;
                    let read = ctx.reader.accounts(&keys, Lane::Background).await?;
                    step = make(Some(&wallet::Read::of(&read)));
                }
            }
        };
        let ran = ctx.reader.simulate(&bytes).await?;
        if ran.slot <= slot {
            return Err(ReadError::Transient(format!(
                "a simulation at slot {}, before the build's {slot}",
                ran.slot
            )));
        }
        match failed(&ran) {
            None => match ran.units {
                Some(took) if spares(took, units) => return Ok(Did::Ran),
                Some(took) => {
                    why = format!("it takes {took} of the {units} compute units declared")
                }
                None => why = "the node does not say the compute it took".to_string(),
            },
            Some(Failed::Wallet) => return Ok(Did::Unfit),
            Some(Failed::Swap(said)) => why = said,
        }
    }
    Ok(Did::Failed(why))
}

/// Whether a transaction that took `took` of `declared` compute units
/// leaves [`SPARE_PERCENT`] of them.
fn spares(took: u64, declared: u32) -> bool {
    took * 100 <= u64::from(declared) * (100 - SPARE_PERCENT)
}

/// Why a transaction failed on the node.
#[derive(Debug, PartialEq, Eq)]
enum Failed {
    /// The wallet's funds, or the node: nothing of the swap.
    Wallet,
    Swap(String),
}

/// **What failed**: the innermost program that did, by the first line of
/// the logs that says one. The system's and the token programs' error 1 is
/// a wallet short of funds.
fn failed(ran: &Simulated) -> Option<Failed> {
    let err = ran.err.as_ref()?;
    const OF_THE_WALLET: [&str; 5] = [
        "InsufficientFundsForFee",
        "InsufficientFundsForRent",
        "\"AccountNotFound\"",
        "InvalidAccountForFee",
        "BlockhashNotFound",
    ];
    if OF_THE_WALLET.iter().any(|word| err.contains(word)) {
        return Some(Failed::Wallet);
    }
    let line = (ran.logs.iter()).find(|l| l.starts_with("Program ") && l.contains(" failed: "));
    let Some(line) = line else {
        return Some(Failed::Swap(err.clone()));
    };
    let of_funds = [SYSTEM_PROGRAM, TOKEN_PROGRAM, TOKEN_2022_PROGRAM]
        .iter()
        .any(|p| *line == format!("Program {p} failed: custom program error: 0x1"));
    Some(match of_funds {
        true => Failed::Wallet,
        false => Failed::Swap(line.clone()),
    })
}

/// **What keeps the cases**: what the guard says taken up, and what was
/// shown served and written.
async fn keep(ctx: Arc<Ctx>) {
    let timer = ctx.threads.timer();
    let trial = &ctx.tasks.trial;
    let mut written = Instant::now();
    loop {
        trial.follow(&ctx);
        trial.accept(&ctx);
        if written.elapsed() >= LISTED_EVERY {
            written = Instant::now();
            trial.unsaved.store(true, Ordering::Relaxed);
        }
        if trial.unsaved.load(Ordering::Relaxed) {
            let of = ctx.clone();
            let _ = (ctx.threads.blocking(move || of.tasks.trial.write())).await;
        }
        timer.sleep(LOOK_EVERY).await;
        if ctx.stop.is_stopped() {
            return;
        }
    }
}

/// **What tries our swaps**, one trade after another, beginning from the
/// case after the one it began from last.
async fn work(ctx: Arc<Ctx>) {
    let timer = ctx.threads.timer();
    let trial = &ctx.tasks.trial;
    let mut from = 0;
    while !ctx.stop.is_stopped() {
        from += 1;
        match trial.try_one(&ctx, from).await {
            Some(Ok(())) => {}
            Some(Err(_)) => timer.sleep(NODE_AGAIN).await,
            None => timer.sleep(LOOK_EVERY).await,
        }
    }
}

impl Task for Trial {
    fn spawn(&self, ctx: &Arc<Ctx>, _threads: &Threads) -> Result<(), StartError> {
        if self.on {
            ctx.threads.task(keep(ctx.clone()));
            for _ in 0..WORKERS {
                ctx.threads.task(work(ctx.clone()));
            }
        }
        Ok(())
    }

    fn said(&self, ctx: &Ctx, view: &mut ReadyView) {
        if !self.listens() {
            return;
        }
        let guard = ctx.tasks.verify.follow().guard();
        for case in lock(&self.cases).iter() {
            let Some((_, name)) = self.ids.get(case.place) else {
                continue;
            };
            let runs: Vec<String> = (case.runs.iter())
                .map(|(program, build, slot)| {
                    format!("{program} runs the build {} since slot {slot}", hex(build))
                })
                .collect();
            let runs = runs.join(", ");
            if let Some(why) = case.refused() {
                view.warnings.push(Said {
                    code: Warning::BuildRefused,
                    name: Some(name.to_string()),
                    detail: format!(
                        "{runs}, and it does not trade as the one the module was proved on: {why}"
                    ),
                });
            } else if guard.verdict(case.place) == Verdict::Accepted {
                view.warnings.push(Said {
                    code: Warning::OwnProof,
                    name: Some(name.to_string()),
                    detail: format!(
                        "{runs}, which no list names; served on this router's own proof, by the \
                         pool: {}",
                        case.said()
                    ),
                });
            }
        }
    }

    fn stopping(&self, _ctx: &Ctx) {
        // How the venues are priced, for the next start.
        self.unsaved.store(self.on, Ordering::Relaxed);
        self.write();
    }

    fn report(&self, _ctx: &Ctx, out: &mut dyn Report) {
        let gauge = |n: usize| i64::try_from(n).unwrap_or(i64::MAX);
        let cases = lock(&self.cases);
        for case in cases.iter() {
            let Some((_, name)) = self.ids.get(case.place) else {
                continue;
            };
            out.gauge(
                "verify_own_proof_pools",
                "The pools a venue is served with on this router's own proof of its build, or \
                 will be once its prices are shown.",
                &[("venue", name)],
                gauge(case.shown.len()),
            );
        }
        out.gauge(
            "verify_builds_refused",
            "The venues held out for a build this router's own proof refused.",
            &[],
            gauge(cases.iter().filter(|c| c.refused().is_some()).count()),
        );
    }
}

#[cfg(test)]
mod tests;
