//! **A quote**: the search on the pools the router holds, every route it
//! serves asked of the assembler whether it builds, and as a request
//! answers it, with its record kept.
//!
//! Three calls, each on the one search:
//!
//! - [`Router::quote`]: from memory, no read, no wait; the request's
//!   facts at their defaults (no integrator's fee, no tip, the trader
//!   receives, native SOL wrapped);
//! - [`Router::quote_cold`]: the same, answered at once where memory has
//!   a route, the pools its coins miss read behind the answer; where it
//!   has none, they are read within `request.cold_ms` (the cold path,
//!   `tasks/cold.rs`);
//! - [`Router::quote_request`]: a quote request, as `/quote` and a build of
//!   a pair ask it: refused while the router is red (503 `not_ready`, every
//!   red named); the cold path with the request's own facts (a build's
//!   quote is never the answer given at once: it waits for the read of
//!   what its coins miss, within `request.cold_ms`); its id, its
//!   ticket where the router has a secret, and its **record**, kept in the
//!   build's journal ([`Journal`]) before the answer is given. A served
//!   quote whose record finds no room within [`JOURNAL_WAIT`] is answered
//!   503 `log_behind`: no quote is served without its record, and none is
//!   sampled. A refused quote's record never takes the room a served
//!   quote's needs: where the journal keeps only that room, or has none,
//!   it is dropped and counted, and the refusal answered as it is.
//!
//! The records are kept on the request-level calls ([`Router::quote_request`],
//! a build's quote of its pair, a live quote's [`Router::reprice`]):
//! [`Router::quote`] and [`Router::quote_cold`] keep none, and a request
//! refused 503 `not_ready` before any search keeps none.
//!
//! **A cycle's size range** (`maxAmount`): the input in the range that
//! pays most is picked by a golden section of quotes from memory, after
//! the pair's pools are read once, and that size is quoted and answered
//! as any quote (see `Router::sized`).
//!
//! **The integrator's fee a build's policy sets** ([`crate::Policy::fee`])
//! for a request that names none is priced into its quote, as a fee the
//! request named is: its amounts, and its shape. A build of the pair builds
//! the fee its quote priced.
//!
//! On every call the venues held out of routes (an unverified program
//! under `verify.on_unverified = stop`) are left out of the venues asked,
//! and each step through a venue unverified under `warn` says so. A route
//! is served only where the assembler builds it: the search asks its
//! shape ([`dad_assembler::Buildability`]) on the deploy of the `swap`
//! program as the router holds it, with what the request says changes the
//! transaction (the integrator's fee, a tip, another recipient, the wrap),
//! so that a route the build would decline is never quoted.
//!
//! A quote that waits (nothing priced in memory yet, or a build's quote)
//! takes the venues held out before the wait. Where the answer then steps
//! through a venue held out by the time the read is back, it is searched
//! again on the venues held out now: that venue is not served, and a route
//! through another venue still is.

use std::cell::{RefCell, RefMut};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dad_api::labels::Venues;
use dad_api::parse::Refused;
use dad_api::quote::{QuoteAsk, Stamp};
use dad_api::ticket::{self, Secret};
use dad_api::{Code, PricedFee};
use dad_assembler::{Buildability, Fee, NoneKept, ShapeRequest};
use dad_search::market::{Market, VenueIx};
use dad_search::route::{
    quote, Answer, Ask, Buildable, Fixed, NoAnswer, Route, Scratch, Shape, Spent, Unchained,
    VenueSet,
};
use dad_tx::wire::Version;
use dad_venue::{Address, Info};

use crate::ctx::Ctx;
use crate::settings::Settings;
use crate::Router;

/// **The wallet an integrator's fee goes to in a route's shape**: a
/// made-up one, beside the shape's own. Its token accounts are keys of
/// their own, as any fee wallet's are.
pub const SHAPE_FEE_WALLET: Address = Address::new_from_array(*b"shape: the wallet a fee goes to.");

/// **What a request says that changes the transaction a route is**,
/// beside the search's ask: the shape the search asks of each route it
/// serves is asked with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Facts {
    /// The integrator's fee, in basis points, and its side.
    pub fee: Option<PricedFee>,
    /// A tip is sent with it.
    pub tip: bool,
    /// The output goes to a wallet other than the trader's.
    pub another_recipient: bool,
    /// Native SOL is not wrapped and unwrapped (`wrapAndUnwrapSol` off).
    pub no_wrap: bool,
}

/// What a quote is asked: the search's ask and the request's facts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Asked {
    pub ask: Ask,
    pub facts: Facts,
}

/// **Which call a record is of.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A quote request.
    Quote,
    /// The quote of a pair made for a build.
    Build,
    /// A live quote of a stream, priced again on a write of its pools.
    Stream,
}

impl Kind {
    pub const fn label(self) -> &'static str {
        match self {
            Kind::Quote => "quote",
            Kind::Build => "build",
            Kind::Stream => "stream",
        }
    }
}

