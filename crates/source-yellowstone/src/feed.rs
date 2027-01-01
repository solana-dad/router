//! **The feed**: one subscription to a Yellowstone endpoint, followed
//! session after session, on the thread that runs it.

use std::future::{poll_fn, Future};
use std::sync::{Arc, Mutex, PoisonError};
use std::task::Poll;
use std::time::{Duration, Instant};

use dad_source::{
    Abilities, Event, Feed, FeedError, GapCause, Heard, Pushed, SessionOpened, Sink, Stop, Took,
    Want, WantCell, Why, WriteOrder,
};
use dad_venue::Address;

use crate::net::{Connection, Endpoint, Next, Read, Status, Stream};
use crate::request::{self, Fit};
use crate::session::{news, Backoff, Clocks, Slots, Timing};
use crate::update::{AccountUpdate, Update};
use crate::version::{self, GET_VERSION};

/// The subscription's method.
pub const SUBSCRIBE: &str = "/geyser.Geyser/Subscribe";

/// How often a session looks whether it is told to stop.
const STOP_LOOK: Duration = Duration::from_millis(50);

/// The warning while keys asked for are left out of the subscription.
pub const KEYS_LEFT_OUT: &str = "keys_left_out";
/// The warning once the provider refused the subscription and it was
/// halved.
pub const SUBSCRIPTION_NARROWED: &str = "subscription_narrowed";
/// The red while it refuses the halved one too: the feed asks again after
/// each wait, and the red lasts until a session holds.
pub const FEED_REFUSED: &str = "feed_refused";

/// Where the feed reads from and how.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    /// `http://host:port` or `https://host[:port]`.
    pub endpoint: String,
    /// Sent as `x-token` where given.
    pub token: Option<String>,
    /// What the provider can do, said by a setting: the endpoint's
    /// version is then not asked.
    pub abilities: Option<Abilities>,
    pub timing: Timing,
    /// The subscription's messages are asked for compressed with zstd. Off
    /// by default.
    pub zstd: bool,
}

impl Settings {
    /// `endpoint`, with no token, its abilities asked, at the router's
    /// times.
    pub fn new(endpoint: impl Into<String>) -> Settings {
        Settings {
            endpoint: endpoint.into(),
            token: None,
            abilities: None,
            timing: Timing::default(),
            zstd: false,
        }
    }
}

/// **What the fit of the subscription and the sessions came to**, for
/// the router's gauges, warnings and the reads it makes instead.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Report {
    /// Sessions opened.
    pub sessions: u64,
    /// The keys and owner filters the last subscription asked for.
    pub keys: usize,
    pub owner_filters: usize,
    /// The keys asked for and left out, over the provider's limit:
    /// nothing streams them.
    pub left_out: Vec<Address>,
    /// The owner filters were over the limit and merged.
    pub merged: bool,
    /// The provider refused the subscription, and it was halved.
    pub narrowed: bool,
    /// It refused the halved one too before a session held on it: the
    /// feed asks again after each wait, and a session that holds clears it.
    pub refused: bool,
    /// The provider's words, the last time it refused, while `refused`.
    pub refused_why: Option<String>,
    /// Accounts over the message limit: never subscribed by key again,
    /// read from the node.
    pub too_large: Vec<Address>,
    /// Frames of a kind the feed reads that did not read: each ended its
    /// session.
    pub unreadable: u64,
    /// What did not read, the last time.
    pub last_unreadable: Option<&'static str>,
}

impl Report {
    /// The words of the warnings and the red it says.
    pub fn warnings(&self) -> Vec<&'static str> {
        let mut out = Vec::new();
        if !self.left_out.is_empty() {
            out.push(KEYS_LEFT_OUT);
        }
        if self.narrowed {
            out.push(SUBSCRIPTION_NARROWED);
        }
        if self.refused {
            out.push(FEED_REFUSED);
        }
        out
    }
}

/// A look at a feed's [`Report`], kept by whoever started it.
#[derive(Debug, Clone)]
pub struct Watch(Arc<Mutex<Report>>);

