//! **The table of what each call costs.**
//!
//! ```text
//! cargo run --release --bin micro [-- options]
//!
//!   --rounds N             times every operation N times over (default 5,
//!                          45 with --targets)
//!   --budget-ms M          for M milliseconds each time (default 100, 10
//!                          with --targets)
//!   --only TEXT            only the operations whose name contains TEXT
//!   --budgets FILE         fails unless every operation is within its
//!                          line of FILE
//!   --targets              measures and checks the repository's hot-path targets,
//!                          or with --budgets those of FILE, in the same way
//!   --write-budgets FILE   writes FILE from what this run read, if the
//!                          machine was quiet
//!   --headroom H           each line written is H times the median
//!                          (default 1.25)
//!   --though-busy          writes FILE also where the machine was busy
//! ```
//!
//! Every round times every operation once, one after the other, so that
//! whatever else the machine does for a while falls on all of them and
//! not on one. **An operation's time is the median of its least disturbed
//! round** ([`least`]): the lowest of its rounds' medians, of the rounds
//! that count (`counted`), those the thread did not wait in for a
//! processor another thread had; one no round of which counts is not
//! measured, and fails. Right before each round a canary is timed (a fixed
//! walk and chain of products, [`Canary`]): a round after one within 10% of
//! its fastest of the run ran at the machine's speed. An operation fewer
//! than three of whose rounds did is timed in more rounds, up to twice as
//! many again, so that a burst of other work is waited out. The canary
//! only asks for more rounds: a check over its line fails whatever the
//! canary said, and the line says where no round of it ran at the
//! machine's speed.
//! `median` and `high` say how far the other rounds were. `mean` and
//! `p90` are the medians of the rounds' own, `p99` the least of the
//! counted rounds' p99s, and `p99 max` the worst round's. A call under a
//! microsecond is timed in batches, and its percentiles are of batches.
//!
//! Why the least round, and not the median of them all: what else runs on
//! the machine only ever adds time to a round, and never takes any off.
//! On a quiet machine every round reads the same and the least is the
//! median. On a shared one, a virtual machine whose host also runs other
//! tenants on the same cores and caches, whole rounds read 1.3 to 1.5
//! times their quiet time while the thread's own clocks say nothing: it
//! was on a processor all along, with no steal on its processor and no
//! migration in most of them, and its CPU clock counts the host's steal
//! as its time where the guest kernel has no
//! `CONFIG_PARAVIRT_TIME_ACCOUNTING`. The canary sees it, and the moments
//! the host leaves the core alone are short and come and go: so a target
//! run is many short rounds, and the least of those that count is the
//! machine at rest. The other way round it holds too: a call that got
//! dearer is dearer in every round, the least among them, so no amount of
//! noise lets it under its line.
//!
//! The median of a derivation is one bump, which half of all seeds need:
//! what a derivation costs over many seeds is its mean.
//!
//! Under the table, a line says how much of the run the thread was on a
//! processor. A benchmark only computes: a share under the whole is a
//! machine busy with something else, also where every round was slow
//! alike and the spread shows nothing.
//!
//! # Budgets
//!
//! A budgets file is lines of `name microseconds`; `#` starts a comment.
//! A machine-specific baseline is written where it will be used, with
//! `--write-budgets`. `--targets` instead selects just the operations in
//! `perf/budgets.txt` and checks their fixed median targets and p99 (at
//! most three times the measured median), in 45 rounds of 10 ms unless
//! the command says otherwise. Neither timing mode runs in
//! the normal gate, which holds the machine-independent counts.
//!
//! `--write-budgets` refuses where the thread was on a processor for less
//! than nine tenths of the run: budgets read on a busy machine are loose
//! and look like any others. `--though-busy` writes them all the same.
//! The file says in its first lines how much of its time the run that
//! wrote it was on a processor.
//!
//! With `--budgets` the time of every operation that ran is held to its
//! line: the run fails on a call over its line, on an operation that has
//! no line, and, when every operation ran, on a line that has no
//! operation. It prints how quiet the machine was when the file was
//! written, next to how quiet it is now.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use dad_perf::measure::{clock_cost, least, median, micros, Canary, OnProcessor};
use dad_perf::ops::{self, Counts};

