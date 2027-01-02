//! Any Solana JSON-RPC endpoint as the router's [`Reader`], over HTTP/1.1,
//! plain or TLS.
//!
//! | Question | Call |
//! |---|---|
//! | accounts by address | `getMultipleAccounts`, [`KEYS_A_CALL`] (100) keys a call, `processed`, base64 |
//! | the first bytes of accounts | the same with `dataSlice`, and each account's `space` |
//! | keys a block wrote | `getBlock` at `confirmed`, if offered ([`Abilities::blocks`]); where one answer cannot hold the block, its signatures, `getSignatureStatuses`, then `getTransaction` of each that did not fail |
//! | a program's accounts by filter | `getProgramAccounts` returning addresses only, within [`SCAN_IN`] (30 s), if offered ([`Abilities::program_scan`]) |
//! | latest blockhash, priority fees | `getLatestBlockhash` (`processed`), `getRecentPrioritizationFees` |
//! | a mint's pools | `getMarket` if offered, as hints only |
//!
//! Abilities come from the settings, or else from the endpoint's
//! `rpc.discover` document ([`JsonRpc::open`]); an endpoint without one gets
//! the baseline.
//!
//! # Pacing and retries
//!
//! One pacer per endpoint ([`dad_source::pacer`]), shared by every caller:
//! [`PER_SECOND`] (120) calls a second unless the settings say otherwise.
//!
//! - An immediate call ([`Lane::Immediate`]) never waits and is never retried:
//!   if the pacer refuses it, it fails with [`ReadError::Busy`].
//! - A background call ([`Lane::Background`]) waits its turn, yields to
//!   immediate calls, and is retried up to [`pacer::ATTEMPTS`] (6) times after
//!   a failed connection, a timeout, a 5xx status, a 429, or an error code
//!   listed in [`Abilities::retry_codes`].
//! - A 429 pauses both lanes for the wait the endpoint asks
//!   (`x-dad-retry-after-ms`, or `retry-after` in seconds; one second if
//!   neither), capped at [`pacer::LIMITED_MOST`].
//! - At most [`FLIGHTS_MOST`] (64) calls are in flight, each on its own
//!   connection. An answer must start within [`HEAD_IN`] (6 s), end within
//!   [`ANSWER_IN`] (12 s) and be at most [`ANSWER_MOST`] (32 MiB); all are
//!   settings.
//!
//! # Guarantees
//!
//! - Each account carries the slot of its own call, never another's.
//! - Only `null` means "not on chain". Too few or too many values, or a value
//!   that does not parse, is an error, never an absence.
//! - On the background lane, a block of keys the endpoint cannot answer
//!   (too large, short, unreadable, `-32602`, or refused in words that say
//!   the answer is too large: an endpoint that caps the size of an answer,
//!   as solana.dad's `-32054` does) is retried in pieces of [`PIECE`] (10)
//!   keys, then one key at a time, so one bad account or one large one does
//!   not fail its block. Endpoint-wide failures are never split, nor is any
//!   other refusal.
//! - A block one answer cannot hold (too large, or refused in words that
//!   say so) would be refused again: its signatures are asked for, then
//!   each of its transactions that did not fail, [`TRANSACTIONS_OUT`] (32)
//!   at once, fewer where the endpoint says it is limited. What such blocks
//!   take is bounded: [`BY_TRANSACTIONS`] (60 s) of the endpoint's
//!   pace in each [`BY_TRANSACTIONS_EVERY`] (10 min). Past it the refusal
//!   stands, and the caller does without the block.
//! - On the background lane, a program's data account one answer cannot
//!   hold (too large, or refused whole by the endpoint) is read alone in
//!   parts of [`PART`] (256 KiB) with `dataSlice`, and kept only if its
//!   header, read again after the last part, has not changed. The reader
//!   keeps what it so read, and the next read of the account is of its
//!   header alone (45 bytes, one call): where the header and the size
//!   are the same, the bytes kept are answered at that call's slot. The
//!   programs of a build's venues are read again at every start, every
//!   repair of a hole in the feed and every subscription that takes them,
//!   tens of megabytes each time, which at one call a second is minutes
//!   of a provider's budget.
//! - Answers are parsed straight into typed values with no JSON tree, and
//!   account bytes are decoded from base64 directly into their `Arc<[u8]>`.
//! - The endpoint URL may hold a key; nothing here prints it. The default
//!   user agent ([`USER_AGENT`]) identifies nothing.
//!
//! # Limits
//!
//! - A read stops at its first failed block; its other calls are dropped.
//! - Runs on a tokio runtime with I/O and timers; it starts no task or thread
//!   of its own. Host names are resolved per new connection.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

mod answer;
mod base64;
mod http;
mod join;
mod market;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicI64, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use dad_source::pacer::{self, Pacer};
use dad_source::ScanFilter;
use dad_source::{
    Abilities, Blockhash, Head, Lane, Outcome, PoolNote, Read, ReadError, Reader, Reading,
    Simulated, Tally,
};
use dad_venue::{info::VenueId, Address};
use serde::Deserialize;
use tokio::time::Instant;

use crate::answer::Reply;
use crate::http::{Answer, Endpoint, Failure, Limits};
use crate::join::Boxed;

/// The most keys one `getMultipleAccounts` asks.
pub const KEYS_A_CALL: usize = 100;
/// A failed block is asked again in pieces of this many keys, and a
/// failed piece in ones.
pub const PIECE: usize = 10;
/// A program's data refused whole is read in parts of this many bytes:
/// an answer of about 350 KB, which an endpoint that caps its answers at
/// half a megabyte (solana.dad's keyless one) still gives. A part of
/// 1 MiB, an answer of 1.4 MB, was refused there, and no program was
/// ever read.
pub const PART: usize = 256 << 10;
/// How many transactions of a block read by them are asked for at once:
/// half of [`FLIGHTS_MOST`], the rest left to the other reads.
pub const TRANSACTIONS_OUT: usize = 32;
/// **What blocks read by their transactions take of the endpoint's pace at
/// most**, in each [`BY_TRANSACTIONS_EVERY`]. A large block is one or two
/// thousand calls: a few such blocks cost far less than reading again all
/// that is held, a long hole of them costs more.
pub const BY_TRANSACTIONS: Duration = Duration::from_secs(60);
/// The time over which [`BY_TRANSACTIONS`] is counted.
pub const BY_TRANSACTIONS_EVERY: Duration = Duration::from_secs(600);
/// The most bytes an account holds, by the chain's rule.
const ACCOUNT_MOST: usize = 10 << 20;
/// The loader whose program data accounts are read in parts.
const LOADER: Address = Address::from_str_const("BPFLoaderUpgradeab1e11111111111111111111111");
/// A program data account's header: its kind (3), the slot of its
/// deploy, its upgrade authority. An upgrade writes it.
const PROGRAM_DATA_HEADER: usize = 45;
/// The kind of a program data account, as the loader writes it.
const PROGRAM_DATA: [u8; 4] = [3, 0, 0, 0];
/// Calls a second, unless the settings say otherwise.
pub const PER_SECOND: NonZeroU32 = NonZeroU32::new(120).expect("not zero");
/// An answer begins within this of its call going out: a shorter limit
/// cut reads that were about to succeed.
pub const HEAD_IN: Duration = Duration::from_secs(6);
/// An answer ends within this of its call going out.
pub const ANSWER_IN: Duration = Duration::from_secs(12);
/// A scan's answer begins and ends within this: an endpoint may take
/// seconds to look through a program's accounts.
pub const SCAN_IN: Duration = Duration::from_secs(30);
/// The most an answer's body takes: 32 MiB, which holds the largest
/// account the chain allows, in base64, with room.
pub const ANSWER_MOST: usize = 32 << 20;
/// The user agent unless the settings say another: a generic word.
pub const USER_AGENT: &str = "jsonrpc-client";
/// The most of an endpoint's error message an error carries.
const MESSAGE_MOST: usize = 200;

pub use crate::http::FLIGHTS_MOST;

