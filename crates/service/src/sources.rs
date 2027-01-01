//! **The sources the settings name**: the feed of record, a standby feed,
//! and the reader of the node.
//!
//! `feed.kind` is one of [`KINDS`], the feeds this service links, checked
//! before anything connects. A kind added later adds its word to that
//! list and its arm to [`build`], in its own change.
//!
//! - **The reader** is any JSON-RPC endpoint (`rpc.url`), paced at
//!   `rpc.calls_per_second`, its calls answered within `rpc.first_byte_ms`
//!   and `rpc.body_ms`. A token goes where `rpc.token_in` says: `path`,
//!   the address's last segment, is what the reader can do; a token to be
//!   sent in a header or a query stops the start, named (the address
//!   itself may carry a query a provider asks for). Its abilities are
//!   those its endpoint's discovery names.
//! - **The feed** is any Yellowstone gRPC endpoint (`feed.url`), its token
//!   sent as `x-token`, its abilities those its version says, the keys of
//!   one subscription capped at `feed.max_keys` where set, and whether it
//!   streams transactions as `feed.transactions` says where set: an
//!   endpoint that answers no version says nothing of it, and is taken to
//!   stream none unless the setting states it does.
//! - **The standby**, where `feed.standby_url` is set, is asked for its
//!   version once: one that does not answer is followed with the
//!   baseline's abilities, and connects by itself when it can.
//!
//! **A provider that does not answer at the start is asked again**, a
//! second after, then two, doubling to thirty, each failure logged as a
//! word of [`FAILURES`] (what kind of failure it was), never with what
//! the provider wrote nor its address; a setting the provider cannot work
//! with (an address that does not read, a token it refuses: `feed.token`
//! is named) stops the start. A halt ends the wait.
//!
//! **A reading runs on the service's runtime** ([`OnRuntime`]): the
//! router polls the futures of a reader on its own workers, with no async
//! runtime, and a network reader's futures need one for their sockets and
//! timers. Each reading is spawned as a task of the runtime the reader was
//! made on, and what the router awaits is that task's end, which the
//! runtime wakes; a reading the router drops aborts its task, which gives
//! back what it took of the pacer.

use std::future::Future;
use std::num::NonZeroU32;
use std::pin::Pin;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use dad_router::settings::TokenIn;
use dad_router::{Module, Settings};
use dad_source::{
    Abilities, Blockhash, Feed, FeedError, Head, Lane, PoolNote, Read, ReadError, Reader, Reading,
    ScanFilter, Simulated,
};
use dad_source_jsonrpc::{JsonRpc, OpenError};
use dad_source_yellowstone::{Watch, Yellowstone};
use dad_venue::info::VenueId;
use dad_venue::Address;
use tokio::runtime::{Handle, Runtime};
use tokio::task::JoinHandle;

use crate::log::{Level, Log, Record};
use crate::signals::Halt;
use crate::Fatal;

/// **The kinds of feed this service links**, by the word `feed.kind`
/// takes.
pub const KINDS: &[&str] = &["yellowstone"];

/// The first wait before a provider that did not answer is asked again.
pub const FIRST_WAIT: Duration = Duration::from_secs(1);

/// The longest wait between two askings.
pub const MOST_WAIT: Duration = Duration::from_secs(30);

/// **What the router is started on.**
pub struct Sources {
    /// The feed of record, then the standby where there is one.
    pub feeds: Vec<Box<dyn Feed>>,
    pub reader: Arc<dyn Reader>,
    /// The report of the feed of record's subscription, where its kind
    /// keeps one.
    pub watch: Option<Watch>,
}

/// **Whether the settings name sources this service can build**, before
/// anything connects.
pub fn check(settings: &Settings) -> Result<(), Fatal> {
    if !KINDS.contains(&settings.feed.kind.as_str()) {
        return Err(Fatal::Setting {
            key: "feed.kind",
            why: format!(
                "{:?} is not a kind of feed this service links ({})",
                settings.feed.kind,
                KINDS.join(", ")
            ),
        });
    }
    reader_settings(settings).map(|_| ())
}

/// `url` with `token` as its path's last segment, before its query.
pub fn with_token(url: &str, token: &str) -> String {
    let (base, query) = match url.find(['?', '#']) {
        Some(at) => url.split_at(at),
        None => (url, ""),
    };
    let sep = if base.ends_with('/') { "" } else { "/" };
    format!("{base}{sep}{token}{query}")
}