/// What a budget written without `--headroom` is over the median read.
const HEADROOM: f64 = 1.25;

/// The rounds of a target run, and how long each times an operation,
/// where the command does not say.
const TARGET_ROUNDS: usize = 45;
const TARGET_ROUND: Duration = Duration::from_millis(10);

/// The most of a round the thread may wait for a processor, and the round
/// still count: another thread that takes the processor takes it for
/// milliseconds, and its round is no measurement of the call alone; the
/// kernel's own work of a few microseconds is not that.
const WAITED_MOST: f64 = 0.01;

/// The rounds that must have run at the machine's speed for an operation
/// before a run ends ([`Row::quiet`]): one with fewer is timed in more
/// rounds.
const QUIET_LEAST: usize = 3;

/// How much slower than its fastest of the run the canary may run right
/// before a round, and the round still count ([`Canary`]).
const CANARY_SLOWEST: f64 = 1.10;

/// The share of a run on a processor under which the run says the machine
/// was busy.
const QUIET: f64 = 0.9;

struct Options {
    rounds: usize,
    budget: Duration,
    only: Option<String>,
    budgets: Option<String>,
    write_budgets: Option<String>,
    targets: bool,
    headroom: f64,
    though_busy: bool,
}

fn options() -> Result<Options, String> {
    let mut options = Options {
        rounds: 5,
        budget: Duration::from_millis(100),
        only: None,
        budgets: None,
        write_budgets: None,
        targets: false,
        headroom: HEADROOM,
        though_busy: false,
    };
    let (mut rounds, mut budget) = (None, None);
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} takes a value"));
        match arg.as_str() {
            "--rounds" => {
                rounds = value()?
                    .parse()
                    .ok()
                    .filter(|rounds| *rounds > 0)
                    .ok_or("--rounds takes a number above zero")
                    .map(Some)?;
            }
            "--budget-ms" => {
                let millis: u64 = value()?
                    .parse()
                    .ok()
                    .filter(|millis| *millis > 0)
                    .ok_or("--budget-ms takes a number above zero")?;
                budget = Some(Duration::from_millis(millis));
            }
            "--only" => options.only = Some(value()?),
            "--budgets" => options.budgets = Some(value()?),
            "--targets" => options.targets = true,
            "--write-budgets" => options.write_budgets = Some(value()?),
            "--headroom" => {
                options.headroom = value()?
                    .parse()
                    .ok()
                    .filter(|headroom: &f64| headroom.is_finite() && *headroom > 1.0)
                    .ok_or("--headroom takes a number above one")?;
            }
            "--though-busy" => options.though_busy = true,
            other => return Err(format!("`{other}` is not an option")),
        }
    }
    // A target run is many short rounds: the least disturbed of them is
    // what it holds ([`least`]), and on a shared machine the quiet moments
    // are short and come and go.
    let (rounds_by_default, budget_by_default) = if options.targets {
        (TARGET_ROUNDS, TARGET_ROUND)
    } else {
        (options.rounds, options.budget)
    };
    options.rounds = rounds.unwrap_or(rounds_by_default);
    options.budget = budget.unwrap_or(budget_by_default);
    if options.targets && (options.only.is_some() || options.write_budgets.is_some()) {
        return Err("--targets selects its own operations".to_string());
    }
    if options.write_budgets.is_some() && options.only.is_some() {
        return Err("a budgets file is written from every operation: not with --only".to_string());
    }
    if options.write_budgets.is_some() && options.budgets.is_some() {
        return Err("a run holds budgets or writes them, not both".to_string());
    }
    Ok(options)
}