/// How a reader reaches its endpoint and paces it.
#[derive(Clone, PartialEq, Eq)]
pub struct Settings {
    /// `http://` or `https://`, with a path and a query as the endpoint
    /// wants them. It may hold a key: it is never shown.
    pub endpoint: String,
    pub per_second: NonZeroU32,
    pub head_in: Duration,
    pub answer_in: Duration,
    pub scan_in: Duration,
    pub answer_most: usize,
    /// What the `user-agent` header says: visible characters and spaces;
    /// empty, no such header.
    pub user_agent: String,
    /// What the endpoint can do, as stated: the discovery call is not
    /// asked. `None`: [`JsonRpc::open`] asks it.
    pub abilities: Option<Abilities>,
    /// Override only `getMarket`, without skipping standard discovery.
    pub market_lookup: Option<bool>,
    /// Override only `getBlock`, without skipping standard discovery.
    /// `None`: where discovery does not name it, one block is asked
    /// ([`JsonRpc::open`]): an endpoint whose discovery lists its own
    /// methods alone, as solana.dad's does, serves blocks it does not name.
    pub blocks: Option<bool>,
    /// Override only `getBlockStats`, without skipping standard discovery.
    pub block_stats: Option<bool>,
    /// Override only `getProgramAccounts`, without skipping standard
    /// discovery: an endpoint whose discovery lists its own methods alone,
    /// as solana.dad's does, can serve scans it does not name.
    pub program_scan: Option<bool>,
    /// The installed modules' spellings and IDs for pool hints: a row's
    /// `venue` must be one of them, as written.
    pub market_venues: Vec<(&'static str, VenueId)>,
}

impl Settings {
    /// The endpoint at `endpoint`, with every other setting at its
    /// default and its abilities to be asked.
    pub fn new(endpoint: impl Into<String>) -> Settings {
        Settings {
            endpoint: endpoint.into(),
            per_second: PER_SECOND,
            head_in: HEAD_IN,
            answer_in: ANSWER_IN,
            scan_in: SCAN_IN,
            answer_most: ANSWER_MOST,
            user_agent: USER_AGENT.to_string(),
            abilities: None,
            market_lookup: None,
            blocks: None,
            block_stats: None,
            program_scan: None,
            market_venues: Vec::new(),
        }
    }
}

impl fmt::Debug for Settings {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The address may hold a key: it is not shown.
        f.debug_struct("Settings")
            .field("per_second", &self.per_second)
            .field("head_in", &self.head_in)
            .field("answer_in", &self.answer_in)
            .field("scan_in", &self.scan_in)
            .field("answer_most", &self.answer_most)
            .field("user_agent", &self.user_agent)
            .field("abilities", &self.abilities)
            .field("market_lookup", &self.market_lookup)
            .field("blocks", &self.blocks)
            .field("block_stats", &self.block_stats)
            .field("program_scan", &self.program_scan)
            .finish_non_exhaustive()
    }
}

/// Why a reader did not open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenError {
    /// A setting that cannot work.
    Setting(String),
    /// The discovery call had no answer.
    Read(ReadError),
}

impl fmt::Display for OpenError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            OpenError::Setting(why) => write!(f, "the reader's settings cannot work: {why}"),
            OpenError::Read(e) => write!(f, "the endpoint did not answer its discovery: {e}"),
        }
    }
}

impl std::error::Error for OpenError {}

/// When a call's answer is due.
#[derive(Debug, Clone, Copy)]
struct Within {
    head: Duration,
    answer: Duration,
}

/// A JSON-RPC endpoint as a [`Reader`], with its pacer.
pub struct JsonRpc {
    endpoint: Endpoint,
    pacer: Mutex<Pacer>,
    /// The id of the next call.
    ids: AtomicU64,
    abilities: Abilities,
    market_venues: Vec<(&'static str, VenueId)>,
    call_in: Within,
    scan_in: Within,
    most: usize,
    tallies: Tallies,
    /// The programs' data read in parts, each as last read: read again
    /// by its header alone while the header holds ([`JsonRpc::held_again`]).
    programs: Mutex<HashMap<Address, Held>>,
    /// Whose turn it is to read each of them in parts.
    turns: Mutex<HashMap<Address, std::sync::Arc<tokio::sync::Mutex<()>>>>,
    /// The calls [`BY_TRANSACTIONS`] holds at the endpoint's pace.
    by_transactions_most: u64,
    /// The transactions asked for so, and since when they are counted.
    by_transactions: Mutex<(Instant, u64)>,
}

/// A program's data as it was read in parts: its header (the slot of its
/// deploy and its authority), the account's size, and its bytes.
#[derive(Clone)]
struct Held {
    head: std::sync::Arc<[u8]>,
    space: u64,
    data: std::sync::Arc<[u8]>,
}

/// What the reader counts of its calls, as [`Tally`] says it.
#[derive(Default)]
struct Tallies {
    calls: [[AtomicU64; 7]; 2],
    limited_wait_ms: AtomicU64,
    split: AtomicU64,
    last_refusal: AtomicI64,
}

impl Tallies {
    fn count(&self, lane: Lane, outcome: Outcome) {
        let l = Lane::ALL.iter().position(|x| *x == lane).unwrap_or(0);
        let o = Outcome::ALL.iter().position(|x| *x == outcome).unwrap_or(0);
        self.calls[l][o].fetch_add(1, Ordering::Relaxed);
    }

    fn tally(&self) -> Tally {
        let mut calls = [[0; 7]; 2];
        for (lane, counts) in calls.iter_mut().zip(&self.calls) {
            for (n, count) in lane.iter_mut().zip(counts) {
                *n = count.load(Ordering::Relaxed);
            }
        }
        Tally {
            calls,
            limited_wait_ms: self.limited_wait_ms.load(Ordering::Relaxed),
            split: self.split.load(Ordering::Relaxed),
            last_refusal: self.last_refusal.load(Ordering::Relaxed),
        }
    }
}

impl fmt::Debug for JsonRpc {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // The address may hold a key: it is not shown.
        f.debug_struct("JsonRpc")
            .field("abilities", &self.abilities)
            .finish_non_exhaustive()
    }
}

/// A call taken from the pacer. It is spent once its answer, or why it
/// has none, came back; dropped before that, it is given back where its
/// request was never written, as the endpoint never saw it.
struct Taken<'a> {
    pacer: &'a Mutex<Pacer>,
    sent: bool,
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        if !self.sent {
            lock(self.pacer).give_back(std::time::Instant::now());
        }
    }
}

fn lock<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(PoisonError::into_inner)
}

fn held(programs: &Mutex<HashMap<Address, Held>>) -> MutexGuard<'_, HashMap<Address, Held>> {
    programs.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `d` after `at`, or a far time short of it where the clock cannot hold
/// it.
fn after(at: Instant, d: Duration) -> Instant {
    let mut d = d;
    loop {
        if let Some(t) = at.checked_add(d) {
            return t;
        }
        d /= 2;
    }
}

/// Why a call has no answer, as the reader holds it.
#[derive(Debug)]
enum Missed {
    /// As the caller is told it.
    Read(ReadError),
    /// What a block of fewer keys may get past: an answer too big, or an
    /// error over its keys. Told as [`ReadError::Failed`].
    Smaller(String),
    /// An answer of more or fewer values than keys, or with a value that
    /// does not read: a block of fewer keys may get past it, one key may
    /// not, and it is no account too large for one answer. Told as
    /// [`ReadError::Failed`].
    Unread(String),
}

impl From<ReadError> for Missed {
    fn from(e: ReadError) -> Missed {
        Missed::Read(e)
    }
}

impl Missed {
    fn told(self) -> ReadError {
        match self {
            Missed::Read(e) => e,
            Missed::Smaller(why) | Missed::Unread(why) => ReadError::Failed(why),
        }
    }

    /// Whether a background call that failed so is asked again.
    fn again(&self) -> bool {
        matches!(
            self,
            Missed::Read(ReadError::Limited { .. } | ReadError::Timeout | ReadError::Transient(_))
        )
    }
}

fn clip(message: &str) -> &str {
    let mut end = message.len().min(MESSAGE_MOST);
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    &message[..end]
}

impl JsonRpc {
    /// The reader of `settings`, with the abilities they state or the
    /// baseline; nothing is asked of the endpoint.
    pub fn new(settings: Settings) -> Result<JsonRpc, OpenError> {
        if !settings
            .user_agent
            .bytes()
            .all(|b| b.is_ascii_graphic() || b == b' ')
        {
            return Err(OpenError::Setting(
                "a user agent of other characters than visible ones and spaces".to_string(),
            ));
        }
        let endpoint = Endpoint::new(&settings.endpoint, settings.user_agent.trim())
            .map_err(OpenError::Setting)?;
        if [settings.head_in, settings.answer_in, settings.scan_in].contains(&Duration::ZERO)
            || settings.answer_most == 0
        {
            return Err(OpenError::Setting(
                "a time or a size of an answer that is zero".to_string(),
            ));
        }
        let mut abilities = settings.abilities.unwrap_or_default();
        if let Some(stated) = settings.market_lookup {
            abilities.market_lookup = stated;
        }
        if let Some(stated) = settings.blocks {
            abilities.blocks = stated;
        }
        if let Some(stated) = settings.block_stats {
            abilities.block_stats = stated;
        }
        if let Some(stated) = settings.program_scan {
            abilities.program_scan = stated;
        }
        abilities.market_lookup &= !settings.market_venues.is_empty();
        Ok(JsonRpc {
            endpoint,
            pacer: Mutex::new(Pacer::new(settings.per_second, std::time::Instant::now())),
            ids: AtomicU64::new(1),
            abilities,
            market_venues: settings.market_venues,
            call_in: Within {
                head: settings.head_in,
                answer: settings.answer_in,
            },
            scan_in: Within {
                head: settings.scan_in,
                answer: settings.scan_in,
            },
            most: settings.answer_most,
            tallies: Tallies::default(),
            programs: Mutex::new(HashMap::new()),
            turns: Mutex::new(HashMap::new()),
            by_transactions_most: u64::from(settings.per_second.get()) * BY_TRANSACTIONS.as_secs(),
            by_transactions: Mutex::new((Instant::now(), 0)),
        })
    }

