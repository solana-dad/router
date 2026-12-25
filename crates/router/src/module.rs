//! **A module of a build**, and what it may watch beside its pools.

use std::fmt;
use std::sync::{Arc, Mutex, PoisonError};

use dad_budget::{Bound, Ledger, PartId, PartReport, PartSpec, Tier};
use dad_decode::Decode;
pub use dad_selfcheck::accuracy::{Named, Partner, Shared, SideByte, Stop, SwapCalls, Waived};
use dad_source::{AccountWrite, TxSeen};
use dad_venue::Venue;

/// **What a module watches for itself on the writer's thread**: the
/// transactions that name its program and the writes of its accounts, as
/// they are applied, within the time one write takes. What it keeps is a
/// part of the ledger of bytes, named by its report: a fixed part, bounded
/// at what its first report says, told to shrink to its bound when it holds
/// more.
///
/// **A tap is one router's.** A module is handed its tap as an
/// [`Arc`] ([`Module::tap`]), and a router reports and shrinks only the
/// taps its own modules were given: a process that runs several routers
/// (a test binary, a harness) makes a tap for each, and its venue with
/// it where the venue reads what the tap keeps. A `static` tap is still
/// one: `&'static T` is a tap wherever `T` is, so `Arc::new(&TAP)` hands
/// it over, to be shared by every router it is handed to.
pub trait Tap: Send + Sync {
    /// A transaction that names the venue's program.
    fn transaction(&self, tx: &TxSeen);

    /// A write of an account the venue claims ([`dad_venue::Info::watch`]),
    /// of the feed or a read. What a snapshot loaded at the start is no
    /// write: a tap is not told of it, and is told of each such account
    /// when the repair reads it again, or the feed writes it.
    fn account(&self, w: &AccountWrite);

    /// What it holds, as a part of the ledger reports it. The name is the
    /// part's, the same at every call.
    fn report(&self) -> PartReport;

    /// Forget down to `to_bytes`.
    fn shrink(&self, to_bytes: u64);
}

/// A tap that lives as long as the process is a tap.
impl<T: Tap + ?Sized> Tap for &'static T {
    fn transaction(&self, tx: &TxSeen) {
        (**self).transaction(tx);
    }

    fn account(&self, w: &AccountWrite) {
        (**self).account(w);
    }

    fn report(&self) -> PartReport {
        (**self).report()
    }

    fn shrink(&self, to_bytes: u64) {
        (**self).shrink(to_bytes);
    }
}

/// **A module**: a venue, the [`Tap`] that watches for it if it has one,
/// whether its swap may sit in a bundle of transactions, the decoder
/// that reads its program's trades back from a transaction if it has one,
/// and whether it is experimental.
///
/// **Experimental or stable**: a module merged is experimental
/// ([`Module::experimental`]) until the maintainers make it stable. A
/// router runs an experimental module only where `profile.experimental`
/// names it; a stable one, the state [`Module::new`] gives, it runs
/// unless its profile leaves it out.
///
/// ```
/// # fn build(
/// #     venue: &'static dyn dad_venue::Venue,
/// #     tap: std::sync::Arc<dyn dad_router::Tap>,
/// #     decoder: &'static dyn dad_decode::Decode,
/// # ) {
/// use dad_router::Module;
///
/// let module = Module::new(venue).tap(tap).bundle_safe(false).decoder(decoder);
/// # let _ = module;
/// # }
/// ```
#[non_exhaustive]
#[derive(Clone)]
pub struct Module {
    venue: &'static dyn Venue,
    tap: Option<Arc<dyn Tap>>,
    bundle_safe: bool,
    decoder: Option<&'static dyn Decode>,
    swap_calls: SwapCalls,
    experimental: bool,
    declined: Option<&'static str>,
}

impl Module {
    /// The module of `venue`: no tap, safe in a bundle, no decoder,
    /// stable.
    pub const fn new(venue: &'static dyn Venue) -> Module {
        Module {
            venue,
            tap: None,
            bundle_safe: true,
            decoder: None,
            swap_calls: SwapCalls {
                exact_in: &[],
                exact_out: &[],
                by_byte: &[],
                named: &[],
                stops: &[],
                unquoted: &[],
                surcharged: &[],
                unquoted_routes: &[],
                partner: None,
                shared: &[],
                waived: &[],
            },
            experimental: false,
            declined: None,
        }
    }