/// The budgets of a file's text: a name and its microseconds on each
/// line.
fn budgets(path: &str, text: &str) -> Result<BTreeMap<String, f64>, String> {
    let mut budgets = BTreeMap::new();
    for (n, line) in text.lines().enumerate() {
        let words: Vec<&str> = line
            .split('#')
            .next()
            .unwrap_or("")
            .split_whitespace()
            .collect();
        match words.as_slice() {
            [] => {}
            [name, micros] => {
                let micros: f64 = micros
                    .parse()
                    .ok()
                    .filter(|micros: &f64| micros.is_finite() && *micros > 0.0)
                    .ok_or_else(|| format!("{path}:{}: `{micros}` is not a budget", n + 1))?;
                if budgets.insert((*name).to_string(), micros).is_some() {
                    return Err(format!("{path}:{}: `{name}` twice", n + 1));
                }
            }
            _ => return Err(format!("{path}:{}: `{line}` is not a budget", n + 1)),
        }
    }
    Ok(budgets)
}

/// What holding `medians` (an operation and its microseconds) to `held`
/// found: every line of it is a failure. `all` says every operation ran,
/// so that a line with no operation is a line of a call that is gone.
fn over_budget(medians: &[(&str, f64)], held: &BTreeMap<String, f64>, all: bool) -> Vec<String> {
    let mut wrong = Vec::new();
    for (name, micros) in medians {
        match held.get(*name) {
            Some(_) if micros.is_nan() => wrong.push(format!(
                "NOT MEASURED: {name}: the thread waited for a processor in every round"
            )),
            Some(budget) if micros > budget => wrong.push(format!(
                "OVER: {name}: {micros:.3} microseconds, {:.2} times its budget of {budget}",
                micros / budget
            )),
            Some(_) => {}
            None => wrong.push(format!("NOT HELD: {name}: no line in the file")),
        }
    }
    if all {
        for name in held.keys() {
            if !medians.iter().any(|(ran, _)| ran == name) {
                wrong.push(format!("NO SUCH OPERATION: {name}: a line, and no call"));
            }
        }
    }
    wrong
}

/// A number of microseconds with three digits that count.
fn three_digits(micros: f64) -> String {
    let decimals = match micros {
        m if m >= 100.0 => 0,
        m if m >= 10.0 => 1,
        m if m >= 1.0 => 2,
        m if m >= 0.1 => 3,
        m if m >= 0.01 => 4,
        _ => 5,
    };
    format!("{micros:.decimals$}")
}

/// What a budgets file says of the run that wrote it, before the share.
const WRITTEN_ON: &str = "# The run that wrote this file was on a processor ";

/// **Whether a run may write a budgets file**: where its thread was on a
/// processor for [`QUIET`] of the run or more, or where it was asked to
/// write though the machine was busy. `ran` is the share, `None` where the
/// system does not say.
fn may_write(ran: Option<f64>, though_busy: bool) -> Result<(), String> {
    match ran {
        Some(ran) if ran >= QUIET => Ok(()),
        _ if though_busy => Ok(()),
        Some(ran) => Err(format!(
            "the run was on a processor {:.1}% of its time, under {:.0}%: the machine was busy, \
             and budgets written now would be loose and look like any others. Write them on a \
             quiet machine; --though-busy writes them all the same, and the file says so",
            ran * 100.0,
            QUIET * 100.0
        )),
        None => Err(
            "the time on a processor is not read on this system, so the file could not say how \
             quiet the machine was; --though-busy writes it all the same"
                .to_string(),
        ),
    }
}

/// How much of its time the run that wrote a budgets file was on a
/// processor, as the file's text says it. `None` where it does not.
fn written_on(text: &str) -> Option<&str> {
    text.lines()
        .find_map(|line| line.strip_prefix(WRITTEN_ON))
        .map(|share| share.trim_end_matches('.'))
}

