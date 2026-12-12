//! **How long a call takes**, with the clock of the standard library.
//!
//! A call is timed many times and the times are sorted: the median says
//! what the call costs, the 99th percentile what it costs when the
//! machine is busy with something else. The mean is kept next to them for
//! a call whose time depends on its input.
//!
//! A call shorter than [`SAMPLE_LEAST`] is timed in batches, because
//! reading the clock twice costs as much as the call: a sample is then
//! the mean of a batch, and its percentiles are of batches. What the two
//! clock reads cost is measured first and taken off every sample.
//!
//! Nothing here is asserted about a machine's speed. What a test holds is
//! the rule that sizes a batch ([`batch_for`]) and what any clock
//! guarantees: a call that sleeps takes at least its sleep.

use std::hint::black_box;
use std::time::{Duration, Instant};

/// The shortest sample: below it the clock is most of what is measured.
pub const SAMPLE_LEAST: Duration = Duration::from_micros(1);

/// The most calls a batch has.
pub const BATCH_MOST: u32 = 10_000;

/// The most samples one timing keeps.
pub const SAMPLES_MOST: usize = 200_000;

/// The fewest samples a percentile is read from.
pub const SAMPLES_LEAST: usize = 200;

/// The short runs a call's time is first read from, and the calls of each.
const PROBES: usize = 7;
const PROBE_CALLS: u32 = 8;

/// What timing a call found, in nanoseconds a call.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Timing {
    pub median: f64,
    /// The mean of the samples: what a call costs on average, where its
    /// time depends on its input. A busy machine moves it; read it next
    /// to the median.
    pub mean: f64,
    pub p90: f64,
    pub p99: f64,
}

impl Timing {
    /// The timing of `samples`, which are not empty.
    fn of(mut samples: Vec<f64>) -> Timing {
        samples.sort_by(f64::total_cmp);
        Timing {
            median: quantile(&samples, 0.5),
            mean: samples.iter().sum::<f64>() / samples.len() as f64,
            p90: quantile(&samples, 0.90),
            p99: quantile(&samples, 0.99),
        }
    }
}

/// The value at `quantile` of `sorted`, which is not empty.
pub fn quantile(sorted: &[f64], quantile: f64) -> f64 {
    let last = sorted.len().saturating_sub(1);
    let at = (quantile * last as f64).round() as usize;
    sorted.get(at.min(last)).copied().unwrap_or(f64::NAN)
}

/// The median of `values`.
pub fn median(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    quantile(&sorted, 0.5)
}

/// **The least of `values`**: of an operation's rounds, the median of the
/// one nothing else on the machine slowed. Whatever runs beside a timing
/// only adds to it, so the least round is the closest to the call's own
/// time, and a call that got dearer is dearer in it too. `NaN` for none.
pub fn least(values: &[f64]) -> f64 {
    values
        .iter()
        .copied()
        .filter(|value| !value.is_nan())
        .reduce(f64::min)
        .unwrap_or(f64::NAN)
}

/// **What reading the clock around a sample costs**, in nanoseconds: the
/// median of many empty samples.
pub fn clock_cost() -> f64 {
    let mut samples: Vec<f64> = (0..20_000)
        .map(|_| {
            let start = Instant::now();
            black_box(());
            start.elapsed().as_nanos() as f64
        })
        .collect();
    samples.sort_by(f64::total_cmp);
    quantile(&samples, 0.5)
}

/// **How many calls a sample has**, for a call of `one` nanoseconds: as
/// many as make the sample last [`SAMPLE_LEAST`], one for a call that
/// lasts as long by itself, and never more than [`BATCH_MOST`]. A time
/// that is not a number sizes a batch of one.
pub fn batch_for(one: f64) -> u32 {
    let least = SAMPLE_LEAST.as_nanos() as f64;
    if one.is_nan() || one >= least {
        return 1;
    }
    if one <= 0.0 {
        return BATCH_MOST;
    }
    (least / one).ceil().min(f64::from(BATCH_MOST)) as u32
}