/// **One record of a quote**: every quote the router answers, served or
/// not, one record, with what it was asked and what it answered. A fixed
/// value: it holds no allocation of its own, so a request makes it on its
/// thread and a journal keeps it as it is.
///
/// What a record says, field by field (each a getter on the answer it
/// carries): the quote's id, the two mints, the mode, the amount asked
/// and the amounts served, each step's pool, venue, amounts, fee
/// ([`Record::step_fee_bps`]) and the slot of the state it was priced on,
/// the trade's fee in bps and its impact with what it was measured
/// against ([`dad_search::guard::Measured`]), the flags, the newest slot
/// held, the pool quotes spent and whether the route memo answered
/// ([`dad_search::route::Spent`]), the microseconds; or what refused it,
/// with the refusals and the routes the limits declined.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Record {
    pub kind: Kind,
    pub quote_id: u64,
    pub ask: Ask,
    pub answer: Result<Answer, NoAnswer>,
    /// The newest slot the router held when it answered.
    pub head: u64,
    pub micros: u64,
}

impl Record {
    /// **The fee a step's venue kept, as a share of what it moved**, in
    /// bps rounded down: of the step's input where the fee is in the mint
    /// it takes, else of its output before the fee.
    pub fn step_fee_bps(step: &dad_search::route::Step) -> u16 {
        let side = if step.fee_mint == step.input {
            dad_search::guard::FeeSide::Input
        } else {
            dad_search::guard::FeeSide::Output
        };
        dad_search::guard::Step {
            amount_in: step.amount_in,
            amount_out: step.amount_out,
            fee: step.fee_amount,
            fee_side: side,
        }
        .fee_bps()
    }

    /// The code the answer is refused with, where it is.
    pub fn refused(&self) -> Option<Code> {
        self.answer.as_ref().err().map(Code::of_answer)
    }
}

/// **The journal had no room for a record.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Behind;

/// **How long a served quote waits for room in the journal**, then is
/// answered 503 `log_behind`.
pub const JOURNAL_WAIT: Duration = Duration::from_millis(2);

/// How often a served quote looks for room again while it waits.
const JOURNAL_STEP: Duration = Duration::from_micros(500);

/// **Where a build keeps the record of every quote** (the service: its
/// log's ring). With no journal, nothing is kept and nothing waits.
///
/// - [`Journal::keep`] takes the record, or answers [`Behind`] **at once**
///   where it has no room: it never waits, since it is called on a thread
///   that serves other requests. The router waits for room itself, off
///   that thread ([`JOURNAL_WAIT`]), and answers a served quote whose
///   record found none 503 `log_behind`.
/// - [`Journal::reserved`]: whether only the room the journal keeps for
///   served quotes is left. A refused quote's record is then not offered:
///   it is dropped and counted, so a flood of refused quotes never makes a
///   served one wait.
pub trait Journal: Send + Sync {
    fn keep(&self, record: &Record) -> Result<(), Behind>;

    /// Only the room kept for served quotes is left. A journal that keeps
    /// none says `false`.
    fn reserved(&self) -> bool {
        false
    }
}

/// **A quote request, answered**: the search's answer, and what the
/// answer is written with.
#[derive(Debug, Clone, PartialEq)]
pub struct Quoted {
    /// What was quoted: the request's ask, with the fee a build's policy
    /// set where the request named none. The answer is written with it.
    pub asked: QuoteAsk,
    pub answer: Result<Answer, NoAnswer>,
    pub quote_id: u64,
    /// The route ticket of the answer, where the router has a secret and
    /// a route was served.
    pub ticket: Option<String>,
    pub micros: u64,
}

impl Quoted {
    /// What `/quote`'s answer is written with beside the route.
    pub fn stamp(&self) -> Stamp {
        Stamp {
            quote_id: self.quote_id,
            ticket: self.ticket.clone(),
            time_taken: self.micros as f64 / 1e6,
        }
    }
}

/// **What the calls of the library keep**, made at the start: the
/// venues as the wire reads them and those safe in a bundle, the
/// ticket's secret, the next quote's id.
pub(crate) struct Calls {
    pub infos: Vec<&'static Info>,
    /// The venues whose module says they are safe in a bundle.
    pub bundle_safe: VenueSet,
    pub secret: Option<Secret>,
    pub ttl_s: u64,
    /// The ids are a counter from a start mixed with the time of the
    /// start: two routers, or two starts, give other ids.
    ids: AtomicU64,
    seed: u64,
    /// Quotes answered, refused for the journal, and refused not ready.
    pub served: AtomicU64,
    pub behind: AtomicU64,
    pub not_ready: AtomicU64,
    /// Records of refused quotes the journal had no room for, dropped.
    pub dropped: AtomicU64,
}

impl Calls {
    pub fn new(settings: &Settings, modules: &[crate::Module]) -> Calls {
        let mut bundle_safe = VenueSet::NONE;
        for (at, module) in modules.iter().enumerate() {
            if module.is_bundle_safe() {
                bundle_safe = bundle_safe.with(VenueIx(u16::try_from(at).unwrap_or(u16::MAX)));
            }
        }
        let seed = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        Calls {
            infos: modules.iter().map(|m| m.venue().info()).collect(),
            bundle_safe,
            secret: settings
                .ticket
                .secret
                .as_ref()
                .and_then(|s| Secret::new(s.expose().as_bytes())),
            ttl_s: u64::from(settings.ticket.ttl_s),
            ids: AtomicU64::new(0),
            seed,
            served: AtomicU64::new(0),
            behind: AtomicU64::new(0),
            not_ready: AtomicU64::new(0),
            dropped: AtomicU64::new(0),
        }
    }