/// The reader's settings, from `[rpc]`.
pub fn reader_settings(settings: &Settings) -> Result<dad_source_jsonrpc::Settings, Fatal> {
    let rpc = &settings.rpc;
    let url = match (&rpc.token, rpc.token_in) {
        (None, _) => rpc.url.as_str().to_string(),
        (Some(token), TokenIn::Path) => with_token(rpc.url.as_str(), token.expose()),
        (Some(_), TokenIn::Header | TokenIn::Query) => {
            return Err(Fatal::Setting {
                key: "rpc.token_in",
                why: "the JSON-RPC reader this service links puts a token in the address's \
                      path alone: write path, or the address as the provider asks for it in \
                      rpc.url"
                    .to_string(),
            })
        }
    };
    let mut out = dad_source_jsonrpc::Settings::new(url);
    out.per_second = NonZeroU32::new(rpc.calls_per_second).ok_or(Fatal::Setting {
        key: "rpc.calls_per_second",
        why: "is zero".to_string(),
    })?;
    out.head_in = Duration::from_millis(u64::from(rpc.first_byte_ms));
    out.answer_in = Duration::from_millis(u64::from(rpc.body_ms));
    out.market_lookup = rpc.market_lookup;
    out.blocks = rpc.blocks;
    out.block_stats = rpc.block_stats;
    out.program_scan = rpc.program_scan;
    Ok(out)
}

/// A feed's settings: its address, its token, whether it is asked to
/// compress.
fn feed_settings(url: &str, token: Option<&str>, zstd: bool) -> dad_source_yellowstone::Settings {
    let mut out = dad_source_yellowstone::Settings::new(url);
    out.token = token.map(str::to_string);
    out.zstd = zstd;
    out
}

/// What a source that did not connect said: worth asking again, or what
/// stops the start. Each in a word of [`FAILURES`].
enum Missed {
    Again(&'static str),
    Fatal(Fatal),
}

/// **The words a source's failure is logged with**: never what the
/// provider wrote, which may name hosts (its own, others), only what kind
/// of failure it was. A reader's are its errors' words
/// ([`ReadError::word`]); a feed's, those [`feed_failure`] gives.
pub const FAILURES: [&str; 17] = [
    // A feed's.
    "token_refused",
    "address",
    "unreached",
    "socket",
    "tls_name",
    "tls",
    "http2",
    "no_answer",
    "runtime",
    "no_subscription",
    "refused",
    "failed",
    // A reader's, beside `failed` (`ReadError::WORDS`).
    "busy",
    "limited",
    "timeout",
    "transient",
    "not_offered",
];

/// The leading words of the feed's own failures, and the word each is
/// logged with. What follows them, and a failure that has none of them
/// (a provider's own message), is never written.
const FEED_WORDS: [(&str, &str); 12] = [
    ("the endpoint refuses the token", "token_refused"),
    ("the token", "token_refused"),
    ("the endpoint is not http", "address"),
    ("an endpoint is a host and a port", "address"),
    ("the endpoint's port", "address"),
    ("the endpoint has no host", "address"),
    ("the endpoint cannot be reached", "unreached"),
    ("the socket", "socket"),
    ("TLS", "tls"),
    ("HTTP/2", "http2"),
    ("the endpoint did not answer within", "no_answer"),
    ("no answer within", "no_answer"),
];

/// **What kind of failure a feed's is**, a word of [`FAILURES`]: by the
/// feed's own leading words, else by its kind (`failed`, `refused`, and
/// `address` for a setting).
pub fn feed_failure(e: &FeedError) -> &'static str {
    let (text, otherwise) = match e {
        FeedError::Setting(t) => (t, "address"),
        FeedError::Refused(_) => return "refused",
        FeedError::Failed(t) => (t, "failed"),
    };
    if text.contains("not a name TLS can check") {
        return "tls_name";
    }
    if text.starts_with("a runtime") {
        return "runtime";
    }
    if text.starts_with("the endpoint has no subscription") {
        return "no_subscription";
    }
    FEED_WORDS
        .iter()
        .find(|(lead, _)| text.starts_with(lead))
        .map_or(otherwise, |(_, word)| *word)
}

/// What stops the start where a feed of `url` and `token` failed so.
fn feed_fatal(e: &FeedError, url: &'static str, token: &'static str) -> Fatal {
    let failure = feed_failure(e);
    Fatal::Source {
        key: if failure == "token_refused" {
            token
        } else {
            url
        },
        failure,
    }
}

/// **Builds the sources `settings` name**, asking a provider that does
/// not answer again until it does; `None` where halted first.
pub fn build(
    settings: &Settings,
    rt: &Runtime,
    halt: &Halt,
    log: &Log,
) -> Result<Option<Sources>, Fatal> {
    build_for_modules(settings, rt, halt, log, &[])
}

/// The names a provider's pool rows may give each installed module: every
/// spelling the module answers to (its name, its label, its aliases), each
/// with the module's number.
fn market_venues(modules: &[Module]) -> Vec<(&'static str, VenueId)> {
    modules
        .iter()
        .flat_map(|m| {
            let info = m.venue().info();
            info.spellings().map(move |s| (s, info.id))
        })
        .collect()
}

