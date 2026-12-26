//! **Repairs**: what a hole in the feed left unverified, read again from
//! the node, and the writes a transaction made that the feed lost.
//!
//! The writer plans every repair, cheapest first, and applies what is
//! read ([`dad_ingest::repair`]); this task reads. A thread of its own,
//! `dad-repairs`, waits for the writer's next job
//! ([`Repairs::next`](dad_ingest::Repairs::next)) and
//! hands each to the background workers, which read it from the node on
//! the background lane and answer through the job: the answer is posted
//! to the writer's inbox. **A repair never writes the store**: the
//! writer's loop alone does. The writer gives
//! [`IN_FLIGHT`](dad_ingest::repair::IN_FLIGHT) jobs out at
//! once, an answer it has not applied yet among them, so that a node that
//! answers slowly is read eight calls at a time and one that answers
//! faster than the writer applies is read no further ahead.
//!
//! **A read that fails** is answered so only after a wait, so that a
//! node that fails at once is not asked again in a loop: the wait a
//! limited answer asks for, from [`BACKOFF_FIRST`] to [`BACKOFF_MOST`]; else
//! [`BACKOFF_FIRST`], doubled after each failure in a row, at most
//! [`BACKOFF_MOST`]. The writer then asks it again. While reads fail in a
//! row the warning `node_failing` is said.
//!
//! **`reread_stalled`** is red while a repair has a backlog and made no
//! progress for [`STALLED`]: a node that answers again turns it green.
//! While a repair runs, readiness's body says how far it went (`warming`:
//! `reread_done_to` and `covered_since`).

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use dad_api::shapes::Warming;
use dad_api::{Code, ReadyView, Said, Warning};
use dad_ingest::{Asked, GapCause, Job};
use dad_metrics::Report;
use dad_source::{pacer, ReadError};
use dad_store::Writer;

use crate::ctx::{Ctx, Task};
use crate::ready::held_at_start_unread;
use crate::start::StartError;
use crate::threads::{Signal, Threads};

/// **A repair with a backlog and no progress for this long is red
/// `reread_stalled`.**
pub const STALLED: Duration = dad_ingest::repair::STALLED;

/// **The wait after a read failed**, doubled after each failure in a row.
pub const BACKOFF_FIRST: Duration = pacer::BACKOFF_FIRST;

/// **The longest wait after a read failed**, a limited answer's included.
pub const BACKOFF_MOST: Duration = pacer::BACKOFF_MOST;

/// How long the thread that hands out jobs waits for one before it looks
/// at the stop again.
const NEXT_WAIT: Duration = Duration::from_millis(50);

/// The repairs' task.
pub(crate) struct Repair {
    /// Reads that failed in a row; 0 once one is answered.
    failing: AtomicU32,
    /// Whether what the store held at the start was last seen unread
    /// (`store_unread`): its repair done wakes readiness at once.
    unread: AtomicBool,
    /// What wakes readiness, given before the writer's loop.
    woken: OnceLock<Arc<Signal>>,
}

impl Repair {
    pub fn new() -> Repair {
        Repair {
            failing: AtomicU32::new(0),
            unread: AtomicBool::new(true),
            woken: OnceLock::new(),
        }
    }

    /// The wait before a failed read is answered so.
    fn wait(&self, ctx: &Ctx, e: &ReadError) -> Duration {
        let failures = self
            .failing
            .fetch_add(1, Ordering::AcqRel)
            .saturating_add(1);
        match e {
            ReadError::Limited { wait_ms } => Duration::from_millis(*wait_ms)
                .clamp(ctx.times.backoff_first, ctx.times.backoff_most),
            _ => ctx.times.backoff(failures),
        }
    }
}

/// **Reads one job from the node**, on the background lane, and answers
/// through it; a failure after its wait.
async fn read(ctx: Arc<Ctx>, job: Job) {
    let repair = &ctx.tasks.repair;
    let failed = match job.asked() {
        Asked::Accounts(keys) => {
            let keys = keys.to_vec();
            match ctx.reader.accounts(&keys, job.lane()).await {
                Ok(reads) => {
                    repair.failing.store(0, Ordering::Release);
                    job.read(reads);
                    return;
                }
                Err(e) => e,
            }
        }
        Asked::Block(slot) => match ctx.reader.block_writes(slot).await {
            Ok(keys) => {
                repair.failing.store(0, Ordering::Release);
                job.block(keys);
                return;
            }
            Err(e) => e,
        },
    };
    let wait = repair.wait(&ctx, &failed);
    ctx.threads.timer().sleep(wait).await;
    job.failed(failed);
}

/// **`reread_stalled`**: red where a repair has a backlog and made no
/// progress for `stalled` or longer.
fn stalled(backlog: u64, quiet: Duration, stalled: Duration) -> bool {
    backlog > 0 && quiet >= stalled
}

impl Task for Repair {
    /// Before the writer's loop: what wakes readiness once what the store
    /// held at the start is read again.
    fn load(&self, ctx: &Ctx, _w: &mut Writer<'_>) {
        let _ = self.woken.set(ctx.ready.signal.clone());
    }

    /// The first boundary after the repair of the start's hole is done
    /// wakes readiness: `store_unread` turns off then, not at the next
    /// turn of its interval.
    fn boundary(&self, w: &mut Writer<'_>) {
        if self.unread.load(Ordering::Relaxed) && !held_at_start_unread(w.store().coverage()) {
            self.unread.store(false, Ordering::Relaxed);
            if let Some(signal) = self.woken.get() {
                signal.give();
            }
        }
    }