    /// **What the calls counted**, for a scrape.
    pub fn report(&self, out: &mut dyn dad_metrics::Report) {
        out.counter(
            "quotes_answered_total",
            "Quotes the router answered, served or refused by the search, each with its record kept.",
            &[],
            self.served.load(Ordering::Relaxed),
        );
        out.counter(
            "quotes_log_behind_total",
            "Quotes answered 503 log_behind: the journal kept no record of them.",
            &[],
            self.behind.load(Ordering::Relaxed),
        );
        out.counter(
            "quotes_refused_unrecorded_total",
            "Records of refused quotes dropped: the journal kept its room for served quotes.",
            &[],
            self.dropped.load(Ordering::Relaxed),
        );
        out.counter(
            "requests_not_ready_total",
            "Quotes and builds answered 503 not_ready.",
            &[],
            self.not_ready.load(Ordering::Relaxed),
        );
    }

    /// The next quote's id: never 0.
    pub fn next_id(&self) -> u64 {
        let n = self.ids.fetch_add(1, Ordering::Relaxed);
        mix(self.seed ^ n.wrapping_mul(0x9e37_79b9_7f4a_7c15)).max(1)
    }
}

/// A 64-bit mix (splitmix64's last steps): consecutive numbers far apart.
fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// What answers a search with no clock: it refuses before a route is
/// asked whether it builds.
struct Unclocked;

impl Buildable for Unclocked {
    fn shape(&self, _routes: &[Route], _ask: &Ask) -> Result<Shape, &'static str> {
        Err("no clock")
    }
}