impl Watch {
    pub fn report(&self) -> Report {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// **Any Yellowstone gRPC endpoint as a feed.**
#[derive(Debug)]
pub struct Yellowstone {
    endpoint: Endpoint,
    token: Option<String>,
    abilities: Abilities,
    timing: Timing,
    zstd: bool,
    report: Arc<Mutex<Report>>,
}

impl Yellowstone {
    /// The feed of `settings`, its abilities asked of the endpoint
    /// (`GetVersion`) unless a setting says them. Called from a thread
    /// that runs no async runtime: it runs one of its own for the call.
    ///
    /// An address that does not read and a token the endpoint refuses
    /// are [`FeedError::Setting`]; an endpoint that cannot be reached is
    /// [`FeedError::Failed`]; one that answers no version has the
    /// baseline.
    pub fn connect(settings: Settings) -> Result<Yellowstone, FeedError> {
        let endpoint = Endpoint::parse(&settings.endpoint).map_err(FeedError::Setting)?;
        let abilities = match settings.abilities {
            Some(a) => a,
            None => ask(&endpoint, settings.token.as_deref(), &settings.timing)?,
        };
        Ok(Yellowstone {
            endpoint,
            token: settings.token,
            abilities,
            timing: settings.timing,
            zstd: settings.zstd,
            report: Arc::default(),
        })
    }

    /// A look at its report, to keep before it runs.
    pub fn watch(&self) -> Watch {
        Watch(self.report.clone())
    }
}

/// The abilities the endpoint's version says.
fn ask(endpoint: &Endpoint, token: Option<&str>, t: &Timing) -> Result<Abilities, FeedError> {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(|e| FeedError::Failed(format!("a runtime: {e}")))?;
    rt.block_on(async {
        let mut c = Connection::open(endpoint, token, t.connect, t.keepalive, t.keepalive_timeout)
            .await
            .map_err(|e| match token {
                Some(_) if e.starts_with("the token") => FeedError::Setting(e),
                _ => FeedError::Failed(e),
            })?;
        match c.unary(GET_VERSION, &[], t.subscribe).await {
            Ok(answer) => Ok(version::text(&answer)
                .ok()
                .and_then(|text| version::abilities(&text))
                .unwrap_or_default()),
            Err(s) if s.code == 16 => Err(FeedError::Setting(format!(
                "the endpoint refuses the token: {}",
                s.message
            ))),
            // Unavailable, or no answer in time: not a version refused.
            Err(s) if s.code == 14 || s.code == 4 => Err(FeedError::Failed(s.message)),
            Err(_) => Ok(Abilities::baseline()),
        }
    })
}

impl Feed for Yellowstone {
    fn abilities(&self) -> Abilities {
        self.abilities.clone()
    }

    fn run(
        self: Box<Self>,
        want: Arc<WantCell>,
        sink: Box<dyn Sink>,
        stop: Stop,
    ) -> Result<(), FeedError> {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .map_err(|e| FeedError::Failed(format!("a runtime: {e}")))?;
        let me = *self;
        let driver = Driver {
            keys_most: me.abilities.max_keys,
            owners_most: me.abilities.max_owner_filters,
            backoff: Backoff::new(me.timing),
            endpoint: me.endpoint,
            token: me.token,
            abilities: me.abilities,
            timing: me.timing,
            zstd: me.zstd,
            report: me.report,
            want,
            sink,
            stop,
            slots: Slots::new(),
            session: 0,
            ping: 0,
            awaited: None,
            first_asked: 0,
            narrowed: false,
            refused: false,
            too_large: Vec::new(),
        };
        rt.block_on(driver.run())
    }
}

/// How a session ended.
enum End {
    /// Try again, after the backoff.
    Again,
    Stopped,
    Fatal(FeedError),
}

/// Why pushing stopped.
enum Halt {
    Stopped,
    /// The router took nothing for too long; the slot of the event lost.
    Cut(Option<u64>),
}

/// What woke a session.
enum Woke {
    Dead,
    Stream(Next),
    Tick,
}

/// What a session that was opened ended with.
struct Ending {
    why: Why,
    cause: GapCause,
    lost_low: Option<u64>,
    fatal: Option<FeedError>,
}

impl Ending {
    fn of(why: Why) -> Ending {
        Ending {
            why,
            cause: GapCause::Detached,
            lost_low: None,
            fatal: None,
        }
    }
}

/// The lowest slot whose writes the router lacks if it never takes `e`:
/// an event's own slot; a gap's first slot, as the gap is the router's
/// only word of it.
fn slot_of(e: &Event) -> Option<u64> {
    match e {
        Event::Account(w) => Some(w.slot),
        Event::Transaction(tx) => Some(tx.slot),
        Event::Slot(s) => Some(s.slot),
        Event::Block(b) => Some(b.slot),
        Event::Gap(g) => Some(g.last.saturating_add(1)),
        Event::Opened(_) | Event::Closed(_) => None,
    }
}

fn low(a: Option<u64>, b: Option<u64>) -> Option<u64> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

struct Driver {
    endpoint: Endpoint,
    token: Option<String>,
    abilities: Abilities,
    timing: Timing,
    zstd: bool,
    report: Arc<Mutex<Report>>,
    want: Arc<WantCell>,
    sink: Box<dyn Sink>,
    stop: Stop,
    slots: Slots,
    backoff: Backoff,
    session: u16,
    ping: i32,
    /// The number of the subscription last sent on this session, while
    /// no update named its filter of accounts by key: the first that
    /// does says the provider applied it.
    awaited: Option<u64>,
    /// The number of the subscription the session opened with.
    first_asked: u64,
    keys_most: u32,
    owners_most: u32,
    narrowed: bool,
    /// Refused narrowed too, and no session held since.
    refused: bool,
    too_large: Vec<Address>,
}

impl Driver {
    fn report(&self, f: impl FnOnce(&mut Report)) {
        f(&mut self.report.lock().unwrap_or_else(PoisonError::into_inner));
    }

    async fn run(mut self) -> Result<(), FeedError> {
        loop {
            if self.stop.is_stopped() {
                return Ok(());
            }
            match self.session().await {
                End::Again => {}
                End::Stopped => return Ok(()),
                End::Fatal(e) => return Err(e),
            }
            let wait = self.backoff.wait();
            if self.sleep(wait).await {
                return Ok(());
            }
        }
    }

    /// Sleeps `d`, or less if told to stop meanwhile; whether it was.
    async fn sleep(&self, d: Duration) -> bool {
        let until = Instant::now() + d;
        loop {
            if self.stop.is_stopped() {
                return true;
            }
            let now = Instant::now();
            if now >= until {
                return false;
            }
            tokio::time::sleep((until - now).min(STOP_LOOK)).await;
        }
    }

    /// The subscription of `want`, numbered `version`, fitted, as its
    /// request; the report says the fit, and the want's cell the keys it
    /// asks by address, not answered yet: the answer is the first update
    /// that names the filter of this number.
    fn fit(&mut self, want: &Want, version: u64) -> (Fit, Vec<u8>) {
        let fit = request::fit(want, self.keys_most, self.owners_most, &self.too_large);
        let bytes = request::subscribe(
            &fit,
            version,
            self.owners_most,
            self.abilities.transactions,
            self.abilities.block_meta,
        );
        self.report(|r| {
            r.keys = fit.keys.len();
            r.owner_filters = fit.owner_filters(self.owners_most);
            r.left_out.clone_from(&fit.left_out);
            r.merged = fit.merged;
        });
        self.want
            .take(Took::new(version, fit.keys.clone(), Heard::Sent));
        self.awaited = Some(version);
        (fit, bytes)
    }

    /// What a stream's status means: why the session ended, and whether
    /// the feed can go on ([`verdict`]). A refusal halves the subscription;
    /// a refusal of the halved one, before a session held on it, is red
    /// `feed_refused` and asked again as it is after each wait, until a
    /// session holds. Only settings that cannot work stop the feed.
    fn status(&mut self, s: &Status, keys: usize) -> (Why, Option<FeedError>) {
        match verdict(s, self.narrowed) {
            Verdict::Again(why) => (why, None),
            Verdict::Narrow => {
                self.narrowed = true;
                self.keys_most = u32::try_from(keys / 2).unwrap_or(u32::MAX);
                self.owners_most = (self.owners_most / 2).max(1);
                self.report(|r| r.narrowed = true);
                (Why::Refused, None)
            }
            Verdict::StillRefused => {
                self.refused = true;
                let why = s.message.clone();
                self.report(|r| {
                    r.refused = true;
                    r.refused_why = Some(why);
                });
                (Why::Refused, None)
            }
            Verdict::Fatal(e) => (Why::Refused, Some(e)),
        }
    }

    async fn session(&mut self) -> End {
        let t = self.timing;
        let Ok(mut conn) = Connection::open(
            &self.endpoint,
            self.token.as_deref(),
            t.connect,
            t.keepalive,
            t.keepalive_timeout,
        )
        .await
        else {
            return End::Again;
        };
        let (version, want) = self.want.get();
        let (fit, bytes) = self.fit(&want, version);
        let most = usize::try_from(self.abilities.max_message_bytes).unwrap_or(usize::MAX);
        let stream = match conn
            .stream(SUBSCRIBE, &bytes, t.subscribe, most, self.zstd)
            .await
        {
            Ok(s) => s,
            // Refused or failed before it opened: no session to close.
            Err(s) => {
                return match self.status(&s, fit.keys.len()) {
                    (_, Some(fatal)) => End::Fatal(fatal),
                    (_, None) => End::Again,
                };
            }
        };
        self.session = self.session.wrapping_add(1).max(1);
        self.report(|r| r.sessions += 1);
        self.slots.opened();
        let opened = Event::Opened(SessionOpened {
            session: self.session,
            replays_from: None,
        });
        let ending = match self.push(opened).await {
            Ok(()) => {
                self.follow(&mut conn, stream, version, fit.keys.len())
                    .await
            }
            Err(halt) => self.halted(halt, None),
        };
        drop(conn);
        self.close(ending).await
    }

    /// What a halt of pushing ends the session with.
    fn halted(&self, halt: Halt, rest: Option<u64>) -> Ending {
        match halt {
            Halt::Stopped => Ending::of(Why::Stopped),
            Halt::Cut(slot) => Ending {
                why: Why::Cut,
                cause: GapCause::Overflow,
                lost_low: low(slot, rest),
                fatal: None,
            },
        }
    }

    /// The end of a session that was opened: said at once, and the hole
    /// it leaves opened, to be closed by the next session's first slot.
    async fn close(&mut self, e: Ending) -> End {
        if e.why == Why::Stopped {
            // Said if the router takes it now, never waited for.
            let _ = self.sink.push(Event::Closed(Why::Stopped));
            return End::Stopped;
        }
        self.slots.closed(e.cause, e.lost_low);
        let mut closed = Event::Closed(e.why);
        loop {
            match self.sink.push(closed) {
                Pushed::Taken => break,
                Pushed::Full(back) => {
                    if self.sleep(Duration::from_millis(1)).await {
                        return End::Stopped;
                    }
                    closed = back;
                }
            }
        }
        match e.fatal {
            Some(f) => End::Fatal(f),
            None => End::Again,
        }
    }

    /// Pushes `e`, waiting while the router takes nothing, as long as the
    /// timing lets it.
    async fn push(&mut self, e: Event) -> Result<(), Halt> {
        self.give(e, false).await
    }

    /// Pushes `e`, an account as it was when the session began where
    /// `startup` ([`Driver::is_past`]): not taken, it lowers no hole.
    async fn give(&mut self, mut e: Event, startup: bool) -> Result<(), Halt> {
        let began = Instant::now();
        loop {
            let pushed = if startup {
                self.sink.push_startup(e)
            } else {
                self.sink.push(e)
            };
            match pushed {
                Pushed::Taken => return Ok(()),
                Pushed::Full(back) => {
                    if self.stop.is_stopped() {
                        return Err(Halt::Stopped);
                    }
                    if began.elapsed() >= self.timing.full {
                        return Err(Halt::Cut(slot_of(&back).filter(|_| !startup)));
                    }
                    e = back;
                    tokio::time::sleep(Duration::from_millis(1)).await;
                }
            }
        }
    }

    /// Pushes the hole an event at the tip of `slot` ends, then the event.
    async fn push_at_tip(&mut self, slot: u64, e: Event) -> Result<(), Halt> {
        if let Some(gap) = self.slots.tip(slot) {
            self.push(Event::Gap(gap)).await?;
        }
        self.push(e).await
    }

    fn next_ping(&mut self) -> Vec<u8> {
        self.ping = self.ping.wrapping_add(1).max(1);
        request::ping(self.ping)
    }

    /// One update, pushed as its events.
    async fn update(&mut self, u: Update, stream: &mut Stream) -> Result<(), Halt> {
        match u {
            Update::Slot(s) => {
                for gap in self.slots.slot(&s).into_iter().flatten() {
                    self.push(Event::Gap(gap)).await?;
                }
                if let Some(seen) = news(&s) {
                    self.push(Event::Slot(seen)).await?;
                }
                Ok(())
            }
            Update::Account(a) => {
                // An update made by the filter of the subscription last
                // sent: the provider applied it, and streams its keys
                // from this update on.
                if let Some(version) = self.awaited.filter(|sent| a.keys == Some(*sent)) {
                    self.awaited = None;
                    self.want.answered(version);
                }
                let past = self.is_past(&a);
                let mut w = a.write;
                if self.abilities.write_order && a.write_version != 0 {
                    w.order = WriteOrder::new(self.session, a.write_version).unwrap_or_default();
                }
                if let Some(gap) = self.slots.write(w.slot, a.startup) {
                    self.push(Event::Gap(gap)).await?;
                }
                self.give(Event::Account(w), past).await
            }
            Update::Transaction(tx) => {
                let slot = tx.slot;
                self.push_at_tip(slot, Event::Transaction(tx)).await
            }
            // A block's meta lags the tip: it ends no hole.
            Update::Block(b) => match b.height {
                Some(height) => {
                    self.push(Event::Block(dad_source::BlockSeen {
                        slot: b.slot,
                        height,
                        blockhash: b.blockhash,
                        unix_timestamp: b.unix_timestamp,
                    }))
                    .await
                }
                None => Ok(()),
            },
            Update::Ping | Update::Gap(_) => {
                // Answered at once, with an id: a server that hears no
                // client closes the stream.
                let ping = self.next_ping();
                let _ = stream.send(&ping);
                match u {
                    Update::Gap(gap) => self.push(Event::Gap(gap)).await,
                    _ => Ok(()),
                }
            }
            Update::Pong(_) | Update::Other => Ok(()),
        }
    }

    /// Whether losing `a` loses nothing the router would not read anyway:
    /// an account as it was when the session began, at a slot before those
    /// the session streams (what was written since is in the hole its first
    /// slot ends), or of a key added since, which the light profile reads
    /// from the node once the provider answered for it. The full profile
    /// adds none to an open session: one that did, and did not read it, would
    /// lose that write here with nothing said.
    fn is_past(&self, a: &AccountUpdate) -> bool {
        a.startup
            && (self.slots.before(a.write.slot) || a.keys.is_some_and(|n| n > self.first_asked))
    }

    /// Follows an opened session until it ends.
    async fn follow(
        &mut self,
        conn: &mut Connection,
        mut stream: Stream,
        mut asked: u64,
        mut keys: usize,
    ) -> Ending {
        self.first_asked = asked;
        let t = self.timing;
        let mut clocks = Clocks::new(t, Instant::now());
        let mut reads: Vec<Read> = Vec::new();
        let mut tick = Box::pin(tokio::time::sleep(Duration::ZERO));
        loop {
            let at = clocks.next().min(Instant::now() + STOP_LOOK);
            tick.as_mut().reset(tokio::time::Instant::from_std(at));
            let woke = poll_fn(|cx| {
                if conn.poll_dead(cx).is_ready() {
                    return Poll::Ready(Woke::Dead);
                }
                if let Poll::Ready(n) = stream.poll_next(cx, &mut reads) {
                    return Poll::Ready(Woke::Stream(n));
                }
                if tick.as_mut().poll(cx).is_ready() {
                    return Poll::Ready(Woke::Tick);
                }
                Poll::Pending
            })
            .await;
            let now = Instant::now();
            match woke {
                Woke::Dead => return Ending::of(Why::Broken),
                Woke::Stream(Next::Ended(s)) => {
                    let (why, fatal) = self.status(&s, keys);
                    return Ending {
                        fatal,
                        ..Ending::of(why)
                    };
                }
                Woke::Stream(Next::Data) => {
                    let mut pieces = reads.drain(..);
                    while let Some(piece) = pieces.next() {
                        let result = match piece {
                            Read::Update(u) => {
                                clocks.heard(now, matches!(u, Update::Slot(_)));
                                self.update(u, &mut stream).await
                            }
                            Read::Unreadable(e) => {
                                self.report(|r| {
                                    r.unreadable += 1;
                                    r.last_unreadable = Some(e.0);
                                });
                                return Ending::of(Why::Broken);
                            }
                            Read::Over(None) => {
                                // Not an account's: what it was is lost,
                                // and the session with it.
                                self.report(|r| {
                                    r.unreadable += 1;
                                    r.last_unreadable =
                                        Some("a message over the limit, of no account");
                                });
                                return Ending::of(Why::Broken);
                            }
                            Read::Over(Some(key)) => {
                                clocks.heard(now, false);
                                if !self.too_large.contains(&key) {
                                    self.too_large.push(key);
                                    self.report(|r| r.too_large.push(key));
                                    // Not asked by key again: the want is
                                    // asked again without it.
                                    clocks.changed(now);
                                }
                                Ok(())
                            }
                        };
                        if let Err(halt) = result {
                            // What the router did not take is lost, from the
                            // lowest slot of it.
                            let rest = pieces
                                .filter_map(|p| match p {
                                    Read::Update(Update::Account(a)) => {
                                        (!self.is_past(&a)).then_some(a.write.slot)
                                    }
                                    Read::Update(Update::Transaction(tx)) => Some(tx.slot),
                                    _ => None,
                                })
                                .min();
                            return self.halted(halt, rest);
                        }
                    }
                }
                Woke::Tick => {}
            }
            if self.stop.is_stopped() {
                return Ending::of(Why::Stopped);
            }
            let due = clocks.due(now);
            if due.silent {
                return Ending::of(Why::Silent);
            }
            if due.ping {
                let ping = self.next_ping();
                if stream.send(&ping).is_err() {
                    return Ending::of(Why::Broken);
                }
                clocks.pinged(now);
            }
            if self.want.version() != asked {
                clocks.changed(now);
            }
            if due.resubscribe {
                let (version, want) = self.want.get();
                let (fit, bytes) = self.fit(&want, version);
                if stream.send(&bytes).is_err() {
                    return Ending::of(Why::Broken);
                }
                asked = version;
                keys = fit.keys.len();
                clocks.asked();
            }
            if clocks.kept() {
                // A session that held: the next wait is the first, and a
                // refusal after it is of a request that was taken, to be
                // halved again rather than the end.
                self.backoff.kept();
                self.narrowed = false;
                if self.refused {
                    self.refused = false;
                    self.report(|r| {
                        r.refused = false;
                        r.refused_why = None;
                    });
                }
            }
        }
    }
}

/// Words a provider closes a stream with when its reader drains too
/// slowly, read case-blind: "client too slow: N updates dropped from send
/// queue" and "... over this plan's byte budget", "lagged", "slow
/// consumer". Such a close comes with
/// `RESOURCE_EXHAUSTED`, the code of a subscription refused, but it
/// refuses nothing that was asked: the same subscription is taken again
/// at the next session.
const SLOW_WORDS: [&str; 3] = ["too slow", "lagged", "slow consumer"];

/// What a stream's status asks of the feed.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    /// The session ended as said: the same subscription is asked again
    /// after the wait.
    Again(Why),
    /// What was asked was refused: halved, and asked again.
    Narrow,
    /// The halved one was refused too: asked again as it is, after the
    /// wait, red `feed_refused` meanwhile.
    StillRefused,
    /// Settings that cannot work: the feed stops.
    Fatal(FeedError),
}

/// The verdict of a stream's status `s`, the subscription narrowed or
/// not since a session last held.
fn verdict(s: &Status, narrowed: bool) -> Verdict {
    match s.code {
        0 => Verdict::Again(Why::Ended),
        16 => Verdict::Fatal(FeedError::Setting(format!(
            "the endpoint refuses the token: {}",
            s.message
        ))),
        12 => Verdict::Fatal(FeedError::Failed(format!(
            "the endpoint has no subscription: {}",
            s.message
        ))),
        // Invalid argument, permission denied, resource exhausted,
        // failed precondition, out of range: what was asked, unless the
        // provider says its reader was too slow.
        3 | 7 | 8 | 9 | 11 => {
            let words = s.message.to_ascii_lowercase();
            if SLOW_WORDS.iter().any(|w| words.contains(w)) {
                Verdict::Again(Why::Ended)
            } else if narrowed {
                Verdict::StillRefused
            } else {
                Verdict::Narrow
            }
        }
        _ => Verdict::Again(Why::Broken),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn status(code: u32, message: &str) -> Status {
        Status {
            code,
            message: message.to_string(),
        }
    }

    /// **A reader closed as too slow is asked again as it was**: neither
    /// halved nor stopped, however often and however close together.
    /// Without the rule each close halved the keys asked for, and a
    /// second within 10 s stopped the feed for good: red `feed_refused`
    /// until the router was restarted.
    #[test]
    fn a_reader_closed_as_too_slow_is_neither_narrowed_nor_stopped() {
        for message in [
            "client too slow: 8627 updates dropped from send queue",
            "client too slow: send queue over this plan's byte budget",
            "Lagged",
            "slow consumer",
        ] {
            for narrowed in [false, true] {
                assert_eq!(
                    verdict(&status(8, message), narrowed),
                    Verdict::Again(Why::Ended),
                    "{message} narrowed {narrowed}"
                );
            }
        }
    }

    /// **A subscription refused is halved once, then asked again as it
    /// is**: the feed never stops on a refusal; only a token refused or
    /// an endpoint with no subscription stop it.
    #[test]
    fn a_refusal_narrows_once_then_is_asked_again_and_only_settings_stop() {
        let refused = status(8, "too many accounts in the filter");
        assert_eq!(verdict(&refused, false), Verdict::Narrow);
        assert_eq!(verdict(&refused, true), Verdict::StillRefused);
        assert_eq!(
            verdict(&status(3, "bad filter"), true),
            Verdict::StillRefused
        );
        assert!(matches!(
            verdict(&status(16, "no"), false),
            Verdict::Fatal(FeedError::Setting(_))
        ));
        assert!(matches!(
            verdict(&status(12, "no"), true),
            Verdict::Fatal(FeedError::Failed(_))
        ));
        assert_eq!(verdict(&status(0, ""), true), Verdict::Again(Why::Ended));
        assert_eq!(
            verdict(&status(14, "gone"), true),
            Verdict::Again(Why::Broken)
        );
    }
}
