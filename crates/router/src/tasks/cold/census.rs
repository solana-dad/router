//! **Every pool of a quiet venue, learned once at the start**: a venue
//! whose module asks for it ([`Venue::census`](dad_venue::Venue::census))
//! is scanned, its program by each of its watches of pools
//! ([`dad_cold::discover::census`]), so that a pool that trades a few
//! times a day is quoted from the start and not from its next trade.
//!
//! It runs once, in the background, [`CENSUS_AFTER`] past the start
//! (the router's `census_after` time), and
//! only where the provider scans (`program_scan`, stated in `rpc.program_scan`
//! or named by its discovery): no request waits for it and nothing is
//! asked of a provider that does not scan. Its scans take their turns with
//! the discoveries' ([`SCANS`](dad_cold::discover::SCANS) at a time), each
//! waited for as a discovery's is; what a scan names is read on the
//! background lane, a hundred accounts a call, at most [`CENSUS_MOST`]
//! accounts a scan and none the store holds already. Each account the
//! venue names as a pool is noted in the directory and handed to the
//! writer as a read, as a discovery's scans are: the index lists the pool
//! between its mints, and a request reads what it misses. A scan that
//! failed or was not answered in time is counted, and the census goes on
//! with the next.

use std::sync::atomic::AtomicU64;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dad_cold::discover;
use dad_ingest::Ask as Post;
use dad_metrics::Report;
use dad_source::{Lane, Read};

use super::discover::{note, READ_CHUNK};
use super::{add, known, within};
use crate::ctx::Ctx;

/// **How long past the start the census waits**: the start's own reads
/// go first.
pub const CENSUS_AFTER: Duration = Duration::from_secs(60);

/// **The most accounts one scan of a census is read for**: a venue that
/// asks for a census has thousands of pools at most; what a scan names
/// past it is counted and not read.
pub const CENSUS_MOST: usize = 8_192;

/// **The census**, counted.
#[derive(Default)]
pub(crate) struct Census {
    /// Scans run, and those that failed or were not answered in time.
    scans: AtomicU64,
    scans_failed: AtomicU64,
    /// Accounts a scan named past [`CENSUS_MOST`], not read.
    cut: AtomicU64,
    /// Pools found and handed to the writer.
    pools: AtomicU64,
}

impl Census {
    /// Its metrics.
    pub fn report(&self, out: &mut dyn Report) {
        let n = |a: &AtomicU64| a.load(Ordering::Relaxed);
        let (scans, failed) = (n(&self.scans), n(&self.scans_failed));
        for (answered, value) in [("yes", scans.saturating_sub(failed)), ("no", failed)] {
            out.counter(
                "cold_census_scans_total",
                "Scans of a venue's pools at the start, by whether each answered.",
                &[("answered", answered)],
                value,
            );
        }
        out.counter(
            "cold_census_cut_total",
            "Accounts a census scan named past the most one is read for.",
            &[],
            n(&self.cut),
        );
        out.counter(
            "cold_census_pools_total",
            "Pools a census found and handed to the writer.",
            &[],
            n(&self.pools),
        );
    }
}

/// **The census**: each venue's scans of its pools, in turn, once.
pub(super) async fn run(ctx: Arc<Ctx>) {
    let cold = &ctx.tasks.cold;
    let census = &cold.census;
    let timer = ctx.threads.timer();
    timer.sleep(ctx.times.census_after).await;
    if ctx.stop.is_stopped() || !ctx.reader.abilities().program_scan {
        return;
    }
    for (venue, filter) in discover::census(&ctx.registry) {
        let permit = cold.discovery.permits.take().await;
        if ctx.stop.is_stopped() {
            return;
        }
        add(&census.scans, 1);
        let wait = Instant::now() + cold.discovery.scan_wait();
        let mut scanned = ctx.reader.scan(&filter);
        let Some(Ok(mut named)) = within(&mut scanned, &timer, wait).await else {
            add(&census.scans_failed, 1);
            continue;
        };
        drop(scanned);
        if named.len() > CENSUS_MOST {
            add(&census.cut, (named.len() - CENSUS_MOST) as u64);
            named.truncate(CENSUS_MOST);
        }
        named.retain(|key| !known(&ctx.store, key));
        let mut notes = Vec::new();
        let mut reads: Vec<Read> = Vec::new();
        let mut failed = false;
        for chunk in named.chunks(READ_CHUNK) {
            let mut read = ctx.reader.accounts(chunk, Lane::Background);
            match within(&mut read, &timer, wait).await {
                Some(Ok(answer)) if answer.len() == chunk.len() => {
                    let found = discover::censused(&ctx.registry, venue, &filter, &answer);
                    for n in &found {
                        if let Some(r) = answer.iter().find(|r| r.key == n.pool) {
                            reads.push(r.clone());
                        }
                    }
                    notes.extend(found);
                }
                _ => failed = true,
            }
        }
        drop(permit);
        if failed {
            add(&census.scans_failed, 1);
        }
        add(&census.pools, notes.len() as u64);
        if !notes.is_empty() {
            note(&ctx, notes).await;
            ctx.poster.post(Post::Read(reads));
        }
    }
}