impl Router {
    /// **The venues as the wire reads them**: each module's labels in
    /// the build's dialect, and the venues a bundle may cross, those whose
    /// module is safe in one (`forJitoBundle` leaves the others out).
    pub fn wire_venues(&self) -> Venues<'_> {
        Venues::new(&self.ctx.calls.infos, self.dialect()).bundle_safe(self.ctx.calls.bundle_safe)
    }

    /// **A quote's id, new**: what a request refused before its quote was
    /// made (a field that does not read, a router that is not ready) is
    /// answered with, as every quote request has always been.
    pub fn next_quote_id(&self) -> u64 {
        self.ctx.calls.next_id()
    }

    /// **What verifies a build's route ticket** at `now_unix`: the
    /// router's secret (`ticket.secret`; none: every ticket is refused)
    /// and its venues.
    pub fn tickets(&self, now_unix: u64) -> ticket::Verifier<'_> {
        ticket::Verifier {
            secret: self.ctx.calls.secret.as_ref(),
            venues: self.wire_venues(),
            now_unix,
        }
    }

    /// **A quote from what the router holds in memory**: no read, no
    /// wait, the request's facts at their defaults.
    #[expect(
        clippy::result_large_err,
        reason = "the search's own answer, carried in place with no allocation"
    )]
    pub fn quote(&self, ask: &Ask, s: &mut Scratch) -> Result<Answer, NoAnswer> {
        let holes = self.ctx.tasks.selfcheck.held_for_a_hole();
        let asked = self.held_out_of(&Asked {
            ask: *ask,
            facts: Facts::default(),
        });
        let answer = from_memory(&self.ctx, &asked, s);
        let mut answer = crate::profile::proven(&self.ctx, &asked.ask, answer);
        self.marked(&mut answer);
        self.hold_tokens(&mut answer);
        let lost = self.lost_to_a_hole(ask, Facts::default(), holes, &answer);
        self.refused_held_out(ask, &answer);
        match lost {
            true => Err(NoAnswer::Gated),
            false => answer,
        }
    }

    /// **A quote that may read what the router does not hold**: the
    /// quote from memory, given at once where it has a route, the pools
    /// the mints derive and the directory lists read behind it; where it
    /// has none, they are read in rounds within `request.cold_ms` and the
    /// search run again on what they brought (the cold path's page,
    /// `tasks/cold.rs`). The request's facts at their defaults.
    #[expect(
        clippy::result_large_err,
        reason = "the search's own answer, carried in place with no allocation"
    )]
    pub async fn quote_cold(&self, ask: &Ask) -> Result<Answer, NoAnswer> {
        self.cold(ask, Facts::default(), Kind::Quote).await
    }

    /// The cold path with the request's facts, held-out venues left out
    /// and unverified steps said; a build's (`kind` [`Kind::Build`]) waits
    /// for the read where memory has a route.
    ///
    /// The venues held out are taken before the read. The wait can outlast
    /// a write that holds a venue out, and the search ran on the venues of
    /// before it. Where the answer steps through one held out now, it is
    /// not that answer: the quote is searched again on the venues held out
    /// now, and so is the answer the freshness check and discovery end on,
    /// after their own waits. That search is held to the same freshness check as a cold
    /// quote, and to the deadline the request already had: under the light
    /// profile a pool the feed does not follow, older than eight slots, is
    /// read or the quote is refused. A new `request.cold_ms` is not started.
    #[expect(
        clippy::result_large_err,
        reason = "the search's own answer, carried in place with no allocation"
    )]
    pub(crate) async fn cold(
        &self,
        ask: &Ask,
        facts: Facts,
        kind: Kind,
    ) -> Result<Answer, NoAnswer> {
        let until =
            Instant::now() + Duration::from_millis(u64::from(self.ctx.settings.request.cold_ms));
        let holes = self.ctx.tasks.selfcheck.held_for_a_hole();
        let mut asked = self.held_out_of(&Asked { ask: *ask, facts });
        let mut answer = crate::tasks::cold::fetched(&self.ctx, &asked, kind, until).await;
        // A route is not served where it steps through a venue a wait held
        // out: the one just read, and the one the freshness check and
        // discovery end on, which wait too. The search that replaces it is
        // checked for freshness on `until`, not answered from memory alone,
        // and past `until` the quote is refused.
        let mut answer = loop {
            if self.steps_held(&asked, &answer) {
                asked = self.held_out_of(&Asked { ask: *ask, facts });
                answer = from_memory_kept(&self.ctx, &asked);
            }
            // On the full profile a served route needs neither a pool
            // reread nor discovery. Keep its answer out of both futures:
            // only the pools behind the gate its search met are read.
            let ended = if answer.is_ok() && !self.ctx.tasks.profile.is_light() {
                crate::profile::read_gated(&self.ctx, &asked, answer, until).await
            } else {
                crate::tasks::cold::finish(&self.ctx, &asked, answer, until).await
            };
            if !self.steps_held(&asked, &ended) {
                break ended;
            }
            if Instant::now() >= until {
                break Err(NoAnswer::FilteredOut);
            }
            answer = ended;
        };
        self.marked(&mut answer);
        self.hold_tokens(&mut answer);
        let lost = self.lost_to_a_hole(ask, facts, holes, &answer);
        self.refused_held_out(ask, &answer);
        match lost {
            true => Err(NoAnswer::Gated),
            false => answer,
        }
    }

    /// **Whether a hole in the feed took the candidate** of `ask`, answered
    /// that no pool trades the pair: of the venues it allows, one is out for
    /// fills of a hole alone (or was in `holes`, taken before the search, and
    /// is let back since), and the search with it back answers something
    /// else. The request is then refused `reread_gate`, and what that search
    /// found is not served. A venue the ask leaves out, or out for any other
    /// reason, is not put back.
    pub(crate) fn lost_to_a_hole(
        &self,
        ask: &Ask,
        facts: Facts,
        holes: VenueSet,
        answer: &Result<Answer, NoAnswer>,
    ) -> bool {
        let none = |answer: &Result<Answer, NoAnswer>| {
            crate::profile::no_route(answer) || matches!(answer, Err(NoAnswer::FilteredOut))
        };
        let now = self.ctx.tasks.selfcheck.held_for_a_hole();
        if (holes.is_empty() && now.is_empty()) || !none(answer) {
            return false;
        }
        let (unverified, out) = (self.held().held_out, self.held_out());
        let mut asked = self.held_out_of(&Asked { ask: *ask, facts });
        let mut back = false;
        for venue in (0..VenueSet::PLACES).map(VenueIx) {
            let of_a_hole = now.has(venue) || (holes.has(venue) && !out.has(venue));
            if of_a_hole && ask.venues.has(venue) && !unverified.has(venue) {
                asked.ask.venues = asked.ask.venues.with(venue);
                back = true;
            }
        }
        back && !none(&from_memory_kept(&self.ctx, &asked))
    }

    /// **A request the hold cost**: answered no route (or every pool of
    /// the pair filtered out, which is how the search says a hold that
    /// took the pair's last candidate) while a venue held out for its
    /// fills, and one the request asked for, has a pool of the request's
    /// input or output: a candidate the hold, and not the request's own
    /// venues, took from it. What a starving red venue is let back on
    /// probation for; any other refusal (no depth, a mint with no pool, a
    /// fetch) says nothing of the hold, and is not counted.
    fn refused_held_out(&self, ask: &Ask, answer: &Result<Answer, NoAnswer>) {
        let check = &self.ctx.tasks.selfcheck;
        if !matches!(answer, Err(NoAnswer::NoRoute | NoAnswer::FilteredOut)) {
            return;
        }
        let red = check.held_out();
        if red.is_empty() {
            return;
        }
        let index = &*self.ctx.index;
        let mut edges = dad_search::market::Edges::new();
        let removed = [ask.input, ask.output].iter().any(|mint| {
            let Some(id) = index.mint(mint) else {
                return false;
            };
            edges.clear();
            index.edges(id, &mut edges);
            edges
                .iter()
                .any(|e| red.has(e.venue) && ask.venues.has(e.venue))
        });
        if removed {
            check.refused();
        }
    }

    /// **A quote request**, as `/quote` asks it: the cold path with the
    /// request's own facts; its id, its ticket where the router has a
    /// secret, and its record kept in the build's journal before it is
    /// answered. Refused 503 `not_ready` with every red while the router
    /// is red, and 503 `log_behind` where a journal did not take the record.
    pub async fn quote_request(&self, asked: &QuoteAsk) -> Result<Quoted, Refused> {
        let (asked, _) = self.with_policy(asked);
        let facts = Facts {
            fee: asked.fee,
            tip: asked.tip,
            ..Facts::default()
        };
        self.requested(&asked, facts, Kind::Quote).await
    }

    /// **The swaps that follow a quote in one bundle** (`next`), each of
    /// `amounts` priced on the pools as the swaps before it leave them
    /// ([`dad_search::route::next`]): the route `found` serves `asked`,
    /// walked again on the pools the router holds now for each amount in
    /// its order, as `asked` would ask it at that size
    /// ([`QuoteAsk::sized`]), with its fee and its limits. Each answer is
    /// a pinned route's, its steps marked as a quote's are. Refused
    /// `unsupported` where a pool of the route does not say the pool a
    /// swap leaves, or the route is a split; else with what refused the
    /// first swap not served, as a build of it is refused, its place in
    /// `next` said.
    pub fn next(
        &self,
        found: &Answer,
        asked: &QuoteAsk,
        amounts: &[u64],
    ) -> Result<Vec<(Answer, QuoteAsk)>, Refused> {
        let asks: Vec<QuoteAsk> = amounts.iter().map(|&amount| asked.sized(amount)).collect();
        let inputs: Vec<u64> = asks.iter().map(|at| at.ask.amount).collect();
        let venues = &self.wire_venues();
        let judged =
            dad_search::route::next(&*self.ctx.index, &found.routes, &inputs, asked.ask.limits)
                .map_err(|why| match why {
                    Unchained::Split => Refused::new(
                        Code::Unsupported,
                        "next: a split is not priced swap after swap",
                    ),
                    Unchained::Unmodelled { pool, venue } => Refused::new(
                        Code::Unsupported,
                        format!(
                            "next: {} does not price a swap on the pool another swap leaves",
                            venues.label(venue).unwrap_or_default()
                        ),
                    )
                    .about(pool),
                    Unchained::Unjudged { at, why } => {
                        let mut refused = crate::build::unjudged(why, venues);
                        let place = format!("next {at}");
                        refused.detail = match refused.detail.is_empty() {
                            true => place,
                            false => format!("{place}: {}", refused.detail),
                        };
                        refused
                    }
                })?;
        Ok(judged
            .into_iter()
            .zip(asks)
            .map(|(judged, at)| {
                let mut routes = judged.routes;
                self.mark_unverified(&mut routes);
                let answer = Answer {
                    routes,
                    amount_in: judged.amount_in,
                    amount_out: judged.amount_out,
                    threshold: dad_tx::quote::threshold(
                        at.ask.mode,
                        judged.amount_in,
                        judged.amount_out,
                        at.ask.slippage_bps,
                    ),
                    measured: judged.measured,
                    flags: judged.flags,
                    spends_threshold: false,
                    partial: None,
                    refusals: Fixed::new(),
                    declined: Fixed::new(),
                    looked: found.looked,
                    migrating: judged.migrating,
                    context_slot: found.context_slot,
                    spent: Spent::default(),
                    deep_sample: None,
                };
                (answer, at)
            })
            .collect())
    }

    /// **`asked` with the fee a build's policy sets** where the request
    /// names none: priced into what the search is asked, as a fee the
    /// request named is, and the wallet it goes to. A fee the program does
    /// not take on that side (an exact-out fee on the output) is not set.
    pub(crate) fn with_policy(&self, asked: &QuoteAsk) -> (QuoteAsk, Option<Fee>) {
        if asked.fee.is_some() {
            return (*asked, None);
        }
        let Some(policy) = self.ctx.extras.policy.as_deref() else {
            return (*asked, None);
        };
        let Some(fee) = policy.fee(&asked.ask) else {
            return (*asked, None);
        };
        let ask = &asked.ask;
        let Ok(Some(priced)) =
            PricedFee::resolve(ask.mode, &ask.input, fee.bps, Some(fee.on_input))
        else {
            return (*asked, None);
        };
        let mut with = *asked;
        with.fee = Some(priced);
        with.ask.amount = dad_api::quote::searched(ask.mode, asked.requested, Some(priced));
        with.ask.deposit = dad_api::quote::deposit(ask.mode, asked.requested, Some(priced));
        (
            with,
            Some(Fee {
                wallet: fee.wallet,
                bps: priced.bps,
                on_input: priced.on_input,
                priced: None,
            }),
        )
    }

    /// A quote of `asked` with `facts`, its record kept as `kind`.
    pub(crate) async fn requested(
        &self,
        asked: &QuoteAsk,
        facts: Facts,
        kind: Kind,
    ) -> Result<Quoted, Refused> {
        let begun = Instant::now();
        let calls = &self.ctx.calls;
        self.serving()?;
        // A split only where the settings let one be served.
        let mut asked = *asked;
        asked.ask.split &= self.ctx.settings.route.split;
        let asked = &asked;
        let (asked, answer) = match asked.most {
            // Held apart: a sized quote's future is a few searches' large.
            Some(most) => Box::pin(self.sized(asked, most, facts, kind)).await,
            None => (
                *asked,
                no_losing_cycle(self.cold(&asked.ask, facts, kind).await, asked),
            ),
        };
        let asked = &asked;
        let quote_id = calls.next_id();
        let micros = u64::try_from(begun.elapsed().as_micros()).unwrap_or(u64::MAX);
        let record = Record {
            kind,
            quote_id,
            ask: asked.ask,
            answer,
            head: self.ctx.store.head(),
            micros,
        };
        self.kept(&record)
            .await
            .map_err(|Behind| behind(quote_id))?;
        self.observed(&record);
        let answer = record.answer;
        calls.served.fetch_add(1, Ordering::Relaxed);
        // A ticket for a quote a client is answered; a build's quote is
        // built at once.
        let ticket = match &answer {
            Ok(found) if kind != Kind::Build => self.ticket(found, asked, quote_id),
            _ => None,
        };
        Ok(Quoted {
            asked: *asked,
            answer,
            quote_id,
            ticket,
            micros,
        })
    }

    /// **A cycle at the size of its range that pays most**: the pools of
    /// its pair read once, as any quote of `kind` reads them, at the
    /// range's least size; then each size the golden section asks
    /// ([`dad_api::quote::most_paying`]) quoted from memory on the same
    /// venues, what it pays being the wallet's output less its input; then
    /// the size that paid most quoted as any quote is, and held to the
    /// cycle's floor. The ask answered is the one of that size.
    async fn sized(
        &self,
        asked: &QuoteAsk,
        most: u64,
        facts: Facts,
        kind: Kind,
    ) -> (QuoteAsk, Result<Answer, NoAnswer>) {
        let least = asked.sized(asked.requested);
        let first = Box::pin(self.cold(&least.ask, facts, kind)).await;
        let held = self.held_out_of(&Asked {
            ask: least.ask,
            facts,
        });
        let paid = |at: &QuoteAsk, answer: &Result<Answer, NoAnswer>| {
            answer.as_ref().ok().map(|found| {
                let served = dad_api::quote::served(found, at);
                i128::from(served.amount_out) - i128::from(served.amount_in)
            })
        };
        let first_paid = paid(&least, &first);
        let best = dad_api::quote::most_paying(asked.requested, most, |size| {
            if size == asked.requested {
                return first_paid;
            }
            let at = asked.sized(size);
            let mut ask = held;
            ask.ask.amount = at.ask.amount;
            paid(&at, &from_memory_kept(&self.ctx, &ask))
        });
        if best == asked.requested {
            return (least, no_losing_cycle(first, &least));
        }
        let chosen = asked.sized(best);
        let answer = Box::pin(self.cold(&chosen.ask, facts, kind)).await;
        (chosen, no_losing_cycle(answer, &chosen))
    }

    /// **The route ticket of a quote served**, where the router has a
    /// secret: its routes and amounts signed, good for `ticket.ttl_s`.
    pub(crate) fn ticket(&self, found: &Answer, asked: &QuoteAsk, quote_id: u64) -> Option<String> {
        let calls = &self.ctx.calls;
        let secret = calls.secret.as_ref()?;
        let expires = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs())
            .saturating_add(calls.ttl_s);
        ticket::body(found, asked, &self.wire_venues(), quote_id, expires)
            .and_then(|body| secret.issue(&body))
    }

    /// **The requests no record says**, since the start: those answered 503
    /// `not_ready`, and the quotes answered 503 `log_behind`.
    pub fn unrecorded(&self) -> (u64, u64) {
        let calls = &self.ctx.calls;
        (
            calls.not_ready.load(Ordering::Relaxed),
            calls.behind.load(Ordering::Relaxed),
        )
    }

    /// **Whether a request is served**: 503 `not_ready` with every red
    /// while the router is red.
    pub(crate) fn serving(&self) -> Result<(), Refused> {
        let view = self.ready();
        if view.ready() {
            return Ok(());
        }
        self.ctx.calls.not_ready.fetch_add(1, Ordering::Relaxed);
        Err(Refused::not_ready(view.reds.clone()))
    }

    /// **Keeps `record` in the journals**, where the build has any. A
    /// served quote waits for room across them for [`JOURNAL_WAIT`] at
    /// most, on the router's timer, then is [`Behind`]. A refused quote's
    /// record is offered once, and only where every journal has room
    /// outside its reserve; else it is dropped and counted, never [`Behind`].
    pub(crate) async fn kept(&self, record: &Record) -> Result<(), Behind> {
        let mut journals = self.ctx.extras.journals();
        let calls = &self.ctx.calls;
        if record.answer.is_err() {
            if journals.clone().any(Journal::reserved)
                || journals.any(|journal| journal.keep(record).is_err())
            {
                calls.dropped.fetch_add(1, Ordering::Relaxed);
            }
            return Ok(());
        }
        let mut journals = journals.peekable();
        if journals.peek().is_none() {
            return Ok(());
        }
        let until = Instant::now() + JOURNAL_WAIT;
        for journal in journals {
            while journal.keep(record).is_err() {
                if Instant::now() >= until {
                    calls.behind.fetch_add(1, Ordering::Relaxed);
                    return Err(Behind);
                }
                self.ctx.threads.timer().sleep(JOURNAL_STEP).await;
            }
        }
        Ok(())
    }

    /// Tells the build's observers of a quote, off the thread that
    /// answers: a live quote by its record alone.
    pub(crate) fn observed(&self, record: &Record) {
        if self.ctx.extras.observers.is_empty() {
            return;
        }
        let (ctx, record) = (self.ctx.clone(), record.clone());
        self.ctx.threads.task(async move {
            for observer in &ctx.extras.observers {
                if record.kind != Kind::Stream {
                    observer.quoted(&record.ask, record.answer.as_ref());
                }
                observer.recorded(&record);
            }
        });
    }

    /// `asked` with the venues held out of routes left out.
    pub(crate) fn held_out_of(&self, asked: &Asked) -> Asked {
        let held_out = self.held_out();
        let mut out = *asked;
        if held_out.is_empty() {
            return out;
        }
        for place in 0..VenueSet::PLACES {
            if held_out.has(VenueIx(place)) {
                out.ask.venues = out.ask.venues.without(VenueIx(place));
            }
        }
        out
    }

    /// Each step of a served answer through an unverified venue says so.
    fn marked(&self, answer: &mut Result<Answer, NoAnswer>) {
        if let Ok(found) = answer {
            self.mark_unverified(&mut found.routes);
        }
    }

    /// Whether an answer to `asked` steps through a venue held out, or
    /// through a pool not served of one on its own proof; or is the refusal
    /// of a pool whose venue was held out after `asked` was taken, which
    /// says nothing of the pair's other venues.
    fn steps_held(&self, asked: &Asked, answer: &Result<Answer, NoAnswer>) -> bool {
        let found = match answer {
            Ok(found) => found,
            Err(NoAnswer::Refused(pool)) => {
                return asked.ask.venues.has(pool.venue) && self.held_out().has(pool.venue)
            }
            Err(_) => return false,
        };
        let held_out = self.held_out();
        let mut steps = found.routes.iter().flat_map(|route| route.steps.iter());
        (!held_out.is_empty() && steps.any(|step| held_out.has(step.venue)))
            || (self.ctx.tasks.trial.own())
                .is_some_and(|own| own.not_served(&found.routes).is_some())
    }
}