pub(crate) fn build_for_modules(
    settings: &Settings,
    rt: &Runtime,
    halt: &Halt,
    log: &Log,
    modules: &[Module],
) -> Result<Option<Sources>, Fatal> {
    check(settings)?;
    let mut reader = reader_settings(settings)?;
    reader.market_venues = market_venues(modules);
    let opened = again("node", halt, log, || {
        let open = halt.unless(JsonRpc::open(reader.clone()));
        match rt.block_on(open) {
            None => Ok(None),
            Some(Ok(reader)) => Ok(Some(reader)),
            Some(Err(OpenError::Read(e))) => Err(Missed::Again(e.word())),
            // The reader's own words on its address, which name no part
            // of it; written as a word all the same.
            Some(Err(OpenError::Setting(_))) => Err(Missed::Fatal(Fatal::Source {
                key: "rpc.url",
                failure: "address",
            })),
        }
    })?;
    let Some(reader) = opened else {
        return Ok(None);
    };
    let reader: Arc<dyn Reader> = Arc::new(OnRuntime::new(reader, rt.handle().clone()));
    let abilities = reader.abilities();
    log.event(
        Record::new(Level::Info, "source")
            .word("source", "node")
            .object("abilities")
            .bool("program_scan", abilities.program_scan)
            .bool("blocks", abilities.blocks)
            .bool("market_lookup", abilities.market_lookup)
            .bool("block_stats", abilities.block_stats)
            .end(),
    );

    let feed = &settings.feed;
    let (max_keys, transactions) = (feed.max_keys, feed.transactions);
    let record = feed_settings(
        feed.url.as_str(),
        feed.token.as_ref().map(|t| t.expose()),
        feed.zstd,
    );
    let connected = again("feed", halt, log, || {
        let record = record.clone();
        match on_a_thread(halt, move || connect(record, max_keys, transactions))? {
            None => Ok(None),
            Some(Ok(feed)) => Ok(Some(feed)),
            Some(Err(e @ FeedError::Failed(_))) => Err(Missed::Again(feed_failure(&e))),
            Some(Err(e)) => Err(Missed::Fatal(feed_fatal(&e, "feed.url", "feed.token"))),
        }
    })?;
    let Some(record) = connected else {
        return Ok(None);
    };
    log.event(feed_record("feed", &record.abilities()));
    let watch = record.watch();
    let mut feeds: Vec<Box<dyn Feed>> = vec![Box::new(record)];

    if let Some(url) = &feed.standby_url {
        let standby = feed_settings(
            url.as_str(),
            feed.standby_token.as_ref().map(|t| t.expose()),
            feed.zstd,
        );
        let first = standby.clone();
        let (url, token) = ("feed.standby_url", "feed.standby_token");
        let standby = match on_a_thread(halt, move || connect(first, max_keys, None)) {
            Ok(None) => return Ok(None),
            Ok(Some(Ok(feed))) => feed,
            Ok(Some(Err(e @ FeedError::Failed(_)))) => {
                log.event(
                    Record::new(Level::Warn, "source_failed")
                        .word("source", "standby")
                        .word("failure", feed_failure(&e))
                        .word("then", "followed with the baseline's abilities"),
                );
                let mut stated = standby;
                stated.abilities = Some(baseline(max_keys));
                connect(stated, None, None).map_err(|e| feed_fatal(&e, url, token))?
            }
            Ok(Some(Err(e))) => return Err(feed_fatal(&e, url, token)),
            Err(Missed::Fatal(fatal)) => return Err(fatal),
            Err(Missed::Again(failure)) => return Err(Fatal::Source { key: url, failure }),
        };
        log.event(feed_record("standby", &standby.abilities()));
        feeds.push(Box::new(standby));
    }
    Ok(Some(Sources {
        feeds,
        reader,
        watch: Some(watch),
    }))
}

/// The baseline's abilities, with at most `max_keys` keys where set.
fn baseline(max_keys: Option<u32>) -> Abilities {
    let mut a = Abilities::baseline();
    if let Some(n) = max_keys {
        a.max_keys = n;
    }
    a
}

/// What a feed can do, as the log says it.
fn feed_record(source: &'static str, a: &Abilities) -> Record {
    Record::new(Level::Info, "source")
        .word("source", source)
        .object("abilities")
        .bool("transactions", a.transactions)
        .bool("block_meta", a.block_meta)
        .bool("slot_parents", a.slot_parents)
        .bool("gap_notice", a.gap_notice)
        .bool("dead_slots", a.dead_slots)
        .bool("write_order", a.write_order)
        .u64("max_keys", u64::from(a.max_keys))
        .u64("max_owner_filters", u64::from(a.max_owner_filters))
        .end()
}

