//! The pacer's lanes and its gate, as functions of time.

use std::num::NonZeroU32;
use std::time::{Duration, Instant};

use dad_source::pacer::{
    backoff, limited_wait, Pacer, Shut, ATTEMPTS, DEBT_LEAST, LIMITED_MOST, YIELD,
};

fn rate(n: u32) -> NonZeroU32 {
    NonZeroU32::new(n).expect("a rate")
}

fn ns(n: u64) -> Duration {
    Duration::from_nanos(n)
}

/// A call at 120 a second: 8,333,333.3 ns, rounded up.
const CALL_120: u64 = 8_333_334;

#[test]
fn an_immediate_call_never_waits_and_goes_a_second_into_debt() {
    let t0 = Instant::now();
    let mut pacer = Pacer::new(rate(120), t0);
    for i in 0..120 {
        assert_eq!(
            pacer.background(t0),
            Ok(()),
            "background call {i} of a full bucket"
        );
    }
    assert_eq!(
        pacer.background(t0),
        Err(t0 + ns(CALL_120)),
        "the 121st waits for a call"
    );
    // The bucket is empty: an immediate call goes all the same, at once,
    // a second of calls into debt.
    for i in 0..120 {
        assert_eq!(
            pacer.immediate(t0),
            Ok(()),
            "immediate call {i} of an empty bucket"
        );
    }
    assert_eq!(pacer.balance(t0), -120);
    assert_eq!(
        pacer.immediate(t0),
        Err(Shut::Spent {
            until: t0 + ns(CALL_120)
        }),
        "past a second of debt"
    );
    assert_eq!(
        pacer.immediate(t0 + ns(CALL_120 - 1)),
        Err(Shut::Spent {
            until: t0 + ns(CALL_120)
        })
    );
    assert_eq!(pacer.immediate(t0 + ns(CALL_120)), Ok(()));
}

/// **At a few calls a second, a request still has its few calls.** One
/// call a second lends one call of debt by the rate alone: a request
/// that read once had nothing left for the lookup after it. Four calls
/// go at once, the fifth a call later; a background call waits until
/// the debt is paid and a call is in the bucket.
#[test]
fn at_one_call_a_second_an_immediate_call_goes_four_calls_into_debt() {
    let t0 = Instant::now();
    let second = Duration::from_secs(1);
    let mut pacer = Pacer::new(rate(1), t0);
    assert_eq!(pacer.background(t0), Ok(()), "the bucket's one call");
    for i in 0..DEBT_LEAST {
        assert_eq!(pacer.immediate(t0), Ok(()), "immediate call {i}");
    }
    assert_eq!(pacer.balance(t0), -4);
    assert_eq!(
        pacer.immediate(t0),
        Err(Shut::Spent { until: t0 + second }),
        "past four calls of debt"
    );
    assert_eq!(pacer.background(t0), Err(t0 + 5 * second));
    assert_eq!(pacer.immediate(t0 + second), Ok(()));
}

#[test]
fn a_background_call_waits_for_a_whole_call_and_gives_way_to_an_immediate_one() {
    let t0 = Instant::now();
    let mut pacer = Pacer::new(rate(120), t0);
    for _ in 0..240 {
        assert_eq!(pacer.immediate(t0), Ok(()));
    }
    // From 120 calls in debt to one in the bucket: 121 calls at 120 a
    // second, after the immediate calls' 100 ms.
    let at = t0 + ns((121 * 1_000_000_000_u64).div_ceil(120));
    assert!(at > t0 + YIELD);
    assert_eq!(pacer.background(t0), Err(at));
    assert_eq!(pacer.background(at - ns(1)), Err(at));
    assert_eq!(pacer.background(at), Ok(()));

    // A full bucket less one call, then an immediate call that finds it
    // short: the background lane waits 100 ms, not the 2 ms of its calls.
    let mut pacer = Pacer::new(rate(1000), t0);
    for _ in 0..1000 {
        assert_eq!(pacer.background(t0), Ok(()));
    }
    assert_eq!(pacer.immediate(t0), Ok(()));
    assert_eq!(
        pacer.background(t0 + Duration::from_millis(2)),
        Err(t0 + YIELD)
    );
    assert_eq!(pacer.background(t0 + YIELD - ns(1)), Err(t0 + YIELD));
    assert_eq!(pacer.background(t0 + YIELD), Ok(()));
    // An immediate call that finds the bucket holding calls makes no one
    // wait.
    let t1 = t0 + Duration::from_secs(5);
    assert_eq!(pacer.immediate(t1), Ok(()));
    assert_eq!(pacer.background(t1), Ok(()));
}