/// A cycle that does not pay on wallet amounts is `no_cycle`, before
/// its record, ticket or answer is written.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
pub(crate) fn no_losing_cycle(
    answer: Result<Answer, NoAnswer>,
    asked: &QuoteAsk,
) -> Result<Answer, NoAnswer> {
    let ask = &asked.ask;
    match answer {
        Ok(found) if ask.input == ask.output => asked
            .threshold(dad_api::quote::served(&found, asked))
            .map(|_| found)
            .map_err(|_| NoAnswer::NoCycle),
        other => other,
    }
}

/// 503 `log_behind`: a journal did not take the quote's record.
pub(crate) fn behind(_quote_id: u64) -> Refused {
    Refused::new(Code::LogBehind, "")
}

thread_local! {
    /// The search's buffers of a thread that answers.
    static SEARCH: RefCell<Scratch> = RefCell::new(Scratch::new());
}

/// **The most a thread's search buffers hold between two requests**, in
/// bytes at their capacities ([`Scratch::held`]): 1 MiB. A search grows
/// them to what its ask prices and none shrinks them, and one step is
/// never cut, whatever the work: every pool of its pair is priced and
/// kept as a route. A thread whose buffers hold more than this when a
/// request ends lets them go, and the next request grows its own.
///
/// An ask at the default work (`route.work`, 1,024) whose pair has a few
/// hundred pools stays under it, and one whose pair has thousands does
/// not. After every ask of the perf workspace's market of real size the
/// buffers hold 172,968 bytes, 165,836 of them grown by the largest
/// (`perf/tests/router_market.rs`).
pub const SEARCH_KEPT: usize = 1 << 20;

