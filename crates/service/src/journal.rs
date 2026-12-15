//! **The quote journal**: the log's ring, where the router keeps the
//! record of every quote it answers ([`dad_router::Journal`]), one line a
//! quote, before the answer is given.
//!
//! - **It answers at once.** A record is taken, or refused when the ring
//!   is full, and never waited for on the serving thread: the router waits
//!   for room itself, on its own timer, 2 ms at most, then answers the
//!   quote 503 `log_behind` ([`dad_router::JOURNAL_WAIT`]).
//! - **Served quotes get room first.** The last [`QUOTE_ROOM`] bytes the
//!   ring has for requests are kept for them ([`dad_router::Journal::reserved`]): a
//!   refused quote's record is not offered there, it is dropped and
//!   counted, so a flood of refused quotes never makes a served one wait.
//! - **One line a quote.** The line is the quote's record: `/quote` writes
//!   no request line of its own beside it (`http.rs`).
//!
//! A line is the event `quote`, its `quoteId`, then: `kind` (`quote`, a
//! quote request; `build`, the quote of a pair a build made; `stream`, a
//! live quote priced again), `status`, the two mints, the mode and the
//! amount asked; for a served quote what goes in and out, the threshold,
//! the trade's fee in bps and its impact with what it was measured
//! against, the flags, then each step (`steps`, in order, a route after
//! the other, each its share where there are two): its pool, venue,
//! amounts, fee in bps and the slot of the state it was priced on; for a
//! refused one its `code`; then the newest slot held, the pool quotes
//! spent and whether the route memo answered, and the microseconds.

use dad_api::Code;
use dad_router::{Behind, Record as Quote};
use dad_search::route::Flags;
use dad_venue::Mode;

use crate::log::{Level, Log, Record, Value};

/// **The ring's room kept for served quotes**: the last this many bytes
/// of what requests' records may take.
pub const QUOTE_ROOM: u64 = 1 << 20;

/// **The router's journal**: the service's log.
pub struct Journal {
    log: Log,
    /// The venues' names, by their place in the registry.
    venues: Vec<&'static str>,
}

impl Journal {
    /// The journal of `log`, for a router of the venues `venues`.
    pub fn new(log: Log, venues: Vec<&'static str>) -> Journal {
        Journal { log, venues }
    }
}

impl dad_router::Journal for Journal {
    fn keep(&self, record: &Quote) -> Result<(), Behind> {
        self.log
            .request_now(line(record, &self.venues))
            .map_err(|crate::log::Behind| Behind)
    }

    fn reserved(&self) -> bool {
        self.log.within(QUOTE_ROOM)
    }
}

const fn mode(mode: Mode) -> &'static str {
    match mode {
        Mode::ExactIn => "ExactIn",
        Mode::ExactOut => "ExactOut",
    }
}