#[test]
fn a_limited_answer_closes_both_lanes_for_the_wait_it_asks() {
    let t0 = Instant::now();
    let mut pacer = Pacer::new(rate(120), t0);
    let until = t0 + Duration::from_secs(2);
    pacer.limited(t0, Duration::from_secs(2));
    pacer.limited(t0 + Duration::from_millis(500), Duration::from_millis(100));
    assert_eq!(
        pacer.closed(t0),
        Some(until),
        "a shorter wait shortens nothing"
    );
    let t1 = t0 + Duration::from_secs(1);
    assert_eq!(pacer.immediate(t1), Err(Shut::Closed { until }));
    assert_eq!(pacer.background(t1), Err(until));
    assert_eq!(pacer.immediate(until - ns(1)), Err(Shut::Closed { until }));
    assert_eq!(pacer.closed(until), None);
    // It reopens with one call: the immediate call takes it, and the
    // background one waits a call's time.
    assert_eq!(pacer.immediate(until), Ok(()));
    assert_eq!(pacer.background(until), Err(until + ns(CALL_120)));
    assert_eq!(pacer.background(until + ns(CALL_120)), Ok(()));
}

#[test]
fn the_bucket_holds_a_second_of_calls_and_a_call_given_back_is_there_again() {
    let t0 = Instant::now();
    let mut pacer = Pacer::new(rate(120), t0);
    assert_eq!(
        pacer.balance(t0 + Duration::from_secs(60)),
        120,
        "a minute idle is a second of calls"
    );
    let t1 = t0 + Duration::from_secs(60);
    for _ in 0..120 {
        assert_eq!(pacer.background(t1), Ok(()));
    }
    assert!(pacer.background(t1).is_err());
    pacer.give_back(t1);
    assert_eq!(pacer.background(t1), Ok(()));
    pacer.give_back(t1);
    pacer.give_back(t1);
    assert_eq!(pacer.balance(t1), 2);
    // Half a second fills 60.
    assert_eq!(pacer.balance(t1 + Duration::from_millis(500)), 62);
    // A time before the pacer's own fills nothing and takes nothing.
    assert_eq!(pacer.balance(t0), 62);
    let mut full = Pacer::new(rate(1), t1);
    full.give_back(t1);
    assert_eq!(full.balance(t1), 1, "never past a second of calls");
}

#[test]
fn a_limited_answer_waits_as_asked_and_a_background_block_is_asked_six_times() {
    assert_eq!(
        limited_wait(Some(1500), Some(7)),
        Duration::from_millis(1500)
    );
    assert_eq!(limited_wait(None, Some(3)), Duration::from_secs(3));
    assert_eq!(limited_wait(None, None), Duration::from_secs(1));
    // Never longer than the longest backoff, whatever is asked.
    assert_eq!(LIMITED_MOST, Duration::from_secs(4));
    assert_eq!(limited_wait(None, Some(7)), LIMITED_MOST);
    assert_eq!(limited_wait(Some(4001), None), LIMITED_MOST);
    let waits: Vec<_> = (0..=ATTEMPTS).map(backoff).collect();
    let ms = |n| Some(Duration::from_millis(n));
    assert_eq!(
        waits,
        [ms(0), ms(250), ms(500), ms(1000), ms(2000), ms(4000), None]
    );
    assert_eq!(backoff(100), None);
}