/// **A thread's search buffers while a request searches in them**: let
/// go at the end where they hold more than [`SEARCH_KEPT`], however the
/// request ends.
struct Lent<'a>(RefMut<'a, Scratch>);

impl Drop for Lent<'_> {
    fn drop(&mut self) {
        if self.0.held() > SEARCH_KEPT {
            *self.0 = Scratch::new();
        }
    }
}

/// **`f` with this thread's search buffers** ([`Scratch`]): a request
/// searches in the buffers the requests before it on its thread grew, and
/// allocates none of its own. Nothing in them is an answer, and a search
/// clears what it reads. A call inside `f` that asks for them again
/// (which the router's calls never do) is given buffers of its own for
/// the time of that call.
///
/// They are a thread's own, [`SEARCH_KEPT`] bytes at most between two
/// requests, and in no part of the ledger: like the thread's stack, they
/// are in the share of the limit nothing counts. The wallets' addresses
/// the assembler's buffers keep are a part of their own
/// ([`crate::addresses`]).
fn with_scratch<R>(f: impl FnOnce(&mut Scratch) -> R) -> R {
    SEARCH.with(|kept| match kept.try_borrow_mut() {
        Ok(scratch) => f(&mut Lent(scratch).0),
        Err(_) => f(&mut Scratch::new()),
    })
}

