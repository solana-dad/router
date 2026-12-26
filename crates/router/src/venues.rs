//! **The venues of the router**, as `/venues` lists them: each module's
//! venue, what its module says beside it, and what the router knows of it
//! now ([`Router::venue_facts`]).
//!
//! The rows are in the order of the venues' identifiers
//! ([`Info::id`]), the public modules first, as clients have always
//! read them; a module whose identifier another has keeps the order the
//! modules were given in.

use dad_api::shapes::Oracle;
use dad_api::venues::Facts;
use dad_search::market::VenueIx;
use dad_venue::{Info, Venue};
use dad_verify::{Running, Status, Why};

use crate::Router;

/// **One venue of the router**, and what its module says beside it.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct VenueState {
    pub info: &'static Info,
    /// Its place in the registry: what a search's set of venues names.
    pub at: VenueIx,
    /// A route that will be sent in a bundle may cross it
    /// (`forJitoBundle` leaves the others out).
    pub bundle_safe: bool,
    /// Whether a tap watches for it.
    pub tapped: bool,
    /// Its programs run a build its module was proved on, one the
    /// operator accepts, or neither, since when and why.
    pub verified: Status,
    /// It is held out of routes: unverified under
    /// `verify.on_unverified = stop`. A venue red for its fills is held
    /// out of routes too, which its `oracle` says, as `/venues` always has:
    /// it stays buildable and servable there.
    pub held_out: bool,
    /// The deploy of the `swap` program has a live row for it: its steps
    /// may go inside a route; without one, its swaps are built alone.
    pub row: bool,
    /// The pools of it the index numbers, awake and asleep.
    pub pools: dad_index::VenuePools,
    /// What its fills say of its quotes ([`dad_selfcheck::verdict`]).
    pub oracle: Oracle,
}

impl Router {
    /// **Every venue**, in the order its module was given.
    pub fn venues(&self) -> Vec<VenueState> {
        let held_out = self.held().held_out;
        let rows = self.deploy().state().rows();
        let pools = self.ctx.index.pools_by_venue();
        self.ctx
            .modules
            .iter()
            .enumerate()
            .map(|(at, m)| {
                let at = VenueIx(u16::try_from(at).unwrap_or(u16::MAX));
                VenueState {
                    info: m.venue().info(),
                    at,
                    bundle_safe: m.is_bundle_safe(),
                    tapped: m.tapped().is_some(),
                    verified: self.verified(at),
                    held_out: held_out.has(at),
                    row: rows.has(at),
                    pools: pools.get(usize::from(at.0)).copied().unwrap_or_default(),
                    oracle: self.ctx.tasks.selfcheck.oracle(
                        usize::from(at.0),
                        self.dialect().venue_label(m.venue().info()),
                    ),
                }
            })
            .collect()
    }
}

/// **A fill that passed a bar of its venue** the router acts on (model or
/// wire, not drift), as the self-check measured it: the last
/// [`VIOLATIONS_KEPT`] of every venue are kept, numbered in the order they
/// came ([`Router::violations_since`]).
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Violation {
    /// Its number: one more than the one before, from 1.
    pub seq: u64,
    /// The venue's name ([`Info::name`]).
    pub venue: &'static str,
    pub pool: dad_venue::Address,
    pub slot: u64,
    /// The transaction in base58, or the first eight bytes of a
    /// provider's decoded trade in hex, ending in `…`.
    pub signature: String,
    /// `model` or `wire`.
    pub axis: &'static str,
    /// What the module quoted on the state before, or a build named.
    pub quoted: u64,
    /// What the chain did.
    pub real: u64,
    /// `quoted` over `real`, in basis points.
    pub bps: i64,
}

/// **How many violations are kept**, of every venue together.
pub const VIOLATIONS_KEPT: usize = 64;

impl Router {
    /// **The violations numbered past `seq`**, oldest first: those still
    /// kept ([`VIOLATIONS_KEPT`]). A reader that keeps the last number it
    /// read reads each once, as the log does.
    pub fn violations_since(&self, seq: u64) -> Vec<Violation> {
        let names = |place: usize| {
            self.ctx
                .modules
                .get(place)
                .map_or("", |m| m.venue().info().name)
        };
        self.ctx.tasks.selfcheck.violations_since(seq, names)
    }
}

/// **The age a state may have**, in slots, as `/venues` has always said it
/// (`maxAgeSlots`). The router ages no state out: a pool's state is the
/// feed's latest, and one behind a hole in the feed is gated until it is
/// read again.
pub const MAX_AGE_SLOTS: u64 = 300;

/// What the self-check says of a venue's quotes against the chain's fills
/// before it has measured any: `nodata`, every figure zero.
fn no_oracle() -> Oracle {
    Oracle {
        verdict: "nodata".to_string(),
        bars_since: String::new(),
        model_bar_bps: 0,
        over_bar_bps: 0,
        drift_bar_bps: 0,
        model_floor_units: 0,
        fills: 0,
        model_n: 0,
        model_abs_max_bps: 0,
        model_over_max_bps: 0,
        drift_abs_max_bps: 0,
        wire_breaches: 0,
        breach: None,
        violations: Vec::new(),
    }
}