    /// The reader of `settings`, with the abilities they state, or else
    /// those the endpoint's discovery names: the baseline where it answers
    /// with anything but a document of its methods. Blocks not stated nor
    /// named are asked for once: one `getBlock` of the first slot, a
    /// block or the node's word that it has no such block a yes. An endpoint
    /// that does not answer its discovery at all, after the background
    /// lane's attempts, does not open.
    pub async fn open(settings: Settings) -> Result<JsonRpc, OpenError> {
        let stated = settings.abilities.is_some();
        let market_lookup = settings.market_lookup;
        let blocks = settings.blocks;
        let block_stats = settings.block_stats;
        let program_scan = settings.program_scan;
        let mut reader = JsonRpc::new(settings)?;
        if !stated {
            reader.abilities = reader.discover().await.map_err(OpenError::Read)?;
            if let Some(stated) = market_lookup {
                reader.abilities.market_lookup = stated;
            }
            if let Some(stated) = blocks {
                reader.abilities.blocks = stated;
            } else if !reader.abilities.blocks {
                reader.abilities.blocks = reader.gives_blocks().await;
            }
            if let Some(stated) = block_stats {
                reader.abilities.block_stats = stated;
            }
            if let Some(stated) = program_scan {
                reader.abilities.program_scan = stated;
            }
            reader.abilities.market_lookup &= !reader.market_venues.is_empty();
        }
        Ok(reader)
    }

    /// Whole calls in the pacer's bucket now; below zero in debt.
    pub fn calls_left(&self) -> i64 {
        lock(&self.pacer).balance(std::time::Instant::now())
    }

