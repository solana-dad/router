//! **The crew** ([`dad_index::Helper`]): the threads that run ahead of an
//! ask, `route.helpers` of them, made as the router starts.
//!
//! Unset, there are none. `auto`: as many as the machine's cores leave
//! ([`CREW_OF_CORES`]), none under four. In `auto`, a background sampler
//! leaves the crew off until the host has enough idle cores for all its
//! helpers and one more.
//!
//! An ask is run ahead of while the router's own asks that run, the
//! helpers' among them, are no more than the cores less the helpers; past
//! that every ask runs on its own thread alone. What the crew holds is
//! the part [`dad_index::AHEAD`].

use std::sync::Arc;
use std::time::Duration;

use dad_metrics::Report;

use crate::ctx::{Ctx, Task};
use crate::start::StartError;
use crate::threads::Threads;

/// **The helpers of a machine**, by its cores: from so many cores, so
/// many.
pub const CREW_OF_CORES: [(usize, u8); 3] = [(4, 1), (6, 2), (8, 3)];

/// The helpers of a machine of `cores`.
fn of_cores(cores: usize) -> u8 {
    CREW_OF_CORES
        .iter()
        .rev()
        .find(|(from, _)| cores >= *from)
        .map_or(0, |(_, helpers)| *helpers)
}

/// The host's cumulative CPU time from `/proc/stat` and this process's
/// CPU time from `/proc/self/stat`, in the same ticks.
struct Cpu {
    total: u64,
    idle: u64,
    own: u64,
}

impl Cpu {
    fn read() -> Option<Self> {
        Self::parse(
            &std::fs::read_to_string("/proc/stat").ok()?,
            &std::fs::read_to_string("/proc/self/stat").ok()?,
        )
    }

    fn parse(host: &str, own: &str) -> Option<Self> {
        let mut host = host.lines().next()?.split_whitespace();
        if host.next()? != "cpu" {
            return None;
        }
        // Guest time is already in user/nice. The first eight counters
        // end at steal, which isn't capacity available to the router.
        let mut ticks = [0u64; 8];
        for tick in &mut ticks {
            *tick = host.next()?.parse().ok()?;
        }
        // The command can contain spaces and parentheses. The fields
        // after its closing parenthesis start at 3; utime/stime are 14/15.
        let mut own = own.rsplit_once(')')?.1.split_whitespace();
        let user: u64 = own.nth(11)?.parse().ok()?;
        let system = own.next()?.parse().ok()?;
        Some(Self {
            total: ticks.into_iter().try_fold(0u64, u64::checked_add)?,
            idle: ticks[3].checked_add(ticks[4])?,
            own: user.checked_add(system)?,
        })
    }

    fn spare(&self, before: &Self, cores: usize, helpers: usize) -> Option<bool> {
        let total = self.total.checked_sub(before.total)?;
        let idle = self.idle.checked_sub(before.idle)?;
        let own = self.own.checked_sub(before.own)?;
        // Count work in this process as capacity the router already has,
        // so a running crew doesn't turn itself off. Compare without
        // rounding fractional idle cores up.
        let available = idle.saturating_add(own).min(total);
        Some(
            total > 0
                && u128::from(available) * cores as u128
                    >= u128::from(total) * (helpers + 1) as u128,
        )
    }
}

/// Replaces the sample even on failure: the crew stays off until there
/// are two usable readings again.
fn auto_limit(
    previous: &mut Option<Cpu>,
    sample: Option<Cpu>,
    cores: usize,
    helpers: usize,
    most_asks: u64,
) -> u64 {
    let before = std::mem::replace(previous, sample);
    if let (Some(now), Some(before)) = (previous.as_ref(), before) {
        if now.spare(&before, cores, helpers) == Some(true) {
            return most_asks;
        }
    }
    0
}

fn watch_load(ctx: &Ctx, cores: usize, helpers: usize, most_asks: u64) {
    let mut previous = Cpu::read();
    while !ctx.stop.is_stopped() {
        std::thread::sleep(Duration::from_millis(100));
        ctx.index.crew_most_asks(auto_limit(
            &mut previous,
            Cpu::read(),
            cores,
            helpers,
            most_asks,
        ));
    }
}

/// The crew's task.
pub(crate) struct Crew;

