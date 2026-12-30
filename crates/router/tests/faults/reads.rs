//! **Faults of the node** while a hole is repaired: slow reads, a
//! provider limited for a while or for longer than a repair may stall,
//! reads and blocks that fail, a provider that restarts part way. Each
//! on a made-up node and on a played provider.

use std::collections::BTreeMap;
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dad_api::{Code, Warning};
use dad_source::{Abilities, Event, Gap, GapCause, Why};
use dad_source_replay::{Fault, Pace, Replay, Script};
use dad_testkit::curve::CurveSpec;
use dad_venue::Address;

use super::node::{hand, Counted, Hands};
use super::*;

/// The pools a hole leaves to be read again: a thousand, eleven reads.
const WIDE: u16 = 1_000;

fn wide(i: u16) -> Address {
    let mut a = [0x61; 32];
    a[..2].copy_from_slice(&i.to_le_bytes());
    CurveSpec::new(Address::new_from_array(a)).key()
}

/// Every account a repair reads again here: the pools and the wide ones.
/// Derived once: a thousand addresses take a loaded machine about a second,
/// and a test that derives them at each look looks once where the fault it
/// watches lasts as long.
fn every() -> &'static [Address] {
    static KEYS: LazyLock<Vec<Address>> = LazyLock::new(|| {
        let mut keys = pools();
        keys.extend((0..WIDE).map(wide));
        keys
    });
    &KEYS
}

/// The slots of the hole.
const HOLE: (u64, u64) = (FIRST + 11, FIRST + 20);

/// **The made-up chain of a repair**: the genesis and the wide pools at
/// [`FIRST`], ten slots; in the hole's slots the pools 0 to 3, and every
/// wide pool rewritten at its first; twenty slots after it. The events
/// before the hole, of it, and after it.
fn chain() -> (Vec<Event>, Vec<Event>, Vec<Event>) {
    let mut before = genesis();
    let insert = before.len() - 3;
    let born: Vec<Event> = (0..WIDE)
        .map(|i| write(wide(i), &curve(0, u64::from(i)), FIRST))
        .collect();
    before.splice(insert..insert, born);
    before.extend(slots(FIRST + 1, HOLE.0 - 1, |s| vec![(s % 4) as u8 + 4]));
    let mut hole: Vec<Event> = (0..WIDE)
        .map(|i| write(wide(i), &curve(0, HOLE.0 + u64::from(i)), HOLE.0))
        .collect();
    hole.extend(slots(HOLE.0, HOLE.1, |s| vec![(s % 4) as u8]));
    let after = slots(HOLE.1 + 1, HOLE.1 + 20, |s| vec![(s % 4) as u8 + 4]);
    (before, hole, after)
}

/// **A watch on the machine**: a thread that sleeps 10 ms over and over
/// and notes each time it slept past that, and when, which is how long
/// the machine left a thread that asked to run off its cores. A test that
/// accepts what only a machine standing still makes asks it how long the
/// machine stood still in the time that made it; stopped and joined when
/// dropped.
struct Sentinel {
    /// Each oversleep of a millisecond or more: when it ended, and how
    /// long it was.
    stood: Arc<std::sync::Mutex<Vec<(Instant, Duration)>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Sentinel {
    /// The time the sentinel asks to sleep.
    const NAP: Duration = Duration::from_millis(10);

    fn start() -> Sentinel {
        let stood = Arc::new(std::sync::Mutex::new(Vec::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let (stood, stop) = (stood.clone(), stop.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Acquire) {
                    let asked = Instant::now();
                    std::thread::sleep(Self::NAP);
                    let woke = Instant::now();
                    let over = woke.duration_since(asked).saturating_sub(Self::NAP);
                    if over >= Duration::from_millis(1) {
                        stood.lock().unwrap().push((woke, over));
                    }
                }
            })
        };
        Sentinel {
            stood,
            stop,
            thread: Some(thread),
        }
    }

    /// The longest the machine stood still for it within the last `span`:
    /// of each oversleep, the part of it in that time.
    fn longest_within(&self, span: Duration) -> Duration {
        let now = Instant::now();
        let from = now.checked_sub(span).unwrap_or(now);
        let stood = self.stood.lock().unwrap();
        stood
            .iter()
            .map(|&(woke, over)| {
                let began = woke.checked_sub(over).unwrap_or(woke).max(from);
                woke.min(now).saturating_duration_since(began)
            })
            .max()
            .unwrap_or_default()
    }
}