/// The feed of `settings`, its abilities asked of its endpoint unless
/// stated, its keys capped at `max_keys` where set, and whether it
/// streams transactions as `transactions` says where set
/// (`feed.transactions`: an endpoint that answers no version says
/// nothing of it, and the setting states it).
fn connect(
    settings: dad_source_yellowstone::Settings,
    max_keys: Option<u32>,
    transactions: Option<bool>,
) -> Result<Yellowstone, FeedError> {
    let feed = Yellowstone::connect(settings.clone())?;
    if max_keys.is_none() && transactions.is_none() {
        return Ok(feed);
    }
    let abilities = with_stated(feed.abilities(), max_keys, transactions);
    Yellowstone::connect(dad_source_yellowstone::Settings {
        abilities: Some(abilities),
        ..settings
    })
}

/// What an endpoint said of itself, with what the settings state for it:
/// `max_keys` and `transactions`, each where set.
fn with_stated(
    mut said: Abilities,
    max_keys: Option<u32>,
    transactions: Option<bool>,
) -> Abilities {
    if let Some(most) = max_keys {
        said.max_keys = most;
    }
    if let Some(streams) = transactions {
        said.transactions = streams;
    }
    said
}

/// `once` until it gives a source or a fatal setting, each failure logged
/// and waited for, [`FIRST_WAIT`] doubling to [`MOST_WAIT`]; `None` where
/// halted first.
fn again<T>(
    source: &'static str,
    halt: &Halt,
    log: &Log,
    mut once: impl FnMut() -> Result<Option<T>, Missed>,
) -> Result<Option<T>, Fatal> {
    let mut wait = FIRST_WAIT;
    for attempt in 1u64.. {
        let failure = match once() {
            Ok(found) => return Ok(found),
            Err(Missed::Fatal(fatal)) => return Err(fatal),
            Err(Missed::Again(failure)) => failure,
        };
        log.event(
            Record::new(Level::Warn, "source_failed")
                .word("source", source)
                .u64("attempt", attempt)
                .word("failure", failure)
                .u64(
                    "again_in_ms",
                    u64::try_from(wait.as_millis()).unwrap_or(u64::MAX),
                ),
        );
        if halt.sleep(wait) {
            return Ok(None);
        }
        wait = (wait * 2).min(MOST_WAIT);
    }
    Ok(None)
}

/// `f` on a thread of its own, its end waited for until halted: a source
/// that connects with a runtime of its own, which a thread of the
/// service's runtime may not run, and which a halt does not wait for.
fn on_a_thread<T: Send + 'static>(
    halt: &Halt,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<Option<T>, Missed> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("dad-connect".to_string())
        .spawn(move || {
            let _ = tx.send(f());
        })
        .map_err(|e| Missed::Fatal(Fatal::Thread(e.to_string())))?;
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(value) => return Ok(Some(value)),
            Err(RecvTimeoutError::Timeout) if halt.is_halted() => return Ok(None),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                return Err(Missed::Fatal(Fatal::Thread(
                    "the thread that connects a feed ended in a panic".to_string(),
                )))
            }
        }
    }
}

/// **A reader whose readings run on a runtime**: each is a task of the
/// runtime of `rt`, and what its caller awaits is the task's end. See
/// [the module](self).
pub struct OnRuntime<R> {
    reader: Arc<R>,
    rt: Handle,
}

impl<R: Reader + 'static> OnRuntime<R> {
    pub fn new(reader: R, rt: Handle) -> OnRuntime<R> {
        OnRuntime {
            reader: Arc::new(reader),
            rt,
        }
    }

    /// `f`'s reading, as a task of the runtime.
    fn spawn<T, F>(&self, f: impl FnOnce(Arc<R>) -> F) -> Reading<'static, T>
    where
        T: Send + 'static,
        F: Future<Output = Result<T, ReadError>> + Send + 'static,
    {
        Box::pin(Task(self.rt.spawn(f(self.reader.clone()))))
    }
}

/// A reading spawned on the runtime: its task's end; dropped, the task is
/// aborted.
struct Task<T>(JoinHandle<Result<T, ReadError>>);

impl<T> Future for Task<T> {
    type Output = Result<T, ReadError>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        match Pin::new(&mut self.0).poll(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Ok(read)) => Poll::Ready(read),
            Poll::Ready(Err(e)) if e.is_panic() => {
                Poll::Ready(Err(ReadError::Failed("the reading panicked".to_string())))
            }
            Poll::Ready(Err(_)) => Poll::Ready(Err(ReadError::Failed(
                "the service stopped before the reading ended".to_string(),
            ))),
        }
    }
}

impl<T> Drop for Task<T> {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl<R: Reader + 'static> Reader for OnRuntime<R> {
    fn abilities(&self) -> Abilities {
        self.reader.abilities()
    }

    fn accounts<'a>(&'a self, keys: &'a [Address], lane: Lane) -> Reading<'a, Vec<Read>> {
        let keys = keys.to_vec();
        self.spawn(move |r| async move { r.accounts(&keys, lane).await })
    }

    fn heads<'a>(&'a self, keys: &'a [Address], most: usize) -> Reading<'a, Vec<Head>> {
        let keys = keys.to_vec();
        self.spawn(move |r| async move { r.heads(&keys, most).await })
    }