/// The text of a budgets file: what it holds, how quiet the machine was
/// when it was written, how it is written again, what it can catch, and a
/// line for every operation.
fn budgets_file(medians: &[(&str, f64)], headroom: f64, ran: Option<f64>) -> String {
    let percent = (headroom - 1.0) * 100.0;
    let share = ran.map_or(
        "a share of its time that the system does not say".to_string(),
        |ran| format!("{:.1}% of its time", ran * 100.0),
    );
    let mut text = format!(
        "\
# The most each call may cost, in microseconds a call, on the machine this
# file was written on.
#
{WRITTEN_ON}{share}.
# Under {quiet:.0}% the machine was busy with something else, and these budgets
# are that much looser than they look.
#
#   cargo run --release --bin micro -- --rounds 45 --budget-ms 10 --budgets <this file>
#
# holds every operation's median in its least disturbed round to its line
# here. It fails on a call over its line, on an operation with no line and
# on a line with no operation.
#
# Each line is {headroom} times the median read by the run that wrote this file:
#
#   cargo run --release --bin micro -- --rounds 45 --budget-ms 10 --write-budgets <this file>
#
# So a call that got more than {percent:.0}% dearer fails, and one that got less
# than that dearer passes: the file does not see under its headroom, which
# `--headroom` sets. That is so on the machine that wrote the file, as
# quiet as it was then: the file is written on the machine that is to hold
# it, and is nobody else's.
#
# What is exact is not here: the allocations, their bytes, the account
# reads and the address derivations of each call are held by `cargo test`.

",
        quiet = QUIET * 100.0,
    );
    let width = medians
        .iter()
        .map(|(name, _)| name.len())
        .max()
        .unwrap_or(0);
    for (name, micros) in medians {
        text.push_str(&format!(
            "{name:<width$}  {}\n",
            three_digits(micros * headroom)
        ));
    }
    text
}

struct Row {
    name: String,
    what: String,
    counts: Counts,
    medians: Vec<f64>,
    means: Vec<f64>,
    p90s: Vec<f64>,
    p99s: Vec<f64>,
    /// Whether each round counts: the thread did not wait for a processor
    /// in it ([`WAITED_MOST`]).
    counted: Vec<bool>,
    /// What the canary took right before each round, in nanoseconds.
    canaries: Vec<f64>,
}

impl Row {
    /// **The rounds that count and ran at the machine's speed**: the canary
    /// right before them within [`CANARY_SLOWEST`] of `fastest`, the run's
    /// fastest.
    fn quiet(&self, fastest: f64) -> usize {
        self.counted
            .iter()
            .zip(&self.canaries)
            .filter(|(counts, canary)| **counts && **canary <= fastest * CANARY_SLOWEST)
            .count()
    }

    /// `of`, a value a round, of the rounds that count.
    fn counted(&self, of: &[f64]) -> Vec<f64> {
        of.iter()
            .zip(&self.counted)
            .filter(|(_, counts)| **counts)
            .map(|(value, _)| *value)
            .collect()
    }

    /// **The operation's time**: the median of its least disturbed round
    /// among those that count; `NaN` where none does.
    fn time(&self) -> f64 {
        least(&self.counted(&self.medians))
    }

    /// Its 99th percentile, the same way.
    fn tail(&self) -> f64 {
        least(&self.counted(&self.p99s))
    }
}