    /// **The module, experimental**: merged, off by default. A router
    /// starts with it only where `profile.experimental` names it.
    #[must_use]
    pub const fn experimental(mut self) -> Module {
        self.experimental = true;
        self
    }

    /// Whether it is experimental: off unless `profile.experimental`
    /// names it.
    pub fn is_experimental(&self) -> bool {
        self.experimental
    }

    /// **The module, of a venue it never routes, and why**: registered so
    /// that its program's accounts and trades are told apart (watched,
    /// decoded), its pools not opened, quoted or built by design (a
    /// program that refuses the `swap` program as its caller, a swap that
    /// carries a handle issued off chain). The self-check counts its
    /// trades and raises no alarm of it: none would ever go out, and none
    /// is for a person to act on.
    #[must_use]
    pub const fn declined(mut self, why: &'static str) -> Module {
        self.declined = Some(why);
        self
    }

    /// Why it never routes its venue, where it says so.
    pub fn declined_why(&self) -> Option<&'static str> {
        self.declined
    }

    /// **The module, with what it says of its program's swaps**
    /// ([`SwapCalls`]): the side each pins, which the self-check judges a
    /// fill on alone, and those its quote does not price, never judged.
    #[must_use]
    pub const fn swap_calls(mut self, calls: SwapCalls) -> Module {
        self.swap_calls = calls;
        self
    }

    /// What it says of its program's swaps.
    pub fn swap_calls_of(&self) -> SwapCalls {
        self.swap_calls
    }

    /// **The module, with `decoder` reading its trades**: what the
    /// self-check judges the module's quotes against. The decoder reads
    /// the venue's program ([`dad_venue::Info::program`]), or the router
    /// does not start.
    #[must_use]
    pub const fn decoder(mut self, decoder: &'static dyn Decode) -> Module {
        self.decoder = Some(decoder);
        self
    }

    pub fn decoded(&self) -> Option<&'static dyn Decode> {
        self.decoder
    }

    /// The module, with `tap` watching for it: this router's own.
    #[must_use]
    pub fn tap(mut self, tap: Arc<dyn Tap>) -> Module {
        self.tap = Some(tap);
        self
    }

    /// The module, safe in a bundle or not: a route through a venue that
    /// is not is left out of an answer asked for one.
    #[must_use]
    pub const fn bundle_safe(mut self, safe: bool) -> Module {
        self.bundle_safe = safe;
        self
    }

    pub fn venue(&self) -> &'static dyn Venue {
        self.venue
    }

    /// The module, its venue held through `venue` (an instance's
    /// allowlists, `crate::allow`).
    pub(crate) fn with_venue(mut self, venue: &'static dyn Venue) -> Module {
        self.venue = venue;
        self
    }

    pub fn tapped(&self) -> Option<&Arc<dyn Tap>> {
        self.tap.as_ref()
    }

    pub fn is_bundle_safe(&self) -> bool {
        self.bundle_safe
    }
}

impl fmt::Debug for Module {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Module")
            .field("venue", &self.venue.info().name)
            .field("tapped", &self.tap.is_some())
            .field("bundle_safe", &self.bundle_safe)
            .field("decoder", &self.decoder.map(|d| d.identity().name))
            .field("experimental", &self.experimental)
            .field("declined", &self.declined)
            .finish()
    }
}

/// The part of the ledger a tap is: fixed, at the bound of its first
/// report.
pub(crate) fn part_of(tap: &dyn Tap) -> PartSpec {
    let first = tap.report();
    PartSpec {
        name: first.name,
        tier: Tier::Fixed,
        bound: Bound::Bytes(first.bound),
    }
}

/// The figures of a tap's report the ledger was last told.
#[derive(Debug, Clone, Copy, Default)]
struct Told {
    entries: u64,
    bytes: u64,
    evicted: u64,
    evicted_bytes: u64,
    refused: u64,
}

/// **A tap and its part of the ledger**: what it reports is told to the
/// ledger as it changes ([`Tapped::sync`]).
pub(crate) struct Tapped {
    pub tap: Arc<dyn Tap>,
    part: PartId,
    told: Mutex<Told>,
}

/// The most refusals one pass tells the ledger.
const REFUSALS_A_PASS: u64 = 64;