    fn block_writes<'a>(&'a self, slot: u64) -> Reading<'a, Option<Vec<Address>>> {
        self.spawn(move |r| async move { r.block_writes(slot).await })
    }

    fn scan<'a>(&'a self, f: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
        let f = f.clone();
        self.spawn(move |r| async move { r.scan(&f).await })
    }

    fn pools_of<'a>(&'a self, mint: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
        let mint = *mint;
        self.spawn(move |r| async move { r.pools_of(&mint).await })
    }

    fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
        self.spawn(move |r| async move { r.blockhash().await })
    }

    fn priority_fees<'a>(&'a self, accounts: &'a [Address]) -> Reading<'a, Vec<u64>> {
        let accounts = accounts.to_vec();
        self.spawn(move |r| async move { r.priority_fees(&accounts).await })
    }

    fn block_prices<'a>(&'a self, blocks: u32) -> Reading<'a, Vec<u64>> {
        self.spawn(move |r| async move { r.block_prices(blocks).await })
    }

    fn simulate<'a>(&'a self, transaction: &'a [u8]) -> Reading<'a, Simulated> {
        let transaction = transaction.to_vec();
        self.spawn(move |r| async move { r.simulate(&transaction).await })
    }

    fn tally(&self) -> Option<dad_source::Tally> {
        self.reader.tally()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    use std::io::{Read as _, Write as _};
    use std::net::TcpListener;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Condvar, Mutex};
    use std::task::Wake;

    /// **A provider's pool row may name a module by any of its
    /// spellings**: its name, its label and its aliases each lead to its
    /// number, and nothing else does.
    #[test]
    fn a_pool_row_may_name_a_module_by_any_of_its_spellings() {
        let module = Module::new(&dad_testkit::KIT_CURVE);
        let id = module.venue().info().id;
        assert_eq!(
            market_venues(&[module]),
            vec![("KitCurve", id), ("Kit Curve", id), ("kit-curve", id)]
        );
        assert!(market_venues(&[]).is_empty());
    }

    /// **What the settings state of a feed wins over what its endpoint
    /// said**, each where set and nothing else: an endpoint that answered
    /// no version (the baseline) streams transactions where
    /// `feed.transactions` says so, and one that says it does streams
    /// none where the setting says so.
    #[test]
    fn the_settings_state_a_feeds_keys_and_transactions_where_set() {
        let said = Abilities::baseline();
        assert_eq!(with_stated(said.clone(), None, None), said);
        let streams = with_stated(said.clone(), None, Some(true));
        assert!(streams.transactions);
        assert_eq!(
            Abilities {
                transactions: false,
                ..streams.clone()
            },
            said
        );
        assert!(!with_stated(streams.clone(), None, Some(false)).transactions);
        assert!(with_stated(streams, Some(7), None).transactions);
        let capped = with_stated(said, Some(7), None);
        assert_eq!((capped.max_keys, capped.transactions), (7, false));
    }

    #[test]
    fn a_token_is_the_last_segment_of_the_path_before_the_query() {
        assert_eq!(with_token("https://n.example", "k"), "https://n.example/k");
        assert_eq!(with_token("https://n.example/", "k"), "https://n.example/k");
        assert_eq!(
            with_token("https://n.example/rpc", "k"),
            "https://n.example/rpc/k"
        );
        assert_eq!(
            with_token("https://n.example/rpc?x=1", "k"),
            "https://n.example/rpc/k?x=1"
        );
    }

    #[test]
    fn a_kind_not_linked_or_a_token_out_of_the_path_stops_the_start_named() {
        let read = |env: &[(&str, &str)]| {
            Settings::read("", env.iter().map(|(k, v)| (*k, *v))).expect("settings")
        };
        assert!(check(&Settings::default()).is_ok());
        let kind = read(&[("DAD_ROUTER_FEED_KIND", "websocket")]);
        assert!(matches!(
            check(&kind),
            Err(Fatal::Setting {
                key: "feed.kind",
                ..
            })
        ));
        for place in ["header", "query"] {
            let s = read(&[
                ("DAD_ROUTER_RPC_TOKEN", "tokentokentoken"),
                ("DAD_ROUTER_RPC_TOKEN_IN", place),
            ]);
            assert!(matches!(
                check(&s),
                Err(Fatal::Setting {
                    key: "rpc.token_in",
                    ..
                })
            ));
            let s = read(&[("DAD_ROUTER_RPC_TOKEN_IN", place)]);
            assert!(check(&s).is_ok(), "no token, nothing to put");
        }
        let s = read(&[
            ("DAD_ROUTER_RPC_URL", "http://127.0.0.1:1/rpc"),
            ("DAD_ROUTER_RPC_TOKEN", "tokentokentoken"),
            ("DAD_ROUTER_RPC_CALLS_PER_SECOND", "7"),
            ("DAD_ROUTER_RPC_FIRST_BYTE_MS", "300"),
            ("DAD_ROUTER_RPC_BODY_MS", "900"),
            ("DAD_ROUTER_RPC_MARKET_LOOKUP", "true"),
            ("DAD_ROUTER_RPC_BLOCKS", "true"),
            ("DAD_ROUTER_RPC_BLOCK_STATS", "true"),
        ]);
        let r = reader_settings(&s).expect("the reader's settings");
        assert_eq!(r.endpoint, "http://127.0.0.1:1/rpc/tokentokentoken");
        assert_eq!(r.per_second.get(), 7);
        assert_eq!(r.head_in, Duration::from_millis(300));
        assert_eq!(r.answer_in, Duration::from_millis(900));
        assert_eq!(r.market_lookup, Some(true));
        assert_eq!(r.blocks, Some(true));
        assert_eq!(r.block_stats, Some(true));
    }

    /// A JSON-RPC endpoint that answers every call with `[null]` at slot
    /// 7, the id it was asked with.
    pub(crate) fn node() -> std::net::SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let at = listener.local_addr().expect("its address");
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                std::thread::spawn(move || {
                    let mut got = Vec::new();
                    let mut buf = [0u8; 4096];
                    loop {
                        let Ok(n) = stream.read(&mut buf) else { return };
                        if n == 0 {
                            return;
                        }
                        got.extend_from_slice(&buf[..n]);
                        let text = String::from_utf8_lossy(&got).to_string();
                        let Some(head) = text.find("\r\n\r\n") else {
                            continue;
                        };
                        let length: usize = text[..head]
                            .lines()
                            .find_map(|l| {
                                l.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|v| v.trim().parse().unwrap_or(0))
                            })
                            .unwrap_or(0);
                        if got.len() < head + 4 + length {
                            continue;
                        }
                        let body = &text[head + 4..head + 4 + length];
                        let id: String = body
                            .split("\"id\":")
                            .nth(1)
                            .unwrap_or("0")
                            .chars()
                            .take_while(char::is_ascii_digit)
                            .collect();
                        let answer = format!(
                            "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"result\":{{\"context\":{{\"slot\":7}},\"value\":[null]}}}}"
                        );
                        let head = format!(
                            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
                            answer.len()
                        );
                        let _ = stream.write_all(head.as_bytes());
                        let _ = stream.write_all(answer.as_bytes());
                        got.clear();
                    }
                });
            }
        });
        at
    }

    /// A Yellowstone endpoint on loopback: `GetVersion` answered with
    /// `status` (the code and the message), by default the code of a
    /// method it does not have; a subscription answered and held, nothing
    /// streamed.
    pub(crate) fn grpc(status: Option<(&'static str, &'static str)>) -> u16 {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let port = listener.local_addr().expect("its address").port();
        listener.set_nonblocking(true).expect("non-blocking");
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("a runtime");
            rt.block_on(async move {
                let listener = tokio::net::TcpListener::from_std(listener).expect("a listener");
                loop {
                    let Ok((socket, _)) = listener.accept().await else {
                        return;
                    };
                    tokio::spawn(async move {
                        let Ok(mut connection) = h2::server::handshake(socket).await else {
                            return;
                        };
                        let mut held = Vec::new();
                        while let Some(Ok((request, mut respond))) = connection.accept().await {
                            let version = request.uri().path().ends_with("/GetVersion");
                            let mut answer = http::Response::builder()
                                .status(200)
                                .header("content-type", "application/grpc");
                            if version {
                                let (code, message) = status.unwrap_or(("12", ""));
                                answer = answer
                                    .header("grpc-status", code)
                                    .header("grpc-message", message);
                            }
                            let answer = answer.body(()).expect("an answer");
                            match respond.send_response(answer, version) {
                                Ok(stream) => held.push((stream, request.into_body())),
                                Err(_) => return,
                            }
                        }
                    });
                }
            });
        });
        port
    }

    /// Every failure is logged as a word of [`FAILURES`]: the feed's own
    /// failures by their leading words, a provider's message, whatever it
    /// says, as its kind alone.
    #[test]
    fn a_failure_is_a_word_of_a_closed_set_never_the_providers_text() {
        let other = "use grpc-eu-7.provider-internal.example";
        let cases = [
            (
                FeedError::Setting(format!("the endpoint refuses the token: {other}")),
                "token_refused",
            ),
            (
                FeedError::Setting("the token is not a header's text".into()),
                "token_refused",
            ),
            (
                FeedError::Setting("the endpoint is not http:// or https://".into()),
                "address",
            ),
            (
                FeedError::Failed("the endpoint cannot be reached: refused".into()),
                "unreached",
            ),
            (
                FeedError::Failed("node.example: not a name TLS can check".into()),
                "tls_name",
            ),
            (
                FeedError::Failed(format!("TLS: certificate not valid for name {other}")),
                "tls",
            ),
            (
                FeedError::Failed("HTTP/2: connection reset".into()),
                "http2",
            ),
            (
                FeedError::Failed("no answer within 10s".into()),
                "no_answer",
            ),
            (FeedError::Failed(other.to_string()), "failed"),
            (FeedError::Setting(other.to_string()), "address"),
            (FeedError::Refused(other.to_string()), "refused"),
        ];
        for (e, word) in &cases {
            assert_eq!(feed_failure(e), *word, "{e}");
            assert!(FAILURES.contains(word));
        }
        for word in ReadError::WORDS {
            assert!(FAILURES.contains(&word), "{word}");
        }
        let fatal = feed_fatal(&cases[0].0, "feed.url", "feed.token");
        assert!(matches!(
            fatal,
            Fatal::Source {
                key: "feed.token",
                failure: "token_refused"
            }
        ));
        assert!(!fatal.to_string().contains("provider-internal"), "{fatal}");
    }

    /// **The reader `build` hands the router runs on the service's
    /// runtime**: a reading from it, polled with no runtime, is answered.
    #[test]
    fn the_reader_build_gives_is_answered_with_no_runtime() {
        let (feed, at) = (grpc(None), node());
        let env = [
            ("DAD_ROUTER_FEED_URL", format!("http://127.0.0.1:{feed}")),
            ("DAD_ROUTER_RPC_URL", format!("http://{at}")),
            ("DAD_ROUTER_RPC_CALLS_PER_SECOND", "100".to_string()),
        ];
        let settings = Settings::read("", env).expect("settings");
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        let log = Log::start(&settings, Box::new(std::io::sink())).expect("the log");
        let sources = build(&settings, &rt, &Halt::new(), &log)
            .expect("built")
            .expect("not halted");
        assert_eq!(sources.feeds.len(), 1);
        let key = Address::new_from_array([7; 32]);
        let keys = [key];
        let read = outside(sources.reader.accounts(&keys, Lane::Background))
            .expect("answered within 10 s")
            .expect("read");
        assert_eq!(read[0].slot, 7);
        drop(sources);
        log.stop();
        drop(rt);
    }

    /// A waker that unparks a thread: what polls a future with no async
    /// runtime, as the router's workers do.
    struct Unpark(std::thread::Thread, AtomicBool);

    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.1.store(true, Ordering::Release);
            self.0.unpark();
        }
    }

    /// Polls `f` on this thread, with no runtime, 10 s at most.
    fn outside<T>(f: Pin<Box<dyn Future<Output = T> + Send + '_>>) -> Option<T> {
        let mut f = f;
        let unpark = Arc::new(Unpark(std::thread::current(), AtomicBool::new(false)));
        let waker = std::task::Waker::from(unpark);
        let mut cx = Context::from_waker(&waker);
        let until = std::time::Instant::now() + Duration::from_secs(10);
        loop {
            if let Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return Some(v);
            }
            if std::time::Instant::now() >= until {
                return None;
            }
            std::thread::park_timeout(Duration::from_millis(100));
        }
    }

    fn reader(at: std::net::SocketAddr) -> JsonRpc {
        let mut s = dad_source_jsonrpc::Settings::new(format!("http://{at}"));
        s.abilities = Some(Abilities::baseline());
        JsonRpc::new(s).expect("the reader")
    }

    /// **The reader on the service's runtime**: a reading polled with no
    /// runtime, as the router's workers poll it, is answered.
    #[test]
    fn a_reading_awaited_with_no_runtime_runs_on_the_services_runtime() {
        let at = node();
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        let wrapped = OnRuntime::new(reader(at), rt.handle().clone());
        let key = Address::new_from_array([7; 32]);
        let keys = [key];
        let read = outside(wrapped.accounts(&keys, Lane::Background))
            .expect("answered within 10 s")
            .expect("read");
        assert_eq!(
            read,
            vec![Read {
                key,
                slot: 7,
                account: None
            }]
        );
        drop(rt);
    }

    /// **Every reading of the reader goes through**, the blocks' prices, the
    /// heads of accounts and a transaction's simulation among them, which a
    /// reader answers "not offered" unless it says otherwise: the wrapper
    /// asks the reader, never the default (red: the router on a solana.dad
    /// node read the recent fees, its node's `block_stats` on; or each
    /// venue's program whole; or no venue held out was ever proved again).
    #[test]
    fn what_a_reader_may_not_offer_is_the_readers() {
        struct Blocks;
        fn none<'a, T: Send + 'a>() -> Reading<'a, T> {
            Box::pin(async { Err(ReadError::NotOffered) })
        }
        impl Reader for Blocks {
            fn abilities(&self) -> Abilities {
                Abilities {
                    block_stats: true,
                    ..Abilities::baseline()
                }
            }
            fn accounts<'a>(&'a self, _: &'a [Address], _: Lane) -> Reading<'a, Vec<Read>> {
                none()
            }
            fn block_writes<'a>(&'a self, _: u64) -> Reading<'a, Option<Vec<Address>>> {
                none()
            }
            fn scan<'a>(&'a self, _: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
                none()
            }
            fn pools_of<'a>(&'a self, _: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
                none()
            }
            fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
                none()
            }
            fn priority_fees<'a>(&'a self, _: &'a [Address]) -> Reading<'a, Vec<u64>> {
                none()
            }
            fn block_prices<'a>(&'a self, blocks: u32) -> Reading<'a, Vec<u64>> {
                Box::pin(async move { Ok(vec![u64::from(blocks); 2]) })
            }
            fn heads<'a>(&'a self, keys: &'a [Address], most: usize) -> Reading<'a, Vec<Head>> {
                let head = Head {
                    read: Read {
                        key: keys[0],
                        slot: 7,
                        account: None,
                    },
                    len: Some(most),
                };
                Box::pin(async move { Ok(vec![head]) })
            }
            fn simulate<'a>(&'a self, transaction: &'a [u8]) -> Reading<'a, Simulated> {
                Box::pin(async move {
                    Ok(Simulated {
                        slot: 7,
                        units: Some(transaction.len() as u64),
                        ..Simulated::default()
                    })
                })
            }
            fn tally(&self) -> Option<dad_source::Tally> {
                Some(dad_source::Tally {
                    split: 3,
                    ..dad_source::Tally::default()
                })
            }
        }
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        let wrapped = OnRuntime::new(Blocks, rt.handle().clone());
        assert!(wrapped.abilities().block_stats);
        let read = outside(wrapped.block_prices(150)).expect("answered within 10 s");
        assert_eq!(read, Ok(vec![150, 150]));
        let keys = [Address::new_from_array([7; 32])];
        let heads = outside(wrapped.heads(&keys, 45)).expect("answered within 10 s");
        let [head] = heads.as_deref().expect("offered") else {
            panic!("{heads:?}");
        };
        assert_eq!((head.read.key, head.len), (keys[0], Some(45)));
        let ran = outside(wrapped.simulate(&[1; 9])).expect("answered within 10 s");
        assert_eq!(ran.map(|s| (s.slot, s.units)), Ok((7, Some(9))));
        assert_eq!(wrapped.tally().map(|t| t.split), Some(3));
        drop(rt);
    }

    /// The same reader, unwrapped, polled with no runtime: it panics, as
    /// it needs a runtime's sockets and timers.
    #[test]
    fn the_same_reading_unwrapped_cannot_run_with_no_runtime() {
        let at = node();
        let bare = reader(at);
        let key = Address::new_from_array([7; 32]);
        let keys = [key];
        let polled = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            outside(bare.accounts(&keys, Lane::Background))
        }));
        assert!(polled.is_err());
    }

    /// A reading dropped before its answer aborts its task.
    #[test]
    fn a_reading_dropped_aborts_its_task() {
        struct Never(Arc<(Mutex<bool>, Condvar)>);
        impl Drop for Never {
            fn drop(&mut self) {
                *self.0 .0.lock().expect("lock") = true;
                self.0 .1.notify_all();
            }
        }
        struct Slow(Arc<(Mutex<bool>, Condvar)>);
        fn pending<'a, T: Send + 'a>(flag: Arc<(Mutex<bool>, Condvar)>) -> Reading<'a, T> {
            Box::pin(async move {
                let _never = Never(flag);
                std::future::pending::<()>().await;
                Err(ReadError::NotOffered)
            })
        }
        impl Reader for Slow {
            fn abilities(&self) -> Abilities {
                Abilities::baseline()
            }
            fn accounts<'a>(&'a self, _: &'a [Address], _: Lane) -> Reading<'a, Vec<Read>> {
                pending(self.0.clone())
            }
            fn block_writes<'a>(&'a self, _: u64) -> Reading<'a, Option<Vec<Address>>> {
                pending(self.0.clone())
            }
            fn scan<'a>(&'a self, _: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
                pending(self.0.clone())
            }
            fn pools_of<'a>(&'a self, _: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
                pending(self.0.clone())
            }
            fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
                pending(self.0.clone())
            }
            fn priority_fees<'a>(&'a self, _: &'a [Address]) -> Reading<'a, Vec<u64>> {
                pending(self.0.clone())
            }
        }
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .expect("a runtime");
        let dropped = Arc::new((Mutex::new(false), Condvar::new()));
        let wrapped = OnRuntime::new(Slow(dropped.clone()), rt.handle().clone());
        let reading = wrapped.blockhash();
        std::thread::sleep(Duration::from_millis(50));
        assert!(!*dropped.0.lock().expect("lock"));
        drop(reading);
        let (held, _) = dropped
            .1
            .wait_timeout_while(
                dropped.0.lock().expect("lock"),
                Duration::from_secs(5),
                |d| !*d,
            )
            .expect("lock");
        assert!(*held, "the task was not aborted");
    }
}