impl Drop for Sentinel {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// What a node that gives no blocks can do: a hole is read again.
fn no_blocks() -> Abilities {
    Abilities {
        blocks: false,
        ..abilities()
    }
}

/// **A made-up repair**: the chain before the hole followed and
/// settled; the stream closed over the hole; `fault` set on the node; the
/// stream back. The router, the test's side of the feed, and when the
/// stream came back.
fn repair(abilities: Abilities, fault: impl FnOnce(&Hands)) -> (Router, Hands, Instant) {
    let (before, hole, after) = chain();
    let (feed, hands) = hand(abilities);
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.all(before);
    settles_of(&router, &hands.node, every(), 20);
    hands.say(Event::Closed(Why::Ended));
    for e in hole {
        hands.lose(e);
    }
    fault(&hands);
    let back = Instant::now();
    hands.say(opened(2, None));
    hands.all(after);
    (router, hands, back)
}

/// **A played repair**: the chain recorded whole, the stream cut over
/// the hole, with `faults`; each event `step_us` after the last. Where
/// `clock_stops` names slots, the chain writes no clock in them: from the
/// hole to past a restart, a router asks the provider for the clock at
/// every turn, and so asks what a restarting provider waits to refuse
/// whether or not a repair is under way. No call answers until `least` were
/// out at once.
fn played(
    name: &str,
    faults: &[Fault],
    step_us: u64,
    clock_stops: Option<(u64, u64)>,
    least: u32,
) -> (
    Router,
    Arc<Counted<dad_source_replay::ReplayReader>>,
    Arc<Node>,
) {
    let (before, hole, after) = chain();
    let events: Vec<Event> = before
        .into_iter()
        .chain(hole)
        .chain(after)
        .filter(|e| match (e, clock_stops) {
            (Event::Account(w), Some((from, to))) => {
                w.key != CLOCK_SYSVAR || !(from..=to).contains(&w.slot)
            }
            _ => true,
        })
        .collect();
    let chain = truth(&events);
    let mut script = Script::new().with(Fault::Cut {
        after: HOLE.0 - 1,
        resume: HOLE.1 + 1,
    });
    for f in faults {
        script = script.with(f.clone());
    }
    let rec = recording(name, no_blocks(), &events, step_us, &BTreeMap::new());
    let (feed, reader) = Replay::new(rec)
        .script(script)
        .pace(Pace::Recorded {
            speed: NonZeroU32::MIN,
        })
        .start();
    let reader = Arc::new(Counted::new(reader, least));
    let router = start(Box::new(feed), reader.clone(), settings());
    (router, reader, chain)
}

/// Whether `code` was said at any look until `done` holds, `secs` at
/// most; and whether `done` came.
fn said_until(
    router: &Router,
    code: Code,
    secs: u64,
    mut done: impl FnMut() -> bool,
) -> (bool, bool) {
    let mut said = false;
    let came = within(secs, || {
        said |= says(router, code);
        done()
    });
    (said, came)
}

/// **Reads 5 s to first byte**: the repair reads eight calls at once and
/// ends; a slow node is never stalled. Red where the reads go one at a
/// time: one call out at once. No call answers until eight are out, so that
/// a machine slow to make them says nothing of the router.
#[test]
fn slow_reads_are_read_eight_at_a_time_and_the_repair_ends() {
    let (router, hands, _) = repair(no_blocks(), |h| {
        h.node.slow(Duration::from_millis(50));
        h.node.slow_until(8);
    });
    let (stalled, done) = said_until(&router, Code::RereadStalled, 20, || {
        differs_of(&router, &hands.node, every()).is_none()
    });
    assert!(done, "{:?}", differs_of(&router, &hands.node, every()));
    assert!(!stalled);
    assert!(
        hands.node.most_out() >= 8,
        "{} out at once",
        hands.node.most_out()
    );
    router.stop();

    let (router, reader, chain) = played(
        "slow",
        &[Fault::Slow {
            from: 0,
            calls: 100_000,
            delay: Duration::from_millis(50),
        }],
        200,
        None,
        8,
    );
    settles_of(&router, &chain, every(), 20);
    assert!(reader.most_out() >= 8, "{} out at once", reader.most_out());
    router.stop();
}

/// **429 for 105 s**: the repair waits as the provider asks and ends once
/// it answers, never stalled (105 s under 300, here 1.05 s under 3 s); a
/// key answered limited is asked again no sooner than the wait asked (here
/// 30 ms, between the first wait of a failure, 2.5 ms, and the longest,
/// 40 ms), and so not in a loop: at most eight calls each wait. While it
/// lasts, readiness's body says the repair's warm-up (`warming`) and warns
/// `node_failing`; once done, neither. Red where a failure is answered at
/// once (thousands of calls), where a limited answer waits the failures'
/// own backoff (a key asked again after 2.5 ms), where a repair is stalled
/// at its first failure, and where `warming` or `node_failing` is never
/// said.
///
/// Stalled is a time with no progress, and a machine that keeps the
/// router off its cores past the window makes one: `reread_stalled` is
/// never said, but where a [`Sentinel`] saw the machine stand still, in
/// the [`SHORT`] `stalled` before it was said, for that less the window
/// or longer (the window's own quiet and the machine's then add up to it);
/// a repair that truly stalls with the machine running is red. The waits
/// for the repair's end and for the quiet after it end at [`AT_LAST`].
#[test]
fn limited_for_105_s_is_never_stalled_and_never_asked_in_a_loop() {
    let window = Duration::from_millis(1_050);
    // Only a machine that stood still this long can stall the repair.
    let stood_still = SHORT.stalled.saturating_sub(window);
    let (router, hands, _) = repair(no_blocks(), |h| h.node.limited_for(window, 30));
    let watch = Sentinel::start();
    let (mut warming, mut failing) = (false, false);
    let mut stalled = None;
    let done = within(AT_LAST.as_secs(), || {
        let view = router.ready();
        if stalled.is_none() && view.reds.iter().any(|r| r.code == Code::RereadStalled) {
            stalled = Some(watch.longest_within(SHORT.stalled));
        }
        warming |= view
            .warming
            .is_some_and(|w| w.reread_done_to < w.covered_since);
        failing |= view.warnings.iter().any(|w| w.code == Warning::NodeFailing);
        differs_of(&router, &hands.node, every()).is_none()
    });
    assert!(done, "{:?}", differs_of(&router, &hands.node, every()));
    assert!(
        stalled.is_none_or(|stood| stood >= stood_still),
        "stalled, the machine standing still {stalled:?} at most"
    );
    drop(watch);
    assert!(warming, "warming was never said while the repair ran");
    assert!(failing, "node_failing was never said while reads failed");
    let soonest = hands.node.soonest_again();
    assert!(
        soonest.is_some_and(|d| d >= Duration::from_millis(30)),
        "a key answered limited asked again after {soonest:?}"
    );
    let limited = hands.node.limited();
    // Eight calls out, each waiting 30 ms: 35 rounds, and a margin.
    assert!(
        (8..=8 * 35 * 2).contains(&limited),
        "{limited} calls limited"
    );
    let quiet = || {
        let view = router.ready();
        view.warming.is_none() && !view.warnings.iter().any(|w| w.code == Warning::NodeFailing)
    };
    assert!(within(AT_LAST.as_secs(), quiet), "{:?}", router.ready());
    router.stop();

    let watch = Sentinel::start();
    let (router, _reader, chain) = played(
        "limited",
        &[Fault::Limited {
            from: 0,
            calls: 400,
            wait_ms: 10,
        }],
        200,
        None,
        0,
    );
    let mut stalled = None;
    let done = within(AT_LAST.as_secs(), || {
        if stalled.is_none() && says(&router, Code::RereadStalled) {
            stalled = Some(watch.longest_within(SHORT.stalled));
        }
        differs_of(&router, &chain, every()).is_none()
    });
    assert!(done, "{:?}", differs_of(&router, &chain, every()));
    // Its limited answers wait less, and for fewer calls, than the
    // made-up part's: the same machine still stalls it at most.
    assert!(
        stalled.is_none_or(|stood| stood >= stood_still),
        "stalled, the machine standing still {stalled:?} at most"
    );
    router.stop();
}

/// **`reread_stalled` both ways**: a provider limited for longer than a
/// repair may make no progress (4.5 s against 3 s) turns readiness red,
/// and once it answers, green, the repair done. Red without the rule: no
/// red at all.
#[test]
fn a_repair_with_no_progress_for_300_s_is_stalled_until_the_node_answers() {
    let window = Duration::from_millis(4_500);
    let (router, hands, back) = repair(no_blocks(), |h| h.node.limited_for(window, 40));
    assert!(within(10, || says(&router, Code::RereadStalled)));
    assert!(back.elapsed() >= SHORT.stalled, "{:?}", back.elapsed());
    assert!(within(10, || !says(&router, Code::RereadStalled)));
    settles_of(&router, &hands.node, every(), 20);
    router.stop();

    let (router, _reader, chain) = played(
        "stalled",
        &[Fault::Limited {
            from: 0,
            calls: 1_000,
            wait_ms: 40,
        }],
        200,
        None,
        0,
    );
    assert!(within(15, || says(&router, Code::RereadStalled)));
    assert!(within(15, || !says(&router, Code::RereadStalled)));
    settles_of(&router, &chain, every(), 20);
    router.stop();
}

/// **A read failing six times** is asked again until it is read: nothing
/// is lost. Red where a failed read is dropped: the repair never ends.
#[test]
fn reads_that_fail_six_times_are_asked_again() {
    let (router, hands, _) = repair(no_blocks(), |h| h.node.fail_next(6));
    settles_of(&router, &hands.node, every(), 20);
    assert!(counter(&router, "dad_router_repair_jobs_failed_total") >= 1);
    router.stop();

    // Played: the provider refuses six calls as it restarts; the clock
    // stops on the stream from the hole on, so that the router asks.
    let (router, _reader, chain) = played(
        "refused",
        &[Fault::Restart {
            after: HOLE.1 + 3,
            resume: HOLE.1 + 5,
            refused: 6,
        }],
        200,
        Some((HOLE.0, HOLE.1 + 5)),
        0,
    );
    settles_of(&router, &chain, every(), 20);
    router.stop();
}

/// **A block the node never gives** is asked three times, then the hole
/// is read again instead: nothing is lost. Red where the writer is not
/// told that the node gives blocks: no block is asked at all.
#[test]
fn a_block_the_node_never_gives_is_asked_three_times_then_read_again() {
    let (before, hole, after) = chain();
    let (feed, hands) = hand(abilities());
    let router = start(Box::new(feed), hands.node.clone(), settings());
    hands.all(before);
    settles_of(&router, &hands.node, every(), 20);
    for e in hole {
        hands.lose(e);
    }
    hands.node.lose_block(HOLE.0 + 3);
    hands.say(Event::Gap(Gap {
        last: HOLE.0 - 1,
        resume: HOLE.1 + 1,
        cause: GapCause::Announced,
    }));
    hands.all(after);
    settles_of(&router, &hands.node, every(), 20);
    assert!(counter(&router, "dad_router_repair_blocks_given_up_total") >= 1);
    assert!(counter(&router, "dad_router_repair_blocks_read_total") >= 1);
    assert_eq!(
        counter(&router, "dad_router_repairs_total{how=\"blocks\"}"),
        0
    );
    router.stop();
}

/// **A provider that restarts at 30 % of a repair**: the stream ends and
/// comes back, the node refuses what it is asked while down; the repair
/// goes on with the second hole, and loses nothing. Red where a failed
/// read is dropped.
#[test]
fn a_provider_that_restarts_during_a_repair_loses_nothing() {
    let (router, hands, _) = repair(no_blocks(), |h| {
        h.node.slow(Duration::from_millis(30));
        h.node.down_after(3, 12);
    });
    // At 30 %: three reads of eleven answered.
    assert!(within(20, || router.ctx.repairs.report().reads >= 300));
    let report = router.ctx.repairs.report();
    assert!(report.backlog > 0, "{report:?}");
    hands.say(Event::Closed(Why::Ended));
    let late = slots(HOLE.1 + 21, HOLE.1 + 25, |s| vec![(s % 4) as u8]);
    for e in late {
        hands.lose(e);
    }
    hands.say(opened(3, None));
    hands.all(slots(HOLE.1 + 26, HOLE.1 + 40, |s| vec![(s % 4) as u8 + 4]));
    settles_of(&router, &hands.node, every(), 20);
    assert!(counter(&router, "dad_router_gaps_total{cause=\"detached\"}") >= 2);
    router.stop();

    let (router, _reader, chain) = played(
        "restart",
        &[
            Fault::Slow {
                from: 0,
                calls: 100_000,
                delay: Duration::from_millis(30),
            },
            Fault::Restart {
                after: HOLE.1 + 4,
                resume: HOLE.1 + 8,
                refused: 12,
            },
        ],
        2_000,
        Some((HOLE.0, HOLE.1 + 8)),
        0,
    );
    settles_of(&router, &chain, every(), 20);
    router.stop();
}