/// What one call takes, in nanoseconds: the fastest of a few short runs.
/// Whatever interrupts a run makes it slower and never faster, so the
/// fastest run is the one nothing interrupted.
fn fastest(call: &mut dyn FnMut()) -> f64 {
    (0..PROBES)
        .map(|_| {
            let start = Instant::now();
            for _ in 0..PROBE_CALLS {
                call();
            }
            start.elapsed().as_nanos() as f64 / f64::from(PROBE_CALLS)
        })
        .fold(f64::INFINITY, f64::min)
}

/// **Times `call` for about `budget`**, after warming it for a fifth of
/// that. `clock` is what [`clock_cost`] measured.
pub fn time(call: &mut dyn FnMut(), budget: Duration, clock: f64) -> Timing {
    // Warm: the caches, the branch predictor, the allocator's free lists.
    let warm = Instant::now();
    let mut calls = 0u64;
    while calls < 16 || warm.elapsed() < budget / 5 {
        call();
        calls += 1;
    }
    let batch = batch_for(fastest(call));

    let mut samples = Vec::with_capacity(4_096);
    let started = Instant::now();
    while samples.len() < SAMPLES_LEAST
        || (started.elapsed() < budget && samples.len() < SAMPLES_MOST)
    {
        let start = Instant::now();
        for _ in 0..batch {
            call();
        }
        let took = start.elapsed().as_nanos() as f64;
        samples.push((took - clock).max(0.0) / f64::from(batch));
    }
    Timing::of(samples)
}

/// The calls a prepared call is warmed with before it is timed.
const WARM_CALLS: usize = 16;

/// **Times `call` on what `prepare` makes for it, a new one for every
/// call**: a call that is only itself the first time, such as the first
/// quote of a pool just opened. What `prepare` takes is not timed, and is
/// not taken from `budget` either. Every call is a sample of its own, so
/// the call must last [`SAMPLE_LEAST`] or more for its time to mean
/// anything.
pub fn time_prepared<T>(
    prepare: &mut dyn FnMut() -> T,
    call: &mut dyn FnMut(T),
    budget: Duration,
    clock: f64,
) -> Timing {
    let origin = Instant::now();
    let mut now = || origin.elapsed().as_nanos() as u64;
    time_prepared_on(&mut now, prepare, call, budget, clock)
}

/// [`time_prepared`] on a clock that is handed in: `now` answers the
/// nanoseconds since a moment of its own. The clock is read twice a
/// sample, right before the call and right after it, and nowhere else.
fn time_prepared_on<T>(
    now: &mut dyn FnMut() -> u64,
    prepare: &mut dyn FnMut() -> T,
    call: &mut dyn FnMut(T),
    budget: Duration,
    clock: f64,
) -> Timing {
    for _ in 0..WARM_CALLS {
        call(prepare());
    }
    let budget = budget.as_nanos();
    let mut samples = Vec::with_capacity(4_096);
    let mut timed = 0u128;
    while samples.len() < SAMPLES_LEAST || (timed < budget && samples.len() < SAMPLES_MOST) {
        let prepared = prepare();
        let start = now();
        call(prepared);
        let took = now().saturating_sub(start);
        timed += u128::from(took);
        samples.push((took as f64 - clock).max(0.0));
    }
    Timing::of(samples)
}

/// **A fixed piece of work that says how fast the machine runs now**: a
/// walk of a random ring of [`CANARY_SLOTS`] places (a processor's own
/// cache, each step waiting on the last) and a chain of products, timed
/// together. On a quiet machine it takes the same every time. On a shared
/// one it takes longer while another tenant has the core's other half or
/// its caches, which the thread's own clocks do not show: a round timed
/// right after a slow canary was timed on a slowed machine.
pub struct Canary {
    ring: Vec<u32>,
}

/// The places of the canary's ring: a quarter of a mebibyte.
pub const CANARY_SLOTS: usize = 1 << 16;

/// The steps of the canary's walk, and of its chain of products.
const CANARY_STEPS: u32 = 4_096;
const CANARY_PRODUCTS: u64 = 8_192;