    async fn discover(&self) -> Result<Abilities, ReadError> {
        self.call(answer::discover, Lane::Background, self.call_in, |a, id| {
            Ok(match answer::reply::<answer::Discovered<'_>>(&a.body, id) {
                Ok(Reply::Result(d)) if a.status == 200 => answer::abilities(d),
                _ => Abilities::baseline(),
            })
        })
        .await
        .map_err(Missed::told)
    }

    /// **Whether the node serves blocks, where its discovery does not name
    /// `getBlock`**: an endpoint whose discovery lists its own methods
    /// alone, as solana.dad's does, or that has none, may serve them, and
    /// without them every hole in the feed is repaired by reading again
    /// everything held. One `getBlock` of the first slot, with no
    /// transaction in it: a block, or a node's word that it has no such
    /// block, is a yes; any other answer, or none, a no.
    async fn gives_blocks(&self) -> bool {
        self.call(
            answer::block_probe,
            Lane::Background,
            self.call_in,
            |a, id| {
                Ok(match answer::reply::<serde::de::IgnoredAny>(&a.body, id) {
                    Ok(Reply::Result(_) | Reply::Null) => a.status == 200,
                    Ok(Reply::Error { code, .. }) => answer::NO_SUCH_BLOCK.contains(&code),
                    Err(_) => false,
                })
            },
        )
        .await
        .unwrap_or(false)
    }

    /// A call's turn on its lane: taken at once or refused, immediate;
    /// waited for, background.
    async fn turn(&self, lane: Lane) -> Result<(), ReadError> {
        if lane == Lane::Immediate {
            return lock(&self.pacer)
                .immediate(std::time::Instant::now())
                .map_err(|_| ReadError::Busy);
        }
        loop {
            let next = lock(&self.pacer).background(std::time::Instant::now());
            match next {
                Ok(()) => return Ok(()),
                Err(at) => tokio::time::sleep_until(Instant::from_std(at)).await,
            }
        }
    }

    /// The wait a limited answer asks.
    fn limited_wait(&self, a: &Answer) -> Duration {
        let number = |v: &str| v.trim().parse::<u64>().ok();
        let millis = a
            .header("x-dad-retry-after-ms")
            .and_then(number)
            .or_else(|| {
                if self.abilities.retry_after_ms {
                    a.headers
                        .iter()
                        .find(|(name, _)| name.ends_with("retry-after-ms"))
                        .and_then(|(_, value)| number(value))
                } else {
                    None
                }
            });
        pacer::limited_wait(millis, a.header("retry-after").and_then(number))
    }

    /// The call `body` writes asked once on `lane`, with an id of its own,
    /// its answer read by `read`.
    async fn once<T>(
        &self,
        body: &impl Fn(u64) -> Vec<u8>,
        lane: Lane,
        within: Within,
        read: &impl Fn(&Answer, u64) -> Result<T, Missed>,
    ) -> Result<T, Missed> {
        if let Err(busy) = self.turn(lane).await {
            self.tallies.count(lane, Outcome::Busy);
            return Err(busy.into());
        }
        let mut taken = Taken {
            pacer: &self.pacer,
            sent: false,
        };
        let id = self.ids.fetch_add(1, Ordering::Relaxed);
        let request = body(id);
        let now = Instant::now();
        let limits = Limits {
            head_by: after(now, within.head),
            end_by: after(now, within.answer),
            most: self.most,
        };
        let answer = self.endpoint.post(&request, &limits, &mut taken.sent).await;
        // Whatever came back, the call is spent: an endpoint that fails
        // before it answers is paced as one that answers.
        taken.sent = true;
        let answer = match answer {
            Ok(answer) => answer,
            Err(f) => {
                let (outcome, missed) = match f {
                    Failure::Io(e) => (
                        Outcome::Failed,
                        Missed::Read(ReadError::Transient(e.to_string())),
                    ),
                    Failure::Timeout => (Outcome::Timeout, Missed::Read(ReadError::Timeout)),
                    Failure::Garbled(why) => {
                        (Outcome::Failed, Missed::Read(ReadError::Failed(why)))
                    }
                    Failure::TooBig(why) => (Outcome::TooLarge, Missed::Smaller(why)),
                };
                self.tallies.count(lane, outcome);
                return Err(missed);
            }
        };
        let ended = match answer.status {
            408 => Err(ReadError::Timeout.into()),
            429 => {
                let wait = self.limited_wait(&answer);
                lock(&self.pacer).limited(std::time::Instant::now(), wait);
                let wait_ms = u64::try_from(wait.as_millis()).unwrap_or(u64::MAX);
                self.tallies
                    .limited_wait_ms
                    .fetch_add(wait_ms, Ordering::Relaxed);
                Err(ReadError::Limited { wait_ms }.into())
            }
            500.. => {
                Err(ReadError::Transient(format!("an answer of status {}", answer.status)).into())
            }
            _ => read(&answer, id),
        };
        self.tallies.count(lane, self.outcome(&answer, id, &ended));
        ended
    }

    /// How a call that was answered ended, as it is counted; the code of a
    /// refusal kept as the last.
    fn outcome<T>(&self, answer: &Answer, id: u64, ended: &Result<T, Missed>) -> Outcome {
        let missed = match ended {
            Ok(_) => return Outcome::Answered,
            Err(Missed::Read(ReadError::Limited { .. })) => return Outcome::Limited,
            Err(Missed::Read(ReadError::Timeout)) => return Outcome::Timeout,
            Err(missed) => missed,
        };
        let refused = match answer::reply::<serde::de::IgnoredAny>(&answer.body, id) {
            Ok(Reply::Error { code, .. }) => {
                self.tallies.last_refusal.store(code, Ordering::Relaxed);
                true
            }
            _ => false,
        };
        match missed {
            Missed::Smaller(_) => Outcome::TooLarge,
            _ if refused => Outcome::Refused,
            _ => Outcome::Failed,
        }
    }

    /// The call `body` writes asked on `lane`, again as the lane asks
    /// again.
    async fn call<T>(
        &self,
        body: impl Fn(u64) -> Vec<u8>,
        lane: Lane,
        within: Within,
        read: impl Fn(&Answer, u64) -> Result<T, Missed>,
    ) -> Result<T, Missed> {
        let mut failed = 0;
        loop {
            let missed = match self.once(&body, lane, within, &read).await {
                Ok(value) => return Ok(value),
                Err(missed) => missed,
            };
            if lane == Lane::Immediate || !missed.again() {
                return Err(missed);
            }
            failed += 1;
            let Some(wait) = pacer::backoff(failed) else {
                return Err(missed);
            };
            tokio::time::sleep(wait).await;
        }
    }

    /// What the answer to the call of `id` says, where it reads: its error
    /// at any status, its result at status 200.
    fn reply<'b, T: Deserialize<'b>>(&self, a: &'b Answer, id: u64) -> Result<Reply<T>, ReadError> {
        let status = || ReadError::Failed(format!("an answer of status {}", a.status));
        match answer::reply(&a.body, id) {
            Ok(Reply::Error { code, message }) => Ok(Reply::Error { code, message }),
            Ok(reply) if a.status == 200 => Ok(reply),
            Err(why) if a.status == 200 => Err(ReadError::Failed(why)),
            _ => Err(status()),
        }
    }

    /// The endpoint's error: worth asking again where the abilities say.
    fn refused(&self, code: i64, message: &str) -> ReadError {
        let why = format!("the endpoint's error {code}: {}", clip(message));
        if self.abilities.retry_codes.contains(&code) {
            ReadError::Transient(why)
        } else {
            ReadError::Failed(why)
        }
    }

    /// The answer's result, where it has one.
    fn result<'b, T: Deserialize<'b>>(&self, a: &'b Answer, id: u64) -> Result<T, Missed> {
        match self.reply(a, id)? {
            Reply::Result(value) => Ok(value),
            Reply::Null => Err(ReadError::Failed("an answer with no result".to_string()).into()),
            Reply::Error { code, message } => Err(self.refused(code, &message).into()),
        }
    }

    /// What a `getBlock` of `slot` answered; `None`: the slot was skipped.
    fn of_block<T>(&self, slot: u64, reply: Reply<T>) -> Result<Option<T>, Missed> {
        match reply {
            Reply::Result(b) => Ok(Some(b)),
            Reply::Error { code, .. } if answer::SLOT_SKIPPED.contains(&code) => Ok(None),
            Reply::Null => Err(ReadError::Transient(format!("no block of slot {slot} yet")).into()),
            Reply::Error { code, message } if code == answer::BLOCK_NOT_AVAILABLE => Err(
                ReadError::Transient(format!("no block of slot {slot} yet: {}", clip(&message)))
                    .into(),
            ),
            Reply::Error { code, message }
                if answer::says_too_large(&message)
                    && !self.abilities.retry_codes.contains(&code) =>
            {
                Err(Missed::Smaller(format!(
                    "the endpoint's error {code} on the block of slot {slot}: {}",
                    clip(&message)
                )))
            }
            Reply::Error { code, message } => Err(self.refused(code, &message).into()),
        }
    }

    /// **The keys the block of `slot` wrote, by its transactions**, where
    /// one answer could not hold it, for the reason `why`: its signatures,
    /// then each transaction that did not fail. Any that cannot be read
    /// fails the block: what it wrote would be missed. Where they would pass
    /// [`BY_TRANSACTIONS`], `why` stands.
    async fn writes_by_transactions(
        &self,
        slot: u64,
        why: String,
    ) -> Result<Option<Vec<Address>>, Missed> {
        let signatures = self
            .call(
                |id| answer::block_signatures(id, slot),
                Lane::Background,
                self.call_in,
                |a, id| {
                    let reply = self.reply::<answer::Signatures>(a, id)?;
                    Ok(self.of_block(slot, reply)?.map(|b| b.signatures))
                },
            )
            .await?;
        let Some(signatures) = signatures else {
            return Ok(None);
        };
        if !self.take_by_transactions(signatures.len() as u64) {
            return Err(Missed::Smaller(why));
        }
        let signatures = self.not_failed(signatures, slot).await;
        let next = AtomicUsize::new(0);
        let out = AtomicUsize::new(TRANSACTIONS_OUT);
        let readers = (0..TRANSACTIONS_OUT).map(|reader| -> Boxed<'_, _> {
            let (signatures, next, out) = (&signatures, &next, &out);
            Box::pin(async move {
                let mut keys = Vec::new();
                while reader < out.load(Ordering::Relaxed) {
                    let Some(signature) = signatures.get(next.fetch_add(1, Ordering::Relaxed))
                    else {
                        break;
                    };
                    loop {
                        match self.transaction_writes(signature, slot).await {
                            Ok(wrote) => break keys.extend(wrote),
                            // The endpoint takes fewer of these a second
                            // than the pace: one reader fewer, the first
                            // never, and the same again.
                            Err(Missed::Read(ReadError::Limited { .. })) => {
                                let _ =
                                    out.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |n| {
                                        (n > 1).then(|| n - 1)
                                    });
                            }
                            Err(missed) => return Err(missed),
                        }
                    }
                }
                Ok::<_, Missed>(keys)
            })
        });
        let reading = join::all(readers.collect());
        let mut keys = tokio::time::timeout(BY_TRANSACTIONS, reading)
            .await
            .map_err(|_| ReadError::Timeout)??;
        let mut seen = HashSet::new();
        keys.retain(|key| seen.insert(*key));
        Ok(Some(keys))
    }

    /// Those of `signatures` the endpoint does not say failed in `slot`:
    /// all of them where it does not say.
    async fn not_failed(&self, signatures: Vec<String>, slot: u64) -> Vec<String> {
        let mut left = Vec::with_capacity(signatures.len());
        for some in signatures.chunks(answer::STATUSES_A_CALL) {
            let failed = self
                .call(
                    |id| answer::statuses(id, some),
                    Lane::Background,
                    self.call_in,
                    |a, id| {
                        let said: answer::Statuses = self.result(a, id)?;
                        Ok(answer::failed(said, slot))
                    },
                )
                .await
                .unwrap_or_default();
            let of = |n: usize| failed.get(n).copied().unwrap_or(false);
            left.extend(
                (some.iter().enumerate())
                    .filter(|(n, _)| !of(*n))
                    .map(|(_, s)| s.clone()),
            );
        }
        left
    }

    /// The keys the transaction `signature` of the block of `slot` wrote.
    async fn transaction_writes(&self, signature: &str, slot: u64) -> Result<Vec<Address>, Missed> {
        self.call(
            |id| answer::transaction(id, signature),
            Lane::Background,
            self.call_in,
            |a, id| match self.reply::<answer::Transaction<'_>>(a, id)? {
                Reply::Result(t) => {
                    answer::written(t, slot).map_err(|why| ReadError::Failed(why).into())
                }
                Reply::Null => Err(ReadError::Transient(format!(
                    "no transaction {signature} of slot {slot} yet"
                ))
                .into()),
                Reply::Error { code, message } => Err(self.refused(code, &message).into()),
            },
        )
        .await
    }

    /// Takes `calls` of what [`BY_TRANSACTIONS`] leaves, where it leaves as
    /// many.
    fn take_by_transactions(&self, calls: u64) -> bool {
        let mut taken = lock(&self.by_transactions);
        if taken.0.elapsed() >= BY_TRANSACTIONS_EVERY {
            *taken = (Instant::now(), 0);
        }
        let fits = taken.1.saturating_add(calls) <= self.by_transactions_most;
        if fits {
            taken.1 += calls;
        }
        fits
    }

    /// The accounts of one block of keys. On the background lane, a block
    /// that failed as a smaller one may not is asked in pieces.
    fn block<'a>(
        &'a self,
        keys: &'a [Address],
        lane: Lane,
    ) -> Boxed<'a, Result<Vec<Read>, ReadError>> {
        Box::pin(async move {
            // A program's data read in parts before: its header first, with
            // no whole read the endpoint refused.
            if let ([key], Lane::Background) = (keys, lane) {
                if held(&self.programs).contains_key(key) {
                    match self.in_parts(key).await {
                        Ok(read) => return Ok(vec![read]),
                        Err(Parts::Missed(m)) => return Err(m.told()),
                        Err(Parts::NotProgramData) => {}
                    }
                }
            }
            // Beside other accounts they are read apart, all their headers
            // in one call: an answer that holds a program's data is past
            // the cap, and the block would be asked for again a few keys
            // at a time.
            if lane == Lane::Background && keys.len() > 1 {
                let programs: Vec<Address> = {
                    let programs = held(&self.programs);
                    (keys.iter().copied())
                        .filter(|key| programs.contains_key(key))
                        .collect()
                };
                if !programs.is_empty() {
                    let again = self.held_again(&programs).await.map_err(Missed::told)?;
                    let mut read: HashMap<Address, Read> = (again.into_iter().flatten())
                        .map(|read| (read.key, read))
                        .collect();
                    let rest: Vec<Address> = (keys.iter().copied())
                        .filter(|key| !read.contains_key(key))
                        .collect();
                    if !rest.is_empty() {
                        let rest = self.block(&rest, lane).await?;
                        read.extend(rest.into_iter().map(|read| (read.key, read)));
                    }
                    return Ok(keys.iter().filter_map(|k| read.get(k).cloned()).collect());
                }
            }
            let read = self
                .call(
                    |id| answer::multiple_accounts(id, keys),
                    lane,
                    self.call_in,
                    |a, id| match self.reply(a, id)? {
                        Reply::Result(m) => answer::reads(keys, m).map_err(Missed::Unread),
                        Reply::Null => {
                            Err(ReadError::Failed("an answer with no result".to_string()).into())
                        }
                        Reply::Error { code, message }
                            if (code == answer::INVALID_PARAMS
                                || answer::says_too_large(&message))
                                && !self.abilities.retry_codes.contains(&code) =>
                        {
                            Err(Missed::Smaller(format!(
                                "the endpoint's error {code} on its keys: {}",
                                clip(&message)
                            )))
                        }
                        Reply::Error { code, message } => Err(self.refused(code, &message).into()),
                    },
                )
                .await;
            match read {
                Err(Missed::Smaller(_) | Missed::Unread(_))
                    if lane == Lane::Background && keys.len() > 1 =>
                {
                    self.tallies.split.fetch_add(1, Ordering::Relaxed);
                    let piece = if keys.len() > PIECE { PIECE } else { 1 };
                    let pieces = keys.chunks(piece).map(|p| self.block(p, lane)).collect();
                    join::all(pieces).await
                }
                Err(missed @ (Missed::Smaller(_) | Missed::Read(ReadError::Failed(_))))
                    if lane == Lane::Background && keys.len() == 1 =>
                {
                    match self.in_parts(&keys[0]).await {
                        Ok(read) => Ok(vec![read]),
                        Err(Parts::NotProgramData) => Err(missed.told()),
                        Err(Parts::Missed(m)) => Err(m.told()),
                    }
                }
                read => read.map_err(Missed::told),
            }
        })
    }

    /// **A program's data in parts**, where one answer of the endpoint did
    /// not hold it: [`PART`] bytes a call from the start, until a part
    /// comes back short, then its header again. Held only where the header
    /// is the one the first part read, an upgrade between the parts being
    /// what rewrites it, and where the parts are as long as the node says
    /// the account is. The read is at the slot of the first part. An
    /// account that is not a program's data is not read so.
    ///
    /// One read in parts of an account at a time: a caller that comes
    /// while another reads it waits, then takes the bytes that read held
    /// by their header, and the parts are asked for once.
    async fn in_parts(&self, key: &Address) -> Result<Read, Parts> {
        let turn = (self.turns.lock())
            .unwrap_or_else(PoisonError::into_inner)
            .entry(*key)
            .or_default()
            .clone();
        let _turn = turn.lock().await;
        let again = self.held_again(std::slice::from_ref(key)).await?;
        if let Some(read) = again.into_iter().flatten().next() {
            return Ok(read);
        }
        let first = self.part(key, 0, PART).await?;
        let Some(head) = first.account else {
            return Ok(Read {
                key: *key,
                slot: first.slot,
                account: None,
            });
        };
        if head.owner != LOADER
            || head.data.len() < PROGRAM_DATA_HEADER
            || head.data[..4] != PROGRAM_DATA
        {
            return Err(Parts::NotProgramData);
        }
        let torn = |why: &str| {
            Parts::Missed(Missed::Read(ReadError::Transient(format!(
                "a program's data written while it was read in parts: {why}"
            ))))
        };
        let mut data = head.data.to_vec();
        let mut last = data.len();
        while last == PART && data.len() < ACCOUNT_MOST {
            let next = self.part(key, data.len(), PART).await?;
            let Some(more) = next.account.filter(|a| a.owner == LOADER) else {
                return Err(torn("it left the loader"));
            };
            last = more.data.len();
            data.extend_from_slice(&more.data);
        }
        if let Some(space) = first.space {
            if u64::try_from(data.len()) != Ok(space) {
                return Err(Parts::Missed(Missed::Read(ReadError::Failed(format!(
                    "{} bytes read in parts of an account of {space}",
                    data.len()
                )))));
            }
        }
        let again = self.part(key, 0, PROGRAM_DATA_HEADER).await?;
        if again.account.map(|a| a.data) != Some(data[..PROGRAM_DATA_HEADER].into()) {
            return Err(torn("its header changed"));
        }
        let data: std::sync::Arc<[u8]> = data.into();
        if let Some(space) = first.space {
            held(&self.programs).insert(
                *key,
                Held {
                    head: data[..PROGRAM_DATA_HEADER].into(),
                    space,
                    data: data.clone(),
                },
            );
        }
        Ok(Read {
            key: *key,
            slot: first.slot,
            account: Some(dad_venue::Account {
                data,
                owner: head.owner,
                lamports: head.lamports,
            }),
        })
    }

    /// **Programs' data read in parts before, read again by their headers
    /// alone**: one call of [`PROGRAM_DATA_HEADER`] bytes of each of `keys`.
    /// Where a header and its account's size are those of the bytes held,
    /// nothing was written since (a deploy, an upgrade or an extension
    /// rewrites the slot in the header, as the read in parts already holds
    /// between its parts), and the bytes held are the account's at the slot
    /// of this call. `None` in a key's place where nothing is held of it, or
    /// its header or size moved: what was held is let go, and the account is
    /// read in parts.
    async fn held_again(&self, keys: &[Address]) -> Result<Vec<Option<Read>>, Missed> {
        let was: Vec<Option<Held>> = {
            let programs = held(&self.programs);
            keys.iter().map(|key| programs.get(key).cloned()).collect()
        };
        if was.iter().all(Option::is_none) {
            return Ok(vec![None; keys.len()]);
        }
        let now = self.parts(keys, 0, PROGRAM_DATA_HEADER).await?;
        let again = keys.iter().zip(was).zip(now).map(|((key, was), now)| {
            let (was, slot) = (was?, now.slot);
            match now.account {
                Some(a)
                    if a.owner == LOADER && a.data == was.head && now.space == Some(was.space) =>
                {
                    Some(Read {
                        key: *key,
                        slot,
                        account: Some(dad_venue::Account {
                            data: was.data,
                            owner: a.owner,
                            lamports: a.lamports,
                        }),
                    })
                }
                _ => {
                    held(&self.programs).remove(key);
                    None
                }
            }
        });
        Ok(again.collect())
    }

    /// `len` bytes of the account at `key` from `offset`, on the
    /// background lane.
    async fn part(&self, key: &Address, offset: usize, len: usize) -> Result<answer::Part, Missed> {
        let part = self.parts(std::slice::from_ref(key), offset, len).await?;
        (part.into_iter().next())
            .ok_or_else(|| ReadError::Failed("an answer with no account".to_string()).into())
    }

    /// `len` bytes of each account at `keys` from `offset`, in one call on
    /// the background lane.
    async fn parts(
        &self,
        keys: &[Address],
        offset: usize,
        len: usize,
    ) -> Result<Vec<answer::Part>, Missed> {
        self.call(
            |id| answer::account_parts(id, keys, offset, len),
            Lane::Background,
            self.call_in,
            |a, id| match self.reply(a, id)? {
                Reply::Result(m) => {
                    answer::parts(keys.len(), m).map_err(|why| ReadError::Failed(why).into())
                }
                Reply::Null => {
                    Err(ReadError::Failed("an answer with no result".to_string()).into())
                }
                Reply::Error { code, message } => Err(self.refused(code, &message).into()),
            },
        )
        .await
    }
}