fn run() -> Result<bool, String> {
    let options = options()?;
    let held = match &options.budgets {
        None if options.targets => Some((
            budgets("budgets.txt", include_str!("../../budgets.txt"))?,
            None,
        )),
        Some(path) => {
            let text = std::fs::read_to_string(path).map_err(|e| format!("{path}: {e}"))?;
            let written = written_on(&text).map(str::to_string);
            Some((budgets(path, &text)?, written))
        }
        None => None,
    };
    let mut ops = ops::all()?;
    ops.extend(dad_perf::router::all()?);
    ops.extend(dad_perf::decode::all()?);
    let every = ops.len();
    if options.targets {
        let targets = &held.as_ref().expect("target budgets are loaded").0;
        ops.retain(|op| targets.contains_key(&op.name));
    }
    if let Some(only) = &options.only {
        ops.retain(|op| op.name.contains(only.as_str()));
    }
    if ops.is_empty() {
        return Err("no operation is selected".to_string());
    }
    let clock = clock_cost();
    let mut rows: Vec<Row> = ops
        .iter_mut()
        .map(|op| Row {
            name: op.name.clone(),
            what: op.what.clone(),
            counts: op.counts(),
            medians: Vec::new(),
            means: Vec::new(),
            p90s: Vec::new(),
            p99s: Vec::new(),
            counted: Vec::new(),
            canaries: Vec::new(),
        })
        .collect();
    let canary = Canary::new();
    let mut fastest = f64::INFINITY;
    let (started, on_processor) = (Instant::now(), OnProcessor::now());
    // The rounds asked for, every operation in each; then, for the
    // operations that few of them count for, more rounds of those alone, up
    // to twice as many again: another thread's burst passes, and the
    // rounds after it count.
    let mut extra = 0;
    for round in 0..options.rounds * 3 {
        let more = round >= options.rounds;
        let mut timed = 0;
        for (op, row) in ops.iter_mut().zip(&mut rows) {
            if more && row.quiet(fastest) >= QUIET_LEAST {
                continue;
            }
            let ran = canary.time();
            fastest = fastest.min(ran);
            row.canaries.push(ran);
            let (began, before) = (Instant::now(), OnProcessor::now());
            let timing = op.time(options.budget, clock);
            let waited = OnProcessor::now()
                .zip(before)
                .map_or(0, |(now, before)| now.waited_since(&before));
            row.counted
                .push(waited as f64 <= began.elapsed().as_nanos() as f64 * WAITED_MOST);
            row.medians.push(timing.median);
            row.means.push(timing.mean);
            row.p90s.push(timing.p90);
            row.p99s.push(timing.p99);
            timed += 1;
        }
        if more {
            if timed == 0 {
                break;
            }
            extra += 1;
        }
    }
    let canaries: Vec<f64> = rows
        .iter()
        .flat_map(|row| row.canaries.iter().copied())
        .collect();
    let wall = started.elapsed();
    let shares = OnProcessor::now()
        .zip(on_processor)
        .map(|(now, earlier)| now.shares_since(&earlier, wall));

    println!(
        "{} rounds of {} ms an operation, and {extra} more for those fewer than {QUIET_LEAST} \
         of whose rounds ran at the machine's speed; reading the clock costs {clock:.0} ns a sample, taken off. \
         Times in microseconds a call.",
        options.rounds,
        options.budget.as_millis(),
    );
    println!(
        "the canary before each round: fastest {}, median {}; a round ran at the machine's \
         speed where it was within {:.0}% of its fastest",
        micros(fastest),
        micros(median(&canaries)),
        (CANARY_SLOWEST - 1.0) * 100.0
    );
    println!(
        "{:<30} {:>7} {:>8} {:>8} {:>8} {:>8} {:>8} {:>8} {:>8} {:>6} {:>6} {:>5} {:>6}  what",
        "operation",
        "counted",
        "least",
        "median",
        "high",
        "mean",
        "p90",
        "p99",
        "p99 max",
        "allocs",
        "bytes",
        "reads",
        "derive",
    );
    let mut medians = Vec::new();
    for row in &rows {
        let high = row.medians.iter().copied().fold(0.0, f64::max);
        let p99_max = row.p99s.iter().copied().fold(0.0, f64::max);
        let time = row.time();
        println!(
            "{:<30} {:>7} {:>8} {:>8} {:>8} {:>8} {:>8} {:>8} {:>8} {:>6} {:>6} {:>5} {:>6}  {}",
            row.name,
            row.counted.iter().filter(|counts| **counts).count(),
            micros(time),
            micros(median(&row.medians)),
            micros(high),
            micros(median(&row.means)),
            micros(median(&row.p90s)),
            micros(row.tail()),
            micros(p99_max),
            row.counts.allocations,
            row.counts.bytes,
            row.counts.reads,
            row.counts.derivations,
            row.what,
        );
        medians.push((row.name.as_str(), time / 1_000.0));
    }
    println!();
    match shares {
        Some((ran, waited)) => {
            println!(
                "on a processor {:.1}% of the {:.1} s of the run, waiting for one {:.1}%",
                ran * 100.0,
                wall.as_secs_f64(),
                waited * 100.0
            );
            if ran < QUIET {
                println!(
                    "the machine was busy with something else: the rounds the thread waited in \
                     do not count, and a budget written now would be a loose one"
                );
            }
        }
        None => println!("the time on a processor is not read on this system"),
    }

    if let Some(path) = &options.write_budgets {
        if let Err(why) = may_write(shares.map(|(ran, _)| ran), options.though_busy) {
            println!("NOT WRITTEN: {path}: {why}");
            return Ok(false);
        }
        let text = budgets_file(&medians, options.headroom, shares.map(|(ran, _)| ran));
        std::fs::write(path, text).map_err(|e| format!("{path}: {e}"))?;
        println!(
            "{path}: {} budgets written, each {} times its median",
            medians.len(),
            options.headroom
        );
    }
    let Some((held, written)) = &held else {
        return Ok(true);
    };
    let mut tail_failures = 0;
    if options.targets {
        // A busy machine is not a reason to refuse the run: the rounds the
        // thread waited in do not count, and an operation left with none
        // is not measured, which fails it ([`over_budget`]).
        for row in &rows {
            let (time, p99) = (row.time(), row.tail());
            if p99 > time * 3.0 {
                println!(
                    "OVER: {}: p99 {} µs is more than three times the median {} µs",
                    row.name,
                    micros(p99),
                    micros(time)
                );
                tail_failures += 1;
            }
        }
    } else {
        match written {
            Some(share) => println!("the file was written by a run on a processor {share}"),
            None => println!(
            "the file does not say how much of its time the run that wrote it was on a processor"
        ),
        }
    }
    let wrong = over_budget(&medians, held, options.targets || rows.len() == every);
    // An operation over its line none of whose rounds ran at the machine's
    // speed was read on a slowed machine only: it fails all the same, as a
    // call made dearer fails on any machine, and the line says so.
    let slowed: Vec<&str> = rows
        .iter()
        .filter(|row| row.quiet(fastest) == 0)
        .map(|row| row.name.as_str())
        .collect();
    for line in &wrong {
        let only_slowed = slowed
            .iter()
            .any(|name| line.starts_with(&format!("OVER: {name}: ")));
        if only_slowed {
            println!(
                "{line} (no round of it came after a canary within {:.0}% of its fastest: \
                 the machine was slowed throughout)",
                (CANARY_SLOWEST - 1.0) * 100.0
            );
        } else {
            println!("{line}");
        }
    }
    let failed = wrong.len() + tail_failures;
    println!(
        "{} of {every} operations compared with the {} lines of the file: {}",
        medians.len(),
        held.len(),
        if failed == 0 {
            "all within budget".to_string()
        } else {
            format!("{failed} checks failed")
        }
    );
    Ok(failed == 0)
}