/// **The line of a quote's record**: see [the module](self).
pub fn line(quote: &Quote, venues: &[&'static str]) -> Record {
    let ask = &quote.ask;
    let status = match &quote.answer {
        Ok(_) => 200,
        Err(none) => Code::of_answer(none).status(),
    };
    let mut r = Record::new(Level::Info, "quote").quote_id(quote.quote_id);
    r.push("kind", Value::Word(quote.kind.label()));
    r.push("status", Value::U64(u64::from(status)));
    r.push("input", Value::Address(ask.input));
    r.push("output", Value::Address(ask.output));
    r.push("mode", Value::Word(mode(ask.mode)));
    r.push("amount", Value::U64(ask.amount));
    match &quote.answer {
        Ok(found) => {
            r.push("in", Value::U64(found.amount_in));
            r.push("out", Value::U64(found.amount_out));
            r.push("threshold", Value::U64(found.threshold));
            r.push("fee_bps", Value::U64(u64::from(found.measured.fee_bps)));
            if let Some(impact) = found.measured.impact {
                r.push("impact_bps", Value::U64(u64::from(impact.bps)));
                r.push("against", Value::Word(impact.against.label()));
            }
            if found.flags != Flags::NONE {
                r.push("flags", Value::List);
                for (flag, label) in Flags::ALL.iter().zip(Flags::LABELS) {
                    if found.flags.has(*flag) {
                        r.push("", Value::Word(label));
                    }
                }
                r.push("", Value::End);
            }
            let split = found.routes.len() > 1;
            r.push("steps", Value::List);
            for route in found.routes.iter() {
                for (at, step) in route.steps.iter().enumerate() {
                    r.push("", Value::Object);
                    if split && at == 0 {
                        r.push("share_bps", Value::U64(u64::from(route.share_bps)));
                    }
                    let venue = venues.get(usize::from(step.venue.0)).copied().unwrap_or("");
                    r.push("pool", Value::Address(step.pool));
                    r.push("venue", Value::Word(venue));
                    r.push("in", Value::U64(step.amount_in));
                    r.push("out", Value::U64(step.amount_out));
                    r.push("fee_bps", Value::U64(u64::from(Quote::step_fee_bps(step))));
                    r.push("state_slot", Value::U64(step.state_slot));
                    r.push("", Value::End);
                }
            }
            r.push("", Value::End);
            r.push("quotes", Value::U64(u64::from(found.spent.quotes)));
            r.push("memo", Value::Bool(found.spent.memo));
        }
        Err(none) => r.push("code", Value::Word(Code::of_answer(none).code())),
    }
    r.push("head", Value::U64(quote.head));
    r.push("us", Value::U64(quote.micros));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The settings by default, every request's record kept: what these
    /// tests read.
    fn quoting() -> dad_router::Settings {
        let mut settings = dad_router::Settings::default();
        settings.log.quotes = dad_router::settings::LogQuotes::All;
        settings
    }

    use std::time::{Duration, Instant};

    use dad_router::{Journal as _, Kind};
    use dad_search::guard::Limits;
    use dad_search::route::{Ask, NoAnswer, VenueSet};
    use dad_venue::Address;

    use crate::log::tests::Gate;
    use crate::log::{json, Scrub, RESERVE};

    const A: Address = Address::new_from_array([1; 32]);
    const B: Address = Address::new_from_array([2; 32]);

    fn refused(id: u64) -> Quote {
        Quote {
            kind: Kind::Quote,
            quote_id: id,
            ask: Ask {
                input: A,
                output: B,
                amount: 1_000,
                mode: Mode::ExactIn,
                slippage_bps: 50,
                max_steps: 3,
                venues: VenueSet::ALL,
                split: false,
                deposit: None,
                reserve_keys: 0,
                limits: Limits::DEFAULT,
                work: 1_024,
                until: None,
                sample_deep: false,
            },
            answer: Err(NoAnswer::NoRoute),
            head: 77,
            micros: 12,
        }
    }

    /// The bytes one quote's line holds in the ring.
    fn block() -> u64 {
        line(&refused(1), &[]).bytes()
    }

    /// A journal on a log whose output is stuck, with `room` bytes for
    /// requests' records beside the events' reserve, a request waiting
    /// `wait` for room where it waits.
    fn stuck(room: u64, wait: Duration) -> (Journal, Log, Gate) {
        let gate = Gate::closed();
        let log =
            Log::with(&quoting(), Box::new(gate.clone()), RESERVE + room, wait).expect("the log");
        (Journal::new(log.clone(), Vec::new()), log, gate)
    }

    /// **A full journal answers at once, and never blocks**: on a ring
    /// whose output is stuck and whose requests wait two seconds for room,
    /// each record past the room is refused within a few milliseconds.
    #[test]
    fn a_full_journal_answers_at_once_and_never_blocks() {
        let (journal, log, gate) = stuck(4 * block(), Duration::from_secs(2));
        let mut kept = 0;
        while journal.keep(&refused(kept + 1)).is_ok() {
            kept += 1;
            assert!(kept < 1_000, "the ring never filled");
        }
        assert!(kept >= 4, "{kept}");
        for n in 0..20 {
            let asked = Instant::now();
            assert_eq!(journal.keep(&refused(10_000 + n)), Err(Behind));
            let took = asked.elapsed();
            assert!(took < Duration::from_millis(100), "{took:?}");
        }
        gate.open();
        log.stop();
    }

    /// **The last of the ring is kept for served quotes**: until only
    /// [`QUOTE_ROOM`] is left the journal is not `reserved`; then it is,
    /// and a served quote's record is still taken in that room, up to its
    /// end.
    #[test]
    fn the_last_room_of_the_ring_is_kept_for_served_quotes() {
        let (journal, log, gate) = stuck(QUOTE_ROOM + 8 * block(), Duration::ZERO);
        assert!(!journal.reserved());
        let mut kept = 0;
        while !journal.reserved() {
            assert!(journal.keep(&refused(kept + 1)).is_ok());
            kept += 1;
            assert!(kept < 100, "never reserved");
        }
        assert!((7..=9).contains(&kept), "{kept}");
        let mut served = 0;
        while journal.keep(&refused(1_000 + served)).is_ok() {
            served += 1;
        }
        let room = QUOTE_ROOM / block();
        assert!(served >= room.saturating_sub(1), "{served} of {room}");
        gate.open();
        log.stop();
    }

    /// A refused quote's line: its id, kind, status, mints, mode, amount,
    /// code, head and time.
    #[test]
    fn a_refused_quote_is_one_line_with_its_code() {
        let mut text = String::new();
        json(&line(&refused(0xab), &[]), &Scrub::default(), &mut text);
        let want = format!(
            "\"event\":\"quote\",\"quoteId\":\"00000000000000ab\",\"kind\":\"quote\",\"status\":404,\
             \"input\":\"{A}\",\"output\":\"{B}\",\"mode\":\"ExactIn\",\"amount\":1000,\
             \"code\":\"no_pool\",\"head\":77,\"us\":12}}"
        );
        assert!(text.ends_with(&want), "{text}");
    }
}