/// Why a program's data was not read in parts.
enum Parts {
    /// The account is not a program's data: the whole read's error stands.
    NotProgramData,
    Missed(Missed),
}

impl From<Missed> for Parts {
    fn from(m: Missed) -> Parts {
        Parts::Missed(m)
    }
}

impl Reader for JsonRpc {
    fn abilities(&self) -> Abilities {
        self.abilities.clone()
    }

    fn tally(&self) -> Option<Tally> {
        Some(self.tallies.tally())
    }

    fn accounts<'a>(&'a self, keys: &'a [Address], lane: Lane) -> Reading<'a, Vec<Read>> {
        Box::pin(async move {
            let blocks = keys
                .chunks(KEYS_A_CALL)
                .map(|block| self.block(block, lane))
                .collect();
            join::all(blocks).await
        })
    }

    fn heads<'a>(&'a self, keys: &'a [Address], most: usize) -> Reading<'a, Vec<Head>> {
        Box::pin(async move {
            let mut heads = Vec::with_capacity(keys.len());
            for block in keys.chunks(KEYS_A_CALL) {
                let parts = self.parts(block, 0, most).await.map_err(Missed::told)?;
                heads.extend(block.iter().zip(parts).map(|(key, part)| Head {
                    read: Read {
                        key: *key,
                        slot: part.slot,
                        account: part.account,
                    },
                    len: part.space.and_then(|space| usize::try_from(space).ok()),
                }));
            }
            Ok(heads)
        })
    }