impl Canary {
    /// A ring through every place once, in an order drawn from a fixed
    /// seed (Sattolo's shuffle: one cycle).
    pub fn new() -> Canary {
        let mut ring: Vec<u32> = (0..CANARY_SLOTS as u32).collect();
        let mut state = 0x2545_f491_4f6c_dd1du64;
        for at in (1..ring.len()).rev() {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let other = (state % at as u64) as usize;
            ring.swap(at, other);
        }
        Canary { ring }
    }

    /// Nanoseconds the work took this time, done once before untimed: the
    /// call timed before it left its own data in the caches, and the
    /// ring's way back into them is that call's, not the machine's speed.
    pub fn time(&self) -> f64 {
        self.work();
        let started = Instant::now();
        self.work();
        started.elapsed().as_nanos() as f64
    }

    /// The walk and the products.
    fn work(&self) {
        let mut at = 0u32;
        for _ in 0..CANARY_STEPS {
            at = self.ring[at as usize];
        }
        let mut product = u64::from(black_box(at)) | 1;
        for step in 0..CANARY_PRODUCTS {
            product = black_box(product.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ step);
        }
        black_box(product);
    }
}

impl Default for Canary {
    fn default() -> Canary {
        Canary::new()
    }
}

/// **How much of its time a thread was on a processor.** A benchmark
/// does nothing but compute: where its thread ran for less than all of
/// the time, the machine was busy with something else, and what was read
/// meanwhile is that much less a measurement. The spread of the rounds
/// does not show it: a machine busy the whole time is slow evenly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnProcessor {
    /// Nanoseconds this thread ran.
    ran: u64,
    /// Nanoseconds it was ready to run and waited for a processor.
    waited: u64,
}

impl OnProcessor {
    /// What the system says of this thread so far. `None` where it does
    /// not say: the file is Linux's.
    pub fn now() -> Option<OnProcessor> {
        let text = std::fs::read_to_string("/proc/thread-self/schedstat").ok()?;
        OnProcessor::read(&text)
    }

    /// The first two numbers of the file: the time run, the time waited.
    fn read(text: &str) -> Option<OnProcessor> {
        let mut words = text.split_whitespace();
        Some(OnProcessor {
            ran: words.next()?.parse().ok()?,
            waited: words.next()?.parse().ok()?,
        })
    }

    /// The nanoseconds this thread was ready to run and waited for a
    /// processor since `earlier`: another thread had it.
    pub fn waited_since(&self, earlier: &OnProcessor) -> u64 {
        self.waited.saturating_sub(earlier.waited)
    }

    /// The shares of `wall` this thread ran and waited since `earlier`,
    /// from 0 to 1 each.
    pub fn shares_since(&self, earlier: &OnProcessor, wall: Duration) -> (f64, f64) {
        let wall = wall.as_nanos().max(1) as f64;
        let share = |now: u64, then: u64| (now.saturating_sub(then) as f64 / wall).min(1.0);
        (
            share(self.ran, earlier.ran),
            share(self.waited, earlier.waited),
        )
    }
}