/// [`from_memory`], in this thread's search buffers.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
pub(crate) fn from_memory_kept(ctx: &Ctx, asked: &Asked) -> Result<Answer, NoAnswer> {
    with_scratch(|s| from_memory(ctx, asked, s))
}

/// [`from_memory_kept`], and into `wanted` what its search found not
/// held ([`Scratch::wanted`]).
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
pub(crate) fn from_memory_wanted(
    ctx: &Ctx,
    asked: &Asked,
    wanted: &mut Vec<Address>,
) -> Result<Answer, NoAnswer> {
    with_scratch(|s| {
        let answer = from_memory(ctx, asked, s);
        wanted.extend_from_slice(s.wanted());
        answer
    })
}

/// [`from_memory_kept`], and into `gated` the pools behind the gate its
/// search met ([`Scratch::gated`]).
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
pub(crate) fn from_memory_gated(
    ctx: &Ctx,
    asked: &Asked,
    gated: &mut Vec<dad_search::market::PoolId>,
) -> Result<Answer, NoAnswer> {
    with_scratch(|s| {
        let answer = from_memory(ctx, asked, s);
        gated.extend_from_slice(s.gated());
        answer
    })
}

/// [`on`], in this thread's search buffers.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
pub(crate) fn on_kept<M: Market>(ctx: &Ctx, market: &M, asked: &Asked) -> Result<Answer, NoAnswer> {
    with_scratch(|s| on(ctx, market, asked, s))
}

/// **The quote from what the router's index holds**: the search, every
/// route it serves asked whether it builds on the deploy the router
/// holds, with the request's facts, on the pools the profile serves from
/// memory ([`crate::profile::Profile::quote`]).
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
pub(crate) fn from_memory(ctx: &Ctx, asked: &Asked, s: &mut Scratch) -> Result<Answer, NoAnswer> {
    ctx.tasks.profile.quote(ctx, asked, s)
}