/// **What `/venues` says of a venue before the router has started**, as
/// the router has always answered while not ready: what its module states
/// alone. It is built and served (a module that is given is both); it
/// declines nothing; `wireSafe` is whether the module states a row of the
/// `swap` program's config for it, the row the deploy is read for once the
/// router starts; no pool, no verdict, no build known yet, the age as
/// always.
pub fn starting_facts(venue: &dyn Venue) -> Facts {
    Facts {
        wire_safe: venue.row().of(venue.info()).is_ok(),
        buildable: true,
        servable: true,
        declined: None,
        max_age_slots: MAX_AGE_SLOTS,
        indexed_pools: 0,
        oracle: no_oracle(),
        verified: None,
        build: None,
        routable: None,
        pools: None,
    }
}

/// **`/venues`' rows before the router has started**: each venue and
/// [`starting_facts`], in the order of the venues' identifiers.
pub fn starting_rows(venues: &[&'static dyn Venue]) -> Vec<(&'static Info, Facts)> {
    let mut rows: Vec<(&'static Info, Facts)> = venues
        .iter()
        .map(|venue| (venue.info(), starting_facts(*venue)))
        .collect();
    rows.sort_by_key(|(info, _)| info.id.0);
    rows
}

impl VenueState {
    /// **What the router knows of it now**, as `/venues` writes it:
    ///
    /// - `wireSafe` where the deploy of the `swap` program has a live row
    ///   for it, and `build` `route` there, else `alone`;
    /// - `buildable` and `servable` unless it is held out of routes, then
    ///   `declined` says why;
    /// - `indexedPools` the pools of it the index numbers, awake and
    ///   asleep, and `pools` those with a state;
    /// - `verified` whether its programs run a build it was proved on or
    ///   one the operator accepts, none before they were read;
    /// - `oracle` what its fills say ([`dad_selfcheck::verdict`]):
    ///   `nodata` until one is judged, its bars, figures and the bar it
    ///   answers for; no `routable`;
    /// - `maxAgeSlots` [`MAX_AGE_SLOTS`].
    pub fn facts(&self) -> Facts {
        Facts {
            wire_safe: self.row,
            buildable: !self.held_out,
            servable: !self.held_out,
            declined: self.held_out.then(|| match self.verified {
                Status::Unverified(u) if matches!(u.why, Why::Unread | Why::Hashing) => {
                    "its program is not read yet".to_string()
                }
                _ => "its program runs a build it was not proved on".to_string(),
            }),
            max_age_slots: MAX_AGE_SLOTS,
            indexed_pools: self.pools.awake + self.pools.asleep,
            oracle: self.oracle.clone(),
            verified: match self.verified {
                Status::Verified | Status::Accepted => Some(true),
                Status::Unverified(u) if matches!(u.why, Why::Unread | Why::Hashing) => None,
                Status::Unverified(_) => Some(false),
            },
            build: Some(if self.row { "route" } else { "alone" }.to_string()),
            routable: None,
            pools: Some(self.pools.awake),
        }
    }
}

impl Router {
    /// **`/venues`' rows**: each venue and what the router knows of it
    /// now, in the order of the venues' identifiers.
    pub fn venue_facts(&self) -> Vec<(&'static Info, Facts)> {
        let mut venues = self.venues();
        venues.sort_by_key(|v| v.info.id.0);
        venues.iter().map(|v| (v.info, v.facts())).collect()
    }
}

/// **A program of a venue, and what it runs**, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct ProgramState {
    /// The venue's name ([`Info::name`]).
    pub venue: &'static str,
    pub program: dad_venue::Address,
    /// The SHA-256 of the build it runs, and the slot of what was read of
    /// it, once it was.
    pub build: Option<[u8; 32]>,
    pub slot: Option<u64>,
    /// `proved`: a build its module was proved on; `other`: another one;
    /// `unread`, `hashing`, `unreadable` or `absent`: none known.
    pub state: &'static str,
}

impl Router {
    /// **Every program of every venue**, in the order the modules were
    /// given.
    pub fn programs(&self) -> Vec<ProgramState> {
        let venues = self.ctx.modules.iter().enumerate();
        venues
            .flat_map(|(at, m)| {
                let venue = m.venue().info().name;
                let at = VenueIx(u16::try_from(at).unwrap_or(u16::MAX));
                let builds = self.venue_builds(at).programs;
                builds.into_iter().map(move |(program, proved, running)| {
                    let (build, state) = match running {
                        Running::Build { executable, .. } => {
                            let proved = proved.contains(&executable.sha256);
                            let state = if proved { "proved" } else { "other" };
                            (Some(executable.sha256), state)
                        }
                        Running::Unread => (None, "unread"),
                        Running::Hashing { .. } => (None, "hashing"),
                        Running::Unreadable { .. } => (None, "unreadable"),
                        Running::Absent { .. } => (None, "absent"),
                    };
                    ProgramState {
                        venue,
                        program,
                        build,
                        slot: Some(running.slot()).filter(|slot| *slot != 0),
                        state,
                    }
                })
            })
            .collect()
    }
}