/// A provider may send any number a header carries: a wait the clock
/// cannot hold, or a year, closes the pacer for the longest backoff and no
/// panic.
#[test]
fn any_wait_a_provider_asks_closes_the_pacer_for_four_seconds_at_most() {
    let t0 = Instant::now();
    let most = t0 + LIMITED_MOST;
    for asked in [
        limited_wait(None, Some(10_000_000_000_000_000_000)),
        limited_wait(Some(u64::MAX), None),
        Duration::from_secs(86_400 * 365),
        Duration::MAX,
    ] {
        let mut pacer = Pacer::new(rate(120), t0);
        pacer.limited(t0, asked);
        assert_eq!(pacer.closed(t0), Some(most), "{asked:?}");
        assert_eq!(
            pacer.immediate(most - ns(1)),
            Err(Shut::Closed { until: most })
        );
        assert_eq!(pacer.background(most - ns(1)), Err(most));
        assert_eq!(pacer.immediate(most), Ok(()));
    }
}

/// An immediate call that takes the last whole call goes into no debt,
/// and makes no background call wait past the bucket.
#[test]
fn an_immediate_call_that_takes_the_last_call_makes_nobody_yield() {
    let t0 = Instant::now();
    let mut pacer = Pacer::new(rate(120), t0);
    for _ in 0..119 {
        assert_eq!(pacer.background(t0), Ok(()));
    }
    assert_eq!(pacer.immediate(t0), Ok(()));
    assert_eq!(pacer.balance(t0), 0);
    assert_eq!(
        pacer.background(t0),
        Err(t0 + ns(CALL_120)),
        "one call's time, not 100 ms"
    );
    assert_eq!(pacer.background(t0 + ns(CALL_120)), Ok(()));
}

/// After a limited answer the bucket holds one call until the wait ends:
/// the calls that waited go at the rate, not a second of them at once.
#[test]
fn a_pacer_reopens_with_one_call_and_goes_at_the_rate() {
    let t0 = Instant::now();
    let mut pacer = Pacer::new(rate(120), t0);
    pacer.limited(t0, LIMITED_MOST);
    let open = t0 + LIMITED_MOST;
    assert_eq!(
        pacer.balance(open - ns(1)),
        1,
        "nothing fills while it is closed"
    );
    assert_eq!(pacer.background(open), Ok(()));
    assert_eq!(
        pacer.background(open),
        Err(open + ns(CALL_120)),
        "the next at the rate"
    );
    assert_eq!(pacer.background(open + ns(CALL_120)), Ok(()));
    // A debt is kept through the wait, never forgiven.
    let mut pacer = Pacer::new(rate(120), t0);
    for _ in 0..130 {
        assert_eq!(pacer.immediate(t0), Ok(()));
    }
    pacer.limited(t0, Duration::from_secs(1));
    assert_eq!(pacer.balance(t0 + Duration::from_secs(1)), -10);
}

/// A provider that answers every call 50 ms later with "limited, wait
/// 60 s", and a background caller that asks whenever it may: what goes in
/// a minute.
#[test]
fn a_provider_limited_for_good_gets_a_few_calls_each_four_seconds() {
    let t0 = Instant::now();
    let mut pacer = Pacer::new(rate(120), t0);
    let mut answers: Vec<Instant> = Vec::new();
    let (mut calls, mut after_first_second, mut now) = (0u32, 0u32, t0);
    let end = t0 + Duration::from_secs(60);
    while now < end {
        answers.retain(|&at| {
            let due = at <= now;
            if due {
                pacer.limited(at, Duration::from_secs(60));
            }
            !due
        });
        match pacer.background(now) {
            Ok(()) => {
                calls += 1;
                if now > t0 + Duration::from_secs(1) {
                    after_first_second += 1;
                }
                answers.push(now + Duration::from_millis(50));
            }
            Err(at) => {
                now = answers
                    .iter()
                    .copied()
                    .fold(at, Instant::min)
                    .max(now + ns(1))
            }
        }
    }
    // The first second: the full bucket at once, before the first answer.
    // Then, each time the pacer reopens, one call and five more at the
    // rate while the first answer is on its way: 6 a cycle of about 4.1 s.
    assert_eq!((calls, after_first_second), (209, 84));
}