/// **The search's answer on `market`**, the router's index or the
/// profile's view of it: what [`from_memory`] searches, and what a
/// request that reads again quotes on. The clock and what a route builds
/// on are the index's.
#[expect(
    clippy::result_large_err,
    reason = "the search's own answer, carried in place with no allocation"
)]
pub(crate) fn on<M: Market>(
    ctx: &Ctx,
    market: &M,
    asked: &Asked,
    s: &mut Scratch,
) -> Result<Answer, NoAnswer> {
    let index = &*ctx.index;
    let ask = &asked.ask;
    let Some(clock) = index.clock() else {
        return quote(market, &Unclocked, ask, None, s);
    };
    let view = ctx.tasks.deploy.view();
    let facts = asked.facts;
    let request = ShapeRequest {
        mode: ask.mode,
        slippage_bps: ask.slippage_bps,
        fee: facts.fee.map(|fee| Fee {
            wallet: SHAPE_FEE_WALLET,
            bps: fee.bps,
            on_input: fee.on_input,
            priced: None,
        }),
        tip: facts.tip,
        another_recipient: facts.another_recipient,
        wrap_sol: !facts.no_wrap,
        version: Version::V1,
        deploy: view.state().deploy(),
        reserve_keys: ask.reserve_keys,
        clock: &clock,
    };
    crate::addresses::with(|scratch| {
        let builds = Buildability {
            market: index,
            request,
            kept: &NoneKept,
            scratch,
        };
        quote(market, &builds, ask, None, s)
    })
}

#[cfg(test)]
mod tests {
    use std::panic::{catch_unwind, AssertUnwindSafe};
    use std::sync::Arc;

    use dad_search::market::memory::MemoryMarket;
    use dad_search::route::{Shape, VenueSet};
    use dad_testkit::accounts::{address, Chain};
    use dad_testkit::vaults::VaultsSpec;
    use dad_testkit::{CLOCK, KIT_VAULTS};
    use dad_venue::{Mode, Registry, Venue};

    use super::*;

    /// A build that takes every route.
    struct Builds;

    impl Buildable for Builds {
        fn shape(&self, _routes: &[Route], _ask: &Ask) -> Result<Shape, &'static str> {
            Ok(Shape {
                keys: 20,
                compute_units: 100_000,
                loaded_bytes: 10_000,
                wire_bytes: 600,
                spend: None,
            })
        }
    }

    /// A market of one pair on `pools` pools, and an ask of one step on
    /// it: one step prices every pool of its pair, whatever the work.
    fn pair(pools: u64) -> (MemoryMarket, Ask) {
        let (coin, hub) = (address("kept coin"), address("kept hub"));
        let mut chain = Chain::new();
        let mut opened = Vec::new();
        for n in 0..pools {
            let key = address(&format!("kept pool {n}"));
            let held = [1_000_000_000_000 + n, 1_000_000_000_000];
            let spec = VaultsSpec::new(key, coin, hub, held);
            spec.put(&mut chain);
            opened.push(spec.candidate());
        }
        let registry = Registry::new([&KIT_VAULTS as &'static dyn Venue]).expect("the venue");
        let mut market = MemoryMarket::new(&registry, Arc::new(chain));
        market.set_clock(Some(CLOCK));
        market.set_head(100);
        for at in opened {
            market.open(at).expect("a made-up pool opens");
        }
        market.set_hubs(&[hub]);
        let ask = Ask {
            input: coin,
            output: hub,
            amount: 1_000_000,
            mode: Mode::ExactIn,
            slippage_bps: 50,
            max_steps: 1,
            venues: VenueSet::ALL,
            split: false,
            deposit: None,
            reserve_keys: 0,
            limits: dad_search::guard::Limits::NONE,
            work: 1_024,
            until: None,
            sample_deep: false,
        };
        (market, ask)
    }

    /// What this thread's buffers hold now.
    fn kept() -> usize {
        SEARCH.with(|kept| kept.borrow().held())
    }

    /// **A thread keeps its search buffers under the bound, and lets them
    /// go past it.** On a thread of its own: an ask on a pair of eight
    /// pools leaves the buffers it grew, and the next request searches in
    /// them; an ask on a pair of 8,000 pools, each priced, grows them
    /// past [`SEARCH_KEPT`], and when it ends the thread holds none, also
    /// where the request panicked.
    #[test]
    fn a_thread_lets_its_search_buffers_go_past_the_bound() {
        let thread = std::thread::spawn(|| {
            let (small, ask) = pair(8);
            let search = |market: &MemoryMarket, ask: &Ask| {
                with_scratch(|s| {
                    quote(market, &Builds, ask, None, s).expect("served");
                    s.held()
                })
            };
            let grown = search(&small, &ask);
            assert!(grown > 0 && grown <= SEARCH_KEPT, "{grown}");
            assert_eq!(kept(), grown);
            assert_eq!(search(&small, &ask), grown);
            let (large, ask) = pair(8_000);
            let grown = search(&large, &ask);
            assert!(grown > SEARCH_KEPT, "{grown}");
            assert_eq!(kept(), 0);
            let panicked = catch_unwind(AssertUnwindSafe(|| {
                with_scratch(|s| {
                    let _ = quote(&large, &Builds, &ask, None, s);
                    assert!(s.held() > SEARCH_KEPT);
                    std::panic::resume_unwind(Box::new(()));
                })
            }));
            assert!(panicked.is_err());
            assert_eq!(kept(), 0);
        });
        thread.join().expect("the thread's checks");
    }
}