impl Task for Crew {
    fn spawn(&self, ctx: &Arc<Ctx>, threads: &Threads) -> Result<(), StartError> {
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let set = ctx.settings.route.helpers;
        let helpers = usize::from(set.unwrap_or_else(|| of_cores(cores)));
        // A core for each helper, and one for each of the router's asks.
        let most_asks = cores.saturating_sub(helpers).max(1) as u64;
        let auto = set.is_none();
        let initial_limit = if auto { 0 } else { most_asks };
        for (at, helper) in ctx
            .index
            .crew(helpers, initial_limit)
            .into_iter()
            .enumerate()
        {
            let thread = threads
                .spawn(&format!("dad-crew-{at}"), move || helper.run())
                .map_err(|e| StartError::Thread(e.to_string()))?;
            threads.keep(thread);
        }
        if auto && helpers > 0 {
            let ctx = ctx.clone();
            let thread = threads
                .spawn("dad-crew-load", move || {
                    watch_load(&ctx, cores, helpers, most_asks)
                })
                .map_err(|e| StartError::Thread(e.to_string()))?;
            threads.keep(thread);
        }
        Ok(())
    }

    fn report(&self, ctx: &Ctx, out: &mut dyn Report) {
        let c = ctx.index.crew_counts();
        out.gauge(
            "crew_helpers",
            "Threads that run ahead of an ask.",
            &[],
            i64::try_from(c.helpers).unwrap_or(i64::MAX),
        );
        for (name, help, n) in [
            (
                "crew_asks_total",
                "Jobs run ahead of, not asks: an ask looked at again whole can be two.",
                c.ahead.asks,
            ),
            (
                "crew_prices_total",
                "Prices the helpers made and told.",
                c.ahead.told,
            ),
            (
                "crew_prices_taken_total",
                "Prices told that an ask took: the rest were made twice, or for nothing.",
                c.ahead.taken,
            ),
            ("crew_parks_total", "Times a helper went to sleep.", c.parks),
            (
                "crew_panics_total",
                "Helpers' runs a panic ended.",
                c.panics,
            ),
        ] {
            out.counter(name, help, &[], n);
        }
    }

    fn stopping(&self, ctx: &Ctx) {
        ctx.index.crew_stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_idle_and_process_ticks_without_counting_guests_or_children() {
        let cpu = Cpu::parse(
            "cpu 100 20 30 240 80 10 15 5 10 5\ncpu0 500",
            "10 (a b)c) S 1 2 3 4 5 6 7 8 9 10 11 12 100 200",
        )
        .unwrap();
        assert_eq!((cpu.total, cpu.idle, cpu.own), (500, 320, 23));
        assert!(Cpu::parse("cpu 1 2 3 4", "").is_none());
        assert!(Cpu::parse("cpu 100 20 30 240 80 10 15 5", "10 (short) S 1").is_none());
    }

    #[test]
    fn auto_stays_off_without_four_spare_cores_and_resumes_after_load() {
        let mut previous = None;
        let mut sample = |ticks: Option<(u64, u64, u64)>| {
            auto_limit(
                &mut previous,
                ticks.map(|(total, idle, own)| Cpu { total, idle, own }),
                8,
                3,
                5,
            )
        };
        assert_eq!(sample(Some((0, 0, 0))), 0); // No interval yet.
        assert_eq!(sample(Some((80, 30, 9))), 0); // 3.9 available cores.
        assert_eq!(sample(Some((160, 60, 19))), 5); // Exactly 4, including our CPU.
        assert_eq!(sample(Some((240, 60, 29))), 0); // Other work takes the cores.
        assert_eq!(sample(Some((320, 100, 30))), 5); // Load falls again.
        assert_eq!(sample(None), 0); // A read failed.
        assert_eq!(sample(Some((400, 170, 30))), 0); // Fresh baseline only.
        assert_eq!(sample(Some((480, 210, 30))), 5);
        assert_eq!(sample(Some((480, 210, 30))), 0); // No ticks elapsed.
        assert_eq!(sample(Some((10, 5, 1))), 0); // Counters went backwards.
    }

    #[test]
    fn a_machine_of_few_cores_has_no_crew() {
        let of = [1, 3, 4, 5, 6, 7, 8, 64].map(of_cores);
        assert_eq!(of, [0, 0, 1, 1, 2, 2, 3, 3]);
        assert!(CREW_OF_CORES
            .iter()
            .all(|(_, helpers)| usize::from(*helpers) <= dad_index::HELPERS));
    }
}