fn entries(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

impl Tapped {
    pub fn new(tap: Arc<dyn Tap>, part: PartId) -> Tapped {
        Tapped {
            tap,
            part,
            told: Mutex::new(Told::default()),
        }
    }

    /// Tells `ledger` what the tap's report changed since the last time:
    /// what it forgot as evictions, what it took or let go besides, each
    /// refusal; then tells the tap to shrink if it holds more than its
    /// bound.
    pub fn sync(&self, ledger: &Ledger) {
        let r = self.tap.report();
        let mut told = self.told.lock().unwrap_or_else(PoisonError::into_inner);
        let (p, was) = (self.part, *told);
        let gone = r.evicted.saturating_sub(was.evicted);
        let gone_bytes = r.evicted_bytes.saturating_sub(was.evicted_bytes);
        if gone > 0 || gone_bytes > 0 {
            ledger.evicted(p, entries(gone), gone_bytes);
        }
        // What the ledger holds for the part once the evictions are taken
        // off, against what the tap says it holds.
        let (held, held_bytes) = (
            was.entries.saturating_sub(gone),
            was.bytes.saturating_sub(gone_bytes),
        );
        if r.entries > held {
            ledger.charge(p, entries(r.entries - held), 0);
        } else if r.entries < held {
            ledger.credit(p, entries(held - r.entries), 0);
        }
        if r.bytes > held_bytes {
            ledger.charge(p, 0, r.bytes - held_bytes);
        } else if r.bytes < held_bytes {
            ledger.credit(p, 0, held_bytes - r.bytes);
        }
        // A refusal must never happen: a few a pass are enough for
        // readiness to name the part, and the rest are told at the next.
        let refused = r.refused.saturating_sub(was.refused).min(REFUSALS_A_PASS);
        for _ in 0..refused {
            ledger.refused(p);
        }
        if let Some(slots) = r.oldest_slots {
            ledger.oldest(p, slots);
        }
        *told = Told {
            entries: r.entries,
            bytes: r.bytes,
            evicted: r.evicted,
            evicted_bytes: r.evicted_bytes,
            refused: was.refused + refused,
        };
        drop(told);
        if ledger.over(p) > 0 {
            self.tap.shrink(ledger.bound(p));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tap whose report the test sets, and that must not be told to
    /// shrink: its bytes stay under the bound.
    struct Counting {
        report: Mutex<PartReport>,
    }

    impl Tap for Counting {
        fn transaction(&self, _: &TxSeen) {}

        fn account(&self, _: &AccountWrite) {}

        fn report(&self) -> PartReport {
            *self.report.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn shrink(&self, to_bytes: u64) {
            panic!("the tap was told to shrink to {to_bytes}, under its bound");
        }
    }

    fn figures(entries: u64, bytes: u64, evicted: u64, evicted_bytes: u64) -> PartReport {
        PartReport {
            name: "tap.kept",
            tier: Tier::Fixed,
            entries,
            bytes,
            bound: 1 << 20,
            evicted,
            evicted_bytes,
            refused: 0,
            oldest_slots: None,
            reported: true,
        }
    }

    /// **What a tap forgot is told to the ledger as evictions.** A report
    /// that goes from three entries to two, two of them forgotten, leaves
    /// the ledger holding two entries and two evictions.
    #[test]
    fn a_taps_evictions_are_told_to_the_ledger() {
        let spec = PartSpec {
            name: "tap.kept",
            tier: Tier::Fixed,
            bound: Bound::Bytes(1 << 20),
        };
        let (ledger, ids) = Ledger::new(None, &[spec]).expect("the part");
        let tap = Arc::new(Counting {
            report: Mutex::new(figures(3, 30, 0, 0)),
        });
        let tapped = Tapped::new(tap.clone(), ids[0]);
        tapped.sync(&ledger);
        *tap.report.lock().unwrap_or_else(PoisonError::into_inner) = figures(2, 20, 2, 20);
        tapped.sync(&ledger);
        let report = ledger.report();
        let got = report.part("tap.kept").expect("the part");
        assert_eq!(got.entries, 2);
        assert_eq!(got.bytes, 20);
        assert_eq!(got.evicted, 2);
        assert_eq!(got.evicted_bytes, 20);
    }
}