    fn block_writes<'a>(&'a self, slot: u64) -> Reading<'a, Option<Vec<Address>>> {
        Box::pin(async move {
            if !self.abilities.blocks {
                return Err(ReadError::NotOffered);
            }
            let whole = self
                .call(
                    |id| answer::block(id, slot),
                    Lane::Background,
                    self.call_in,
                    |a, id| match self.of_block(slot, self.reply::<answer::Block<'_>>(a, id)?)? {
                        Some(b) => answer::writes(b)
                            .map(Some)
                            .map_err(|why| ReadError::Failed(why).into()),
                        None => Ok(None),
                    },
                )
                .await;
            match whole {
                Err(Missed::Smaller(why)) => self.writes_by_transactions(slot, why).await,
                whole => whole,
            }
            .map_err(Missed::told)
        })
    }

    fn scan<'a>(&'a self, f: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
        Box::pin(async move {
            if !self.abilities.program_scan {
                return Err(ReadError::NotOffered);
            }
            self.call(
                |id| answer::program_accounts(id, f),
                Lane::Background,
                self.scan_in,
                |a, id| {
                    answer::scanned(self.result(a, id)?)
                        .map_err(|why| ReadError::Failed(why).into())
                },
            )
            .await
            .map_err(Missed::told)
        })
    }

    fn pools_of<'a>(&'a self, mint: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
        Box::pin(async move {
            if !self.abilities.market_lookup {
                return Ok(None);
            }
            self.call(
                |id| market::request(id, mint),
                Lane::Immediate,
                self.call_in,
                |a, id| match self.reply::<market::Market<'_>>(a, id)? {
                    Reply::Result(m) => m
                        .notes(mint, &self.market_venues)
                        .map(Some)
                        .map_err(Into::into),
                    Reply::Null => {
                        Err(ReadError::Failed("the market result is null".into()).into())
                    }
                    Reply::Error { code: -32601, .. } => Ok(None),
                    Reply::Error { code, message } => Err(self.refused(code, &message).into()),
                },
            )
            .await
            .map_err(Missed::told)
        })
    }

    fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
        Box::pin(async move {
            self.call(
                answer::latest_blockhash,
                Lane::Background,
                self.call_in,
                |a, id| {
                    answer::blockhash(self.result(a, id)?)
                        .map_err(|why| ReadError::Failed(why).into())
                },
            )
            .await
            .map_err(Missed::told)
        })
    }

    fn priority_fees<'a>(&'a self, accounts: &'a [Address]) -> Reading<'a, Vec<u64>> {
        Box::pin(async move {
            self.call(
                |id| answer::prioritization_fees(id, accounts),
                Lane::Background,
                self.call_in,
                |a, id| Ok(answer::fees(self.result(a, id)?)),
            )
            .await
            .map_err(Missed::told)
        })
    }

    fn simulate<'a>(&'a self, transaction: &'a [u8]) -> Reading<'a, Simulated> {
        Box::pin(async move {
            self.call(
                |id| answer::simulation(id, transaction),
                Lane::Background,
                self.call_in,
                |a, id| Ok(answer::simulated(self.result(a, id)?)),
            )
            .await
            .map_err(Missed::told)
        })
    }

    /// `getBlockStats` by slot, where the endpoint offers it.
    fn block_prices<'a>(&'a self, blocks: u32) -> Reading<'a, Vec<u64>> {
        Box::pin(async move {
            if !self.abilities.block_stats {
                return Err(ReadError::NotOffered);
            }
            self.call(
                |id| answer::block_stats(id, blocks),
                Lane::Background,
                self.call_in,
                |a, id| Ok(answer::block_prices(self.result(a, id)?)),
            )
            .await
            .map_err(Missed::told)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_limited_answer_can_name_the_millisecond_wait_without_discovery() {
        let reader = JsonRpc::new(Settings::new("http://127.0.0.1:1")).expect("the settings");
        let mut a = Answer {
            status: 429,
            headers: vec![
                ("x-unrelated-retry-after-ms".into(), "100".into()),
                ("x-dad-retry-after-ms".into(), "750".into()),
                ("retry-after".into(), "2".into()),
            ],
            body: Vec::new(),
        };
        assert_eq!(reader.limited_wait(&a), Duration::from_millis(750));
        a.headers[1].1 = "not a number".into();
        assert_eq!(reader.limited_wait(&a), Duration::from_secs(2));
    }
    /// The most bytes of an account [`capped_node`] serves in one answer:
    /// solana.dad's keyless endpoint served 256 KiB (an answer of
    /// 349,792 bytes) and refused 512 KiB.
    const CAPPED_MOST: usize = 384 << 10;

    /// **A node whose answers cannot hold a program's data**: a whole
    /// read, or a part past [`CAPPED_MOST`], is refused as solana.dad
    /// refuses it (`-32054`); a part within it is served. `header_after` > 0: a header read past that many calls sees
    /// another deploy slot, as an upgrade between the parts would write.
    fn capped_node(
        account: Vec<u8>,
        owner: &'static str,
        header_after: usize,
    ) -> std::net::SocketAddr {
        use std::io::{Read as _, Write as _};
        use std::sync::atomic::AtomicUsize;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let at = listener.local_addr().expect("its address");
        let account = std::sync::Arc::new(account);
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let (account, calls) = (account.clone(), calls.clone());
                std::thread::spawn(move || {
                    let mut got = Vec::new();
                    let mut buf = [0u8; 4096];
                    loop {
                        let text = String::from_utf8_lossy(&got).to_string();
                        let framed = text.find("\r\n\r\n").and_then(|head| {
                            let length: usize = text[..head].lines().find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse().unwrap_or(0))
                            })?;
                            (got.len() >= head + 4 + length).then_some((head, length))
                        });
                        let Some((head, length)) = framed else {
                            let Ok(n) = stream.read(&mut buf) else { return };
                            if n == 0 {
                                return;
                            }
                            got.extend_from_slice(&buf[..n]);
                            continue;
                        };
                        let body = text[head + 4..head + 4 + length].to_string();
                        got.drain(..head + 4 + length);
                        let call = calls.fetch_add(1, Ordering::SeqCst) + 1;
                        let number = |name: &str| -> Option<usize> {
                            let at = body.find(name)? + name.len();
                            body[at..]
                                .chars()
                                .take_while(char::is_ascii_digit)
                                .collect::<String>()
                                .parse()
                                .ok()
                        };
                        let id = number("\"id\":").unwrap_or(0);
                        let answer = match (number("\"offset\":"), number("\"length\":")) {
                            // A part whose answer would pass the cap is
                            // refused as a whole read is.
                            (Some(offset), Some(len)) if len <= CAPPED_MOST => {
                                let mut bytes = account.get(offset.min(account.len())..(offset + len).min(account.len()))
                                    .unwrap_or(&[]).to_vec();
                                if header_after > 0 && call > header_after && offset == 0 {
                                    bytes[4] ^= 1;
                                }
                                format!(
                                    "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"context\":{{\"slot\":{}}},\"value\":[{{\"data\":[\"{}\",\"base64\"],\"owner\":\"{owner}\",\"lamports\":5,\"space\":{}}}]}}}}",
                                    100 + call,
                                    base64::encode(&bytes),
                                    account.len()
                                )
                            }
                            _ => format!(
                                "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"error\":{{\"code\":-32054,\"message\":\"getMultipleAccounts response exceeds this endpoint's size cap\"}}}}"
                            ),
                        };
                        let out = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{answer}",
                            answer.len()
                        );
                        if stream.write_all(out.as_bytes()).is_err() {
                            return;
                        }
                    }
                });
            }
        });
        at
    }

    /// A program's data of `len` bytes: the loader's header, then bytes
    /// that tell each place apart.
    fn program_data(len: usize) -> Vec<u8> {
        let mut data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
        data[..4].copy_from_slice(&PROGRAM_DATA);
        data
    }

    fn read_one(at: std::net::SocketAddr) -> Result<Vec<Read>, ReadError> {
        let mut s = Settings::new(format!("http://{at}"));
        s.abilities = Some(Abilities::baseline());
        let reader = JsonRpc::new(s).expect("the reader");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        let key = Address::new_from_array([9; 32]);
        rt.block_on(reader.accounts(&[key], Lane::Background))
    }

    /// **A program's data past the endpoint's cap is read in parts**, to
    /// the byte, at the slot of its first part.
    #[test]
    fn a_program_data_refused_whole_is_read_in_parts() {
        let account = program_data(2 * PART + 1000);
        let at = capped_node(
            account.clone(),
            "BPFLoaderUpgradeab1e11111111111111111111111",
            0,
        );
        let read = read_one(at).expect("read in parts");
        let got = read[0].account.as_ref().expect("on chain");
        assert_eq!(
            read[0].slot, 102,
            "the whole read was call 1, the first part call 2"
        );
        assert_eq!(got.data.len(), account.len());
        assert!(got.data[..] == account[..]);
        assert_eq!(got.owner, LOADER);
        assert_eq!(got.lamports, 5);
        // A length that is a whole number of parts ends on an empty one.
        let even = program_data(2 * PART);
        let at = capped_node(
            even.clone(),
            "BPFLoaderUpgradeab1e11111111111111111111111",
            0,
        );
        let read = read_one(at).expect("read in parts");
        assert!(read[0].account.as_ref().expect("on chain").data[..] == even[..]);
    }

    /// An upgrade between the parts rewrites the header: the read is not
    /// held, and is worth asking again.
    #[test]
    fn a_program_data_written_between_its_parts_is_not_held() {
        let at = capped_node(
            program_data(PART + 7),
            "BPFLoaderUpgradeab1e11111111111111111111111",
            3,
        );
        let e = read_one(at).expect_err("torn");
        assert!(
            matches!(e, ReadError::Transient(ref why) if why.contains("header changed")),
            "{e:?}"
        );
    }

    /// **Two callers at once read a program's data in parts once**: the
    /// second waits for the first, then reads the header alone.
    #[test]
    fn a_program_data_two_callers_want_is_read_in_parts_once() {
        let at = capped_node(
            program_data(2 * PART + 1000),
            "BPFLoaderUpgradeab1e11111111111111111111111",
            0,
        );
        let mut s = Settings::new(format!("http://{at}"));
        s.abilities = Some(Abilities::baseline());
        let reader = JsonRpc::new(s).expect("the reader");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        let key = [Address::new_from_array([9; 32])];
        let both = (0..2)
            .map(|_| reader.accounts(&key, Lane::Background))
            .collect();
        let read = rt.block_on(join::all(both)).expect("read");
        let data = |n: usize| &read[n].account.as_ref().expect("on chain").data;
        assert!(std::sync::Arc::ptr_eq(data(0), data(1)));
        let tally = reader.tally().expect("counted");
        assert_eq!(tally.calls(Lane::Background, Outcome::TooLarge), 2);
        // Three parts and the header, then the header.
        assert_eq!(tally.calls(Lane::Background, Outcome::Answered), 5);
    }

    /// **A program's data read in parts is read again by its header
    /// alone** while the header holds: one call, no whole read, the bytes
    /// kept, at that call's slot. An upgrade rewrites the header, and the
    /// data is read in parts again.
    #[test]
    fn a_program_data_read_again_is_its_header_alone_until_an_upgrade() {
        let account = program_data(2 * PART + 1000);
        // From call 7 on, the header reads as an upgrade wrote it.
        let at = capped_node(
            account.clone(),
            "BPFLoaderUpgradeab1e11111111111111111111111",
            6,
        );
        let mut s = Settings::new(format!("http://{at}"));
        s.abilities = Some(Abilities::baseline());
        let reader = JsonRpc::new(s).expect("the reader");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        let key = Address::new_from_array([9; 32]);
        let read = || {
            let mut read = rt
                .block_on(reader.accounts(&[key], Lane::Background))
                .expect("read");
            read.remove(0)
        };
        // Calls 1 to 5: refused whole, three parts, the header again.
        let first = read();
        assert_eq!(first.slot, 102);
        // Call 6: the header alone, as it was.
        let again = read();
        assert_eq!(again.slot, 106, "one call");
        let kept = |r: &Read| r.account.as_ref().expect("on chain").data.clone();
        assert!(std::sync::Arc::ptr_eq(&kept(&first), &kept(&again)));
        // Call 7: the header moved; calls 8 to 11 read the parts again.
        let upgraded = read();
        assert_eq!(upgraded.slot, 108);
        let data = kept(&upgraded);
        assert_eq!(data[4], account[4] ^ 1);
        assert!(data[PROGRAM_DATA_HEADER..] == account[PROGRAM_DATA_HEADER..]);
        let tally = reader.tally().expect("counted");
        assert_eq!(
            tally.calls(Lane::Background, Outcome::TooLarge),
            1,
            "one whole read"
        );
        assert_eq!(tally.calls(Lane::Background, Outcome::Answered), 10);
    }

    /// **A node that answers `getMultipleAccounts` of `most` keys at
    /// most**, and refuses a larger block with `code` and `message`; each
    /// account it gives holds the first 8 bytes of its key, and a part of
    /// one is a program's header of zeros. Its calls are counted.
    fn keys_capped_node(
        most: usize,
        code: i64,
        message: &'static str,
    ) -> (
        std::net::SocketAddr,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) {
        use std::io::{Read as _, Write as _};
        use std::sync::atomic::AtomicUsize;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let at = listener.local_addr().expect("its address");
        let calls = std::sync::Arc::new(AtomicUsize::new(0));
        let counted = calls.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let calls = calls.clone();
                std::thread::spawn(move || {
                    let mut got = Vec::new();
                    let mut buf = [0u8; 4096];
                    loop {
                        let text = String::from_utf8_lossy(&got).to_string();
                        let framed = text.find("\r\n\r\n").and_then(|head| {
                            let length: usize = text[..head].lines().find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse().unwrap_or(0))
                            })?;
                            (got.len() >= head + 4 + length).then_some((head, length))
                        });
                        let Some((head, length)) = framed else {
                            let Ok(n) = stream.read(&mut buf) else { return };
                            if n == 0 {
                                return;
                            }
                            got.extend_from_slice(&buf[..n]);
                            continue;
                        };
                        let body = text[head + 4..head + 4 + length].to_string();
                        got.drain(..head + 4 + length);
                        calls.fetch_add(1, Ordering::SeqCst);
                        let id: String = body
                            .split("\"id\":")
                            .nth(1)
                            .unwrap_or("0")
                            .chars()
                            .take_while(char::is_ascii_digit)
                            .collect();
                        let list = body
                            .split("[[")
                            .nth(1)
                            .and_then(|rest| rest.split(']').next())
                            .unwrap_or("");
                        let keys: Vec<&str> =
                            list.split(',').map(|k| k.trim_matches('"')).collect();
                        let answer = if keys.len() > most {
                            format!(
                                "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"error\":{{\"code\":{code},\"message\":\"{message}\"}}}}"
                            )
                        } else {
                            let values: Vec<String> = keys
                                .iter()
                                .map(|k| {
                                    let key: Address = k.parse().expect("a key");
                                    if body.contains("dataSlice") {
                                        return format!(
                                            "{{\"data\":[\"{}\",\"base64\"],\"executable\":false,\"lamports\":1,\"owner\":\"{LOADER}\",\"rentEpoch\":0,\"space\":1}}",
                                            base64::encode(&[0; PROGRAM_DATA_HEADER])
                                        );
                                    }
                                    format!(
                                        "{{\"data\":[\"{}\",\"base64\"],\"executable\":false,\"lamports\":1,\"owner\":\"11111111111111111111111111111111\",\"rentEpoch\":0,\"space\":8}}",
                                        base64::encode(&key.to_bytes()[..8])
                                    )
                                })
                                .collect();
                            format!(
                                "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"context\":{{\"slot\":7}},\"value\":[{}]}}}}",
                                values.join(",")
                            )
                        };
                        let out = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{answer}",
                            answer.len()
                        );
                        if stream.write_all(out.as_bytes()).is_err() {
                            return;
                        }
                    }
                });
            }
        });
        (at, counted)
    }

    /// The accounts at `keys` on the background lane, and what the reader
    /// counted of its calls.
    fn read_keys(
        at: std::net::SocketAddr,
        keys: &[Address],
    ) -> (Result<Vec<Read>, ReadError>, Tally) {
        let mut s = Settings::new(format!("http://{at}"));
        s.abilities = Some(Abilities::baseline());
        let reader = JsonRpc::new(s).expect("the reader");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        let read = rt.block_on(reader.accounts(keys, Lane::Background));
        (read, reader.tally().expect("a tally"))
    }

    /// **A block refused for the size of its answer is read in pieces**:
    /// 25 keys from a node that answers 4 at most, refusing more as
    /// solana.dad refuses an answer past its cap: the block (1 call), its
    /// pieces of 10, 10 and 5 (3), then each key alone (25), every
    /// account read, each its own.
    #[test]
    fn a_block_refused_for_its_size_is_read_in_pieces() {
        let (at, calls) = keys_capped_node(
            4,
            -32054,
            "getMultipleAccounts response exceeds this endpoint's size cap",
        );
        let keys: Vec<Address> = (1..=25u8)
            .map(|n| Address::new_from_array([n; 32]))
            .collect();
        let (reads, tally) = read_keys(at, &keys);
        let reads = reads.expect("read in pieces");
        assert_eq!(reads.len(), keys.len());
        for (read, key) in reads.iter().zip(&keys) {
            assert_eq!(read.key, *key);
            let account = read.account.as_ref().expect("on chain");
            assert_eq!(account.data[..], key.to_bytes()[..8]);
        }
        assert_eq!(calls.load(Ordering::SeqCst), 1 + 3 + 25);
        // Counted: the block and its three pieces refused for their size,
        // each split, and the 25 keys answered; the refusal's code kept.
        let background = |outcome| tally.calls(Lane::Background, outcome);
        assert_eq!(
            (
                background(Outcome::TooLarge),
                background(Outcome::Answered),
                tally.split,
                tally.last_refusal
            ),
            (4, 25, 4, -32054)
        );
        let others: u64 = tally.calls.iter().flatten().sum();
        assert_eq!(others, 29);
    }

    /// **Programs' data read in parts before are read apart from the rest of
    /// their block**: their headers in one call, the rest in another, and
    /// nothing is refused for its size; every account is in its place.
    #[test]
    fn programs_data_are_read_apart_from_their_block() {
        let refusal = "getMultipleAccounts response exceeds this endpoint's size cap";
        let (at, calls) = keys_capped_node(9, -32054, refusal);
        let mut s = Settings::new(format!("http://{at}"));
        s.abilities = Some(Abilities::baseline());
        let reader = JsonRpc::new(s).expect("the reader");
        let keys: Vec<Address> = (1..=11u8)
            .map(|n| Address::new_from_array([n; 32]))
            .collect();
        let bytes: std::sync::Arc<[u8]> = [7; 99].into();
        for program in [4, 7] {
            let was = Held {
                head: [0; PROGRAM_DATA_HEADER].into(),
                space: 1,
                data: bytes.clone(),
            };
            held(&reader.programs).insert(keys[program], was);
        }
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        let reads = rt.block_on(reader.accounts(&keys, Lane::Background));
        let reads = reads.expect("read");
        assert_eq!(reads.len(), keys.len());
        for (n, (read, key)) in reads.iter().zip(&keys).enumerate() {
            assert_eq!(read.key, *key);
            let data = &read.account.as_ref().expect("on chain").data;
            match n {
                4 | 7 => assert!(std::sync::Arc::ptr_eq(data, &bytes)),
                _ => assert_eq!(data[..], key.to_bytes()[..8]),
            }
        }
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

    /// **Another refusal is not split**: a node that refuses every block
    /// for a reason that is not its size (a key with no plan) is asked
    /// once, and the refusal stands.
    #[test]
    fn a_refusal_that_is_not_of_size_is_not_split() {
        let (at, calls) = keys_capped_node(0, -32056, "no RPC plan on this key");
        let keys: Vec<Address> = (1..=25u8)
            .map(|n| Address::new_from_array([n; 32]))
            .collect();
        let (read, tally) = read_keys(at, &keys);
        let e = read.expect_err("refused");
        assert!(
            matches!(e, ReadError::Failed(ref why) if why.contains("-32056")),
            "{e:?}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 1);
        assert_eq!(
            (
                tally.calls(Lane::Background, Outcome::Refused),
                tally.split,
                tally.last_refusal
            ),
            (1, 0, -32056)
        );
    }

    /// A node that refuses every block for the size of its answer, gives
    /// `signatures` of it, and of each transaction what `transaction` says
    /// of its signature, nothing for a limited answer; the calls it took.
    fn large_block_node(
        signatures: usize,
        transaction: fn(&str) -> String,
    ) -> (
        std::net::SocketAddr,
        std::sync::Arc<std::sync::atomic::AtomicUsize>,
    ) {
        use std::io::{Read as _, Write as _};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a port");
        let at = listener.local_addr().expect("its address");
        let calls = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = calls.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let calls = calls.clone();
                std::thread::spawn(move || {
                    let mut got = String::new();
                    let mut buf = [0u8; 4096];
                    while let Ok(n @ 1..) = stream.read(&mut buf) {
                        got.push_str(&String::from_utf8_lossy(&buf[..n]));
                        let Some((_, body)) =
                            got.split_once("\r\n\r\n").filter(|(_, b)| b.ends_with('}'))
                        else {
                            continue;
                        };
                        calls.fetch_add(1, Ordering::SeqCst);
                        let after = |mark: &str| body.split(mark).nth(1).unwrap_or("").to_string();
                        let id = after("\"id\":");
                        let id = id.split(',').next().unwrap_or("0");
                        let said = if body.contains("getSignatureStatuses") {
                            // The transaction 5 failed here, 6 in another
                            // slot; of the others nothing is known.
                            "\"result\":{\"value\":[null,null,null,null,null,{\"slot\":7,\"err\":{}},{\"slot\":8,\"err\":{}}]}".to_string()
                        } else if body.contains("getTransaction") {
                            transaction(after("[\"").split('"').next().unwrap_or(""))
                        } else if body.contains("\"signatures\"") {
                            let all: Vec<String> =
                                (0..signatures).map(|n| format!("\"{n}\"")).collect();
                            format!("\"result\":{{\"signatures\":[{}]}}", all.join(","))
                        } else {
                            "\"error\":{\"code\":-32054,\"message\":\"response exceeds this endpoint's size cap\"}".to_string()
                        };
                        let out = format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},{said}}}");
                        let sent = write!(
                            stream,
                            "HTTP/1.1 {}\r\nx-dad-retry-after-ms: 1\r\ncontent-length: {}\r\n\r\n{out}",
                            if said.is_empty() { "429 Limited" } else { "200 OK" },
                            out.len()
                        );
                        if sent.is_err() {
                            return;
                        }
                        got.clear();
                    }
                });
            }
        });
        (at, counted)
    }

    /// The writes of the block of slot 7.
    fn read_block(
        at: std::net::SocketAddr,
        per_second: u32,
    ) -> Result<Option<Vec<Address>>, ReadError> {
        let mut s = Settings::new(format!("http://{at}"));
        s.per_second = NonZeroU32::new(per_second).expect("not zero");
        s.abilities = Some(Abilities {
            blocks: true,
            ..Abilities::baseline()
        });
        let reader = JsonRpc::new(s).expect("the reader");
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        rt.block_on(reader.block_writes(7))
    }

    /// A transaction of slot 7 that wrote the account of its number's first
    /// digit, and read another.
    fn wrote_one(signature: &str) -> String {
        let first = signature.as_bytes()[0];
        format!(
            "\"result\":{{\"slot\":7,\"meta\":{{\"err\":null}},\"transaction\":{{\"message\":{{\"accountKeys\":[{{\"pubkey\":\"{}\",\"writable\":true}},{{\"pubkey\":\"{}\",\"writable\":false}}]}}}}}}",
            Address::new_from_array([first; 32]),
            Address::new_from_array([99; 32]),
        )
    }

    /// **A block one answer cannot hold is read by its transactions**: the
    /// block refused once, its signatures, then each of its 40, more than go
    /// out at once, but the one that failed; each key written told once
    /// (the account 5 is of the transaction 5 alone).
    #[test]
    fn a_block_too_large_is_read_by_its_transactions() {
        let (at, calls) = large_block_node(40, wrote_one);
        let read = read_block(at, 1_000);
        let mut keys = read.expect("read").expect("a block");
        keys.sort();
        let wrote: Vec<Address> = (b'0'..=b'9')
            .filter(|n| *n != b'5')
            .map(|n| Address::new_from_array([n; 32]))
            .collect();
        assert_eq!(keys, wrote);
        assert_eq!(calls.load(Ordering::SeqCst), 1 + 1 + 1 + 39);
    }

    /// **A limited endpoint is asked less at once, and its block is read**:
    /// one transaction refused as many times as a call is tried is asked
    /// again (red: the block given up, and all that is held read again).
    #[test]
    fn a_limited_transaction_does_not_fail_its_block() {
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        let (at, calls) = large_block_node(40, |signature| {
            let limited = signature == "33"
                && ASKED.fetch_add(1, Ordering::SeqCst) < pacer::ATTEMPTS as usize;
            if limited {
                String::new()
            } else {
                wrote_one(signature)
            }
        });
        let read = read_block(at, 1_000);
        assert_eq!(read.expect("read").map(|keys| keys.len()), Some(9));
        assert_eq!(calls.load(Ordering::SeqCst), 1 + 1 + 1 + 39 + 6);
    }

    /// **A transaction that cannot be read fails its block**: what it wrote
    /// would be missed without a word.
    #[test]
    fn a_block_with_a_transaction_unread_is_not_told() {
        let (at, _) = large_block_node(40, |signature| match signature {
            "33" => "\"error\":{\"code\":-32000,\"message\":\"no\"}".to_string(),
            "34" => wrote_one(signature).replace("\"slot\":7", "\"slot\":8"),
            _ => wrote_one(signature),
        });
        let read = read_block(at, 1_000);
        assert!(matches!(read, Err(ReadError::Failed(_))), "{read:?}");
    }

    /// **Blocks read by their transactions take a part of the pace, no
    /// more**: at two calls a second 120 are theirs, so a block of 121 is
    /// refused as the endpoint refused it, with none of its transactions
    /// asked for; what one block took, the next does not have.
    #[test]
    fn blocks_read_by_their_transactions_take_a_bounded_part_of_the_pace() {
        let (at, calls) = large_block_node(121, wrote_one);
        let read = read_block(at, 2);
        assert!(
            matches!(&read, Err(ReadError::Failed(why)) if why.contains("-32054")),
            "{read:?}"
        );
        assert_eq!(calls.load(Ordering::SeqCst), 2);
        let reader = JsonRpc::new(Settings::new("http://127.0.0.1:1")).expect("the reader");
        let most = u64::from(PER_SECOND.get()) * 60;
        assert!(reader.take_by_transactions(most - 1));
        assert!(!reader.take_by_transactions(2));
        assert!(reader.take_by_transactions(1));
        assert!(!reader.take_by_transactions(1));
    }

    /// Any other account refused whole keeps the endpoint's refusal.
    #[test]
    fn another_account_refused_whole_is_not_read_in_parts() {
        let at = capped_node(
            program_data(PART + 7),
            "11111111111111111111111111111111",
            0,
        );
        let e = read_one(at).expect_err("refused");
        assert!(
            matches!(e, ReadError::Failed(ref why) if why.contains("-32054")),
            "{e:?}"
        );
    }

    /// The head of an account an endpoint refuses whole is one call: its
    /// first bytes, at that call's slot, and how long the account is.
    #[test]
    fn the_head_of_an_account_is_its_first_bytes_and_its_length() {
        let data = program_data(3 * PART);
        let at = capped_node(
            data.clone(),
            "BPFLoaderUpgradeab1e11111111111111111111111",
            0,
        );
        let mut settings = Settings::new(format!("http://{at}/"));
        settings.per_second = NonZeroU32::new(1_000).expect("not zero");
        let reader = JsonRpc::new(settings).expect("a reader");
        let key = Address::new_from_array([7; 32]);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        let heads = rt
            .block_on(reader.heads(&[key], PROGRAM_DATA_HEADER))
            .expect("read");
        let [head] = heads.as_slice() else {
            panic!("{heads:?}");
        };
        let account = head.read.account.as_ref().expect("on chain");
        assert_eq!(account.data[..], data[..PROGRAM_DATA_HEADER]);
        assert_eq!((head.read.key, head.read.slot), (key, 101));
        assert_eq!(head.len, Some(data.len()));
        let tally = reader.tally().expect("counted");
        assert_eq!(tally.calls(Lane::Background, Outcome::Answered), 1);
    }
}