    fn spawn(&self, ctx: &Arc<Ctx>, threads: &Threads) -> Result<(), StartError> {
        let ctx = ctx.clone();
        let handing = threads.spawn("dad-repairs", move || {
            while !ctx.stop.is_stopped() {
                if let Some(job) = ctx.repairs.next(&ctx.stop, NEXT_WAIT) {
                    ctx.threads.task(read(ctx.clone(), job));
                }
            }
        });
        let handing = handing.map_err(|e| StartError::Thread(e.to_string()))?;
        threads.keep(handing);
        Ok(())
    }

    fn said(&self, ctx: &Ctx, view: &mut ReadyView) {
        let report = ctx.repairs.report();
        if stalled(report.backlog, report.stalled, ctx.times.stalled) {
            view.reds.push(Said {
                code: Code::RereadStalled,
                name: None,
                detail: format!(
                    "no progress for {} s, {} to read",
                    report.stalled.as_secs(),
                    report.backlog
                ),
            });
        }
        let c = ctx.store.coverage();
        if c.repairing() {
            view.warming = Some(Warming {
                reread_done_to: c.reread_done_to,
                covered_since: c.covered_since,
            });
        }
        let failing = self.failing.load(Ordering::Acquire);
        if failing > 0 {
            view.warnings.push(Said {
                code: Warning::NodeFailing,
                name: None,
                detail: format!("{failing} reads in a row failed"),
            });
        }
    }

    fn report(&self, ctx: &Ctx, out: &mut dyn Report) {
        let r = ctx.repairs.report();
        for cause in GapCause::ALL {
            out.counter(
                "gaps_total",
                "Holes in what the feed gave, by cause.",
                &[("cause", cause.word())],
                r.gaps_of(cause),
            );
        }
        for (how, n) in [
            ("blocks", r.repaired_by_blocks),
            ("reread", r.repaired_by_reread),
        ] {
            out.counter(
                "repairs_total",
                "Repairs of holes done, by how.",
                &[("how", how)],
                n,
            );
        }
        let counters = [
            (
                "repair_blocks_given_up_total",
                "Repairs by blocks that read again instead.",
                r.blocks_given_up,
            ),
            (
                "repair_blocks_read_total",
                "Blocks read for a repair.",
                r.blocks_read,
            ),
            (
                "repair_start_above_total",
                "Accounts a start from a snapshot held above the slot it resumes from, read again.",
                r.start_above,
            ),
            (
                "repair_start_reread_total",
                "Starts from a snapshot whose hole was read again whole, costing less than its blocks.",
                r.start_reread,
            ),
            (
                "repair_reads_total",
                "Accounts read for a repair at or past the hole's end.",
                r.reads,
            ),
            (
                "repair_reads_below_total",
                "Accounts read for a repair below the hole's end, asked again.",
                r.reads_below,
            ),
            (
                "repair_jobs_failed_total",
                "Reads of a repair that failed, asked again.",
                r.failed,
            ),
            (
                "repair_jobs_returned_total",
                "Reads of a repair dropped unanswered, asked again.",
                r.returned,
            ),
            (
                "dead_slots_total",
                "Slots the chain left, their writes read again.",
                r.dead_slots + r.forks + r.forks_at_tip,
            ),
            (
                "forks_at_tip_total",
                "Slots left as soon as a slot processed showed them off the tip's fork.",
                r.forks_at_tip,
            ),
            (
                "forks_alive_total",
                "Slots left at the tip that a later tip was built on again.",
                r.forks_alive,
            ),
            (
                "fork_writes_taken_total",
                "Writes held back, refused or of a slot left, put once the fork was seen.",
                r.fork_writes_taken,
            ),
            (
                "fork_writes_late_total",
                "Writes of a slot settled as left that came after it was, never put.",
                r.fork_writes_late,
            ),
            (
                "fork_writes_lost_total",
                "Writes held back let go as the hold was full.",
                r.held_back_lost,
            ),
        ];
        for (name, help, n) in counters {
            out.counter(name, help, &[], n);
        }
        for (outcome, n) in [
            ("expected", r.lost_expected),
            ("forgotten", r.lost_forgotten),
            ("covered", r.lost_covered),
            ("missed", r.lost_missed),
            ("unjudged", r.lost_unjudged),
            ("asked", r.lost_asked),
            ("read", r.lost_read),
            ("aged_mint", r.lost_aged_mints),
            ("unchanged", r.lost_unchanged),
        ] {
            out.counter(
                "lost_writes_total",
                "Writes transactions made, by what the check found.",
                &[("outcome", outcome)],
                n,
            );
        }
        let gauge = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
        out.gauge(
            "repair_backlog",
            "What waits to be read for a repair.",
            &[],
            gauge(r.backlog),
        );
        out.gauge(
            "repair_stalled_seconds",
            "How long a repair with a backlog has made no progress.",
            &[],
            gauge(r.stalled.as_secs()),
        );
    }
}

impl crate::Router {
    /// **The last hole of the feed repaired**, and how many were.
    pub fn last_repaired(&self) -> Option<(u64, dad_ingest::Repaired)> {
        let report = self.ctx.repairs.report();
        let done = report.repaired_by_blocks + report.repaired_by_reread;
        report.last_repaired.map(|last| (done, last))
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    /// **`reread_stalled` both ways at its constant**: green at 299.999 s
    /// with no progress, red at 300 s; never with nothing to read.
    #[test]
    fn reread_stalled_is_red_at_300_s_without_progress_and_not_before() {
        let at = |ms| Duration::from_millis(ms);
        assert!(!stalled(1, at(299_999), STALLED));
        assert!(stalled(1, at(300_000), STALLED));
        assert!(!stalled(0, at(1_000_000), STALLED));
        assert_eq!(STALLED, Duration::from_secs(300));
    }
}