fn main() -> ExitCode {
    match run() {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(why) => {
            eprintln!("micro: {why}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn held(lines: &str) -> BTreeMap<String, f64> {
        budgets("budgets.txt", lines).unwrap()
    }

    #[test]
    fn a_budgets_file_is_names_and_microseconds() {
        let read = held("# a comment\n\na.quote  0.25 # the curve\nb.leg 120\n");
        assert_eq!(read.len(), 2);
        assert_eq!(read["a.quote"], 0.25);
        assert_eq!(read["b.leg"], 120.0);
        for (bad, why) in [
            ("a 1\na 2\n", "budgets.txt:2: `a` twice"),
            ("a\n", "budgets.txt:1: `a` is not a budget"),
            ("a 1 2\n", "budgets.txt:1: `a 1 2` is not a budget"),
            ("a fast\n", "budgets.txt:1: `fast` is not a budget"),
            ("a 0\n", "budgets.txt:1: `0` is not a budget"),
            ("a -3\n", "budgets.txt:1: `-3` is not a budget"),
            ("a inf\n", "budgets.txt:1: `inf` is not a budget"),
        ] {
            assert_eq!(budgets("budgets.txt", bad).unwrap_err(), why);
        }
    }

    /// **Every operation that ran is held**: one over its line fails, one
    /// at its line does not, and one with no line fails instead of
    /// passing unseen.
    #[test]
    fn an_operation_is_held_to_its_line_or_fails_for_having_none() {
        let file = held("a 1.0\nb 2.0\n");
        assert_eq!(over_budget(&[("a", 1.0), ("b", 0.5)], &file, true), [""; 0]);
        let wrong = over_budget(&[("a", 1.5), ("b", 2.0), ("c", 0.1)], &file, true);
        assert_eq!(wrong.len(), 2, "{wrong:?}");
        assert!(wrong[0].starts_with("OVER: a: 1.500 microseconds, 1.50 times"));
        assert_eq!(wrong[1], "NOT HELD: c: no line in the file");
        // One no round of which counted is not measured, and fails.
        assert_eq!(
            over_budget(&[("a", f64::NAN), ("b", 0.5)], &file, true),
            ["NOT MEASURED: a: the thread waited for a processor in every round"]
        );
    }

    /// A line with no operation is a failure when every operation ran,
    /// and nothing when only some were asked for.
    #[test]
    fn a_line_with_no_operation_fails_when_every_operation_ran() {
        let file = held("a 1.0\ngone 2.0\n");
        assert_eq!(
            over_budget(&[("a", 0.5)], &file, true),
            ["NO SUCH OPERATION: gone: a line, and no call"]
        );
        assert_eq!(over_budget(&[("a", 0.5)], &file, false), [""; 0]);
    }

    /// **A file that was written is read back as it was written**: every
    /// operation's line is the headroom times its median, to three
    /// digits, the run that wrote it is within it, and it says how much
    /// of its time that run was on a processor.
    #[test]
    fn a_written_file_holds_the_run_that_wrote_it() {
        let medians = [
            ("a.quote", 0.2134),
            ("b.leg", 103.4),
            ("c", 12.345),
            ("d", 0.0521),
        ];
        let text = budgets_file(&medians, 1.25, Some(0.9731));
        assert!(text.contains("# Each line is 1.25 times the median"));
        assert!(text.contains("more than 25% dearer fails"));
        assert_eq!(written_on(&text), Some("97.3% of its time"));
        let read = held(&text);
        assert_eq!(read.len(), medians.len());
        assert_eq!(read["a.quote"], 0.267);
        assert_eq!(read["b.leg"], 129.0);
        assert_eq!(read["c"], 15.4);
        assert_eq!(read["d"], 0.0651);
        assert_eq!(over_budget(&medians, &read, true), [""; 0]);
        // A call dearer by more than the headroom is caught.
        let dearer: Vec<(&str, f64)> = medians.iter().map(|(n, m)| (*n, m * 1.3)).collect();
        assert_eq!(over_budget(&dearer, &read, true).len(), medians.len());

        // Written though the machine was busy, or where the system does
        // not say: the file says that too. A file somebody typed says
        // nothing.
        let busy = budgets_file(&medians, 1.25, Some(0.192));
        assert_eq!(written_on(&busy), Some("19.2% of its time"));
        let unknown = budgets_file(&medians, 1.25, None);
        assert_eq!(
            written_on(&unknown),
            Some("a share of its time that the system does not say")
        );
        assert_eq!(held(&unknown).len(), medians.len());
        assert_eq!(written_on("a 1.0\nb 2.0\n"), None);
    }

    /// **A budgets file is written on a quiet machine, or on request**:
    /// refused under nine tenths of the run on a processor and where the
    /// share is not known, with the share in the refusal; written at nine
    /// tenths, and in every case when asked though the machine is busy.
    #[test]
    fn a_file_is_written_on_a_quiet_machine_or_on_request() {
        assert_eq!(may_write(Some(1.0), false), Ok(()));
        assert_eq!(may_write(Some(0.9), false), Ok(()));
        let busy = may_write(Some(0.899), false).unwrap_err();
        assert!(busy.starts_with("the run was on a processor 89.9% of its time, under 90%"));
        assert!(busy.contains("--though-busy"));
        let fifth = may_write(Some(0.192), false).unwrap_err();
        assert!(fifth.starts_with("the run was on a processor 19.2% of its time"));
        let unknown = may_write(None, false).unwrap_err();
        assert!(unknown.starts_with("the time on a processor is not read on this system"));
        for ran in [Some(0.192), Some(0.0), None] {
            assert_eq!(may_write(ran, true), Ok(()));
        }
    }

    #[test]
    fn a_budget_is_written_with_three_digits() {
        for (micros, written) in [
            (1234.6, "1235"),
            (123.45, "123"),
            (12.345, "12.3"),
            (1.2345, "1.23"),
            (0.12345, "0.123"),
            (0.012345, "0.0123"),
            (0.0012345, "0.00123"),
        ] {
            assert_eq!(three_digits(micros), written);
        }
    }
}