/// A time in nanoseconds, written in the unit a budget is stated in:
/// microseconds, with the digits a nanosecond needs.
pub fn micros(nanos: f64) -> String {
    let micros = nanos / 1_000.0;
    if micros >= 100.0 {
        format!("{micros:.0}")
    } else if micros >= 10.0 {
        format!("{micros:.1}")
    } else if micros >= 1.0 {
        format!("{micros:.2}")
    } else {
        format!("{micros:.3}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_quantile_is_a_value_of_the_list() {
        let sorted = [1.0, 2.0, 3.0, 4.0, 100.0];
        assert_eq!(quantile(&sorted, 0.0), 1.0);
        assert_eq!(quantile(&sorted, 0.5), 3.0);
        assert_eq!(quantile(&sorted, 0.99), 100.0);
        assert_eq!(quantile(&sorted, 1.0), 100.0);
        assert_eq!(quantile(&[7.0], 0.99), 7.0);
        assert!(quantile(&[], 0.5).is_nan());
        assert_eq!(median(&[9.0, 1.0, 5.0]), 5.0);
        assert_eq!(least(&[9.0, 1.5, 5.0]), 1.5);
        assert_eq!(least(&[f64::NAN, 4.0]), 4.0);
        assert!(least(&[]).is_nan());
        let timing = Timing::of(vec![5.0, 1.0, 3.0]);
        assert_eq!((timing.median, timing.mean, timing.p99), (3.0, 3.0, 5.0));
        let timing = Timing::of((0..=10).rev().map(f64::from).collect());
        assert_eq!(timing.p90, 9.0);
    }

    /// **A batch lasts a microsecond or is one call**, whatever the
    /// machine does meanwhile: the rule is arithmetic.
    #[test]
    fn a_batch_lasts_a_microsecond_or_is_one_call() {
        // A call of a microsecond or more is a sample by itself.
        assert_eq!(batch_for(1_000.0), 1);
        assert_eq!(batch_for(50_000.0), 1);
        assert_eq!(batch_for(f64::INFINITY), 1);
        // A shorter one is timed as many times as fill a microsecond.
        assert_eq!(batch_for(999.0), 2);
        assert_eq!(batch_for(500.0), 2);
        assert_eq!(batch_for(499.0), 3);
        assert_eq!(batch_for(40.0), 25);
        assert_eq!(batch_for(0.3), 3_334);
        // And never more than the most, down to a call that takes nothing.
        assert_eq!(batch_for(0.1), BATCH_MOST);
        assert_eq!(batch_for(0.01), BATCH_MOST);
        assert_eq!(batch_for(0.0), BATCH_MOST);
        assert_eq!(batch_for(-1.0), BATCH_MOST);
        assert_eq!(batch_for(f64::NAN), 1);
        for one in [0.25, 3.0, 77.0, 640.0] {
            let batch = f64::from(batch_for(one));
            assert!(batch * one >= 1_000.0 || batch == f64::from(BATCH_MOST));
            assert!((batch - 1.0) * one < 1_000.0);
        }
    }

    /// The fastest of the runs is one call's time or more, never less: a
    /// call that sleeps cannot be read shorter than its sleep.
    #[test]
    fn the_fastest_run_is_no_shorter_than_the_call() {
        let nap = Duration::from_micros(200);
        let one = fastest(&mut || std::thread::sleep(nap));
        assert!(one >= nap.as_nanos() as f64, "{one}");
        assert_eq!(batch_for(one), 1);
    }

    /// What holds on any machine, however busy: a call that sleeps is
    /// timed at its sleep or more, the percentile is over the median, and
    /// a call of nothing is timed at a number.
    #[test]
    fn a_call_is_timed_at_what_it_takes_or_more() {
        let nap = Duration::from_micros(200);
        // The clock's cost is taken off a sample: half the sleep is far
        // more than any clock costs.
        let least = nap.as_nanos() as f64 / 2.0;
        let slept = time(
            &mut || std::thread::sleep(nap),
            Duration::from_millis(5),
            clock_cost(),
        );
        assert!(slept.median >= least, "{slept:?}");
        assert!(slept.mean >= least, "{slept:?}");
        assert!(slept.p99 >= slept.median, "{slept:?}");

        let mut n = 0u64;
        let nothing = time(
            &mut || n = black_box(n.wrapping_add(1)),
            Duration::from_millis(2),
            clock_cost(),
        );
        assert!(
            nothing.median >= 0.0 && nothing.p99.is_finite(),
            "{nothing:?}"
        );
    }

    /// **What is prepared is not timed, and every call gets its own.**
    ///
    /// The clock here is the test's, so that nothing depends on the
    /// machine: it moves ten nanoseconds when it is read, five hundred
    /// while the call runs, and a million while something is prepared. A
    /// sample is then the call and one read of the clock, to the
    /// nanosecond; with the preparation inside the timed part it would be
    /// two thousand times that. The budget is spent by the timed part
    /// alone: it buys exactly the samples that fit in it, where a
    /// preparation counted against it would end the timing at the fewest
    /// samples there are.
    #[test]
    fn what_is_prepared_is_made_for_every_call_and_not_timed() {
        use std::cell::{Cell, RefCell};
        const READ: u64 = 10;
        const CALL: u64 = 500;
        const PREPARED: u64 = 1_000_000;
        const SAMPLES: u64 = 300;
        let time = Cell::new(0u64);
        let passes = |nanos: u64| time.set(time.get() + nanos);
        let (made, used) = (Cell::new(0u32), RefCell::new(Vec::new()));
        let timing = time_prepared_on(
            &mut || {
                passes(READ);
                time.get()
            },
            &mut || {
                passes(PREPARED);
                made.set(made.get() + 1);
                made.get()
            },
            &mut |n: u32| {
                used.borrow_mut().push(n);
                passes(CALL);
            },
            Duration::from_nanos(SAMPLES * (CALL + READ)),
            0.0,
        );
        let sample = (CALL + READ) as f64;
        assert_eq!(
            (timing.median, timing.mean, timing.p99),
            (sample, sample, sample)
        );
        // As many samples as the budget has room for, after the warming.
        assert!(SAMPLES as usize > SAMPLES_LEAST);
        assert_eq!(used.borrow().len(), WARM_CALLS + SAMPLES as usize);
        // Each call was handed what was made for it, in order, once.
        assert!(used.borrow().iter().copied().eq(1..=made.get()));
    }

    /// On the machine's own clock, a prepared call that sleeps is timed at
    /// its sleep or more: what a clock guarantees however busy the
    /// machine is.
    #[test]
    fn a_prepared_call_is_timed_at_what_it_takes_or_more() {
        let nap = Duration::from_micros(100);
        let timing = time_prepared(
            &mut || (),
            &mut |()| std::thread::sleep(nap),
            Duration::from_millis(1),
            0.0,
        );
        assert!(timing.median >= nap.as_nanos() as f64, "{timing:?}");
        assert!(timing.p99 >= timing.median, "{timing:?}");
    }

    /// The canary's ring is one cycle through every place, the same on
    /// every machine, and its work takes some time.
    #[test]
    fn the_canary_walks_one_cycle_through_every_place() {
        let canary = Canary::new();
        let (mut at, mut steps) = (0u32, 0usize);
        loop {
            at = canary.ring[at as usize];
            steps += 1;
            if at == 0 {
                break;
            }
        }
        assert_eq!(steps, CANARY_SLOTS);
        assert_eq!(Canary::new().ring, canary.ring);
        assert!(canary.time() > 0.0);
    }

    #[test]
    fn the_time_on_a_processor_is_read_as_shares_of_the_wall() {
        let earlier = OnProcessor::read("1000 500 7\n").unwrap();
        let now = OnProcessor::read("7000 1500 9\n").unwrap();
        let (ran, waited) = now.shares_since(&earlier, Duration::from_nanos(8_000));
        assert_eq!((ran, waited), (0.75, 0.125));
        assert_eq!(now.waited_since(&earlier), 1_000);
        assert_eq!(earlier.waited_since(&now), 0);
        // More than the wall is the system's rounding: a share is one at
        // most. A file that is not the system's reads as nothing.
        assert_eq!(
            now.shares_since(&earlier, Duration::from_nanos(1_000)),
            (1.0, 1.0)
        );
        assert_eq!(
            earlier.shares_since(&now, Duration::from_nanos(8_000)),
            (0.0, 0.0)
        );
        assert_eq!(OnProcessor::read(""), None);
        assert_eq!(OnProcessor::read("12 x 3"), None);
    }

    #[test]
    fn a_time_is_written_in_microseconds() {
        assert_eq!(micros(250.0), "0.250");
        assert_eq!(micros(1_234.0), "1.23");
        assert_eq!(micros(12_340.0), "12.3");
        assert_eq!(micros(123_400.0), "123");
    }
}
