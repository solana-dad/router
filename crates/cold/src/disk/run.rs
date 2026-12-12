//! **A run**: what one closed log says, folded, sorted as the base is, in
//! a file of the base's own format, beside the pools it forgot.
//!
//! A log closes past [`LOG_BYTES`](super::LOG_BYTES), past
//! [`FORGETS_A_LOG`](super::FORGETS_A_LOG) forgets, or when `cold.recent`
//! let one of its notes go; the background then folds it, alone, into run
//! `run.<n>` of the same number: each pool's note under each of its mints
//! in the order of (that mint, the other mint, the pool), the base's
//! entries, and the pools it forgot first (a pool forgotten, or forgotten
//! then noted) in `gone.<n>`, written and synced before the run is
//! renamed into place. A lookup reads a run as it reads the base, one
//! positioned read; a merge streams the base and every run at once, in
//! key order, into a new base. What folding a log takes in memory is one
//! log's, whatever the base holds.
//!
//! `gone.<n>` is `DADGONE1`, the number of pools (`u64`), the pools in
//! order, and the CRC-32 of all of it.

use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use dad_source::PoolNote;
use dad_venue::Address;

use super::base::{self, Base, BaseWriter};
use super::log;
use super::recent::{Fold, Op};
use super::record;

const RUN: &str = "run.";
const GONE: &str = "gone.";
const MAGIC: [u8; 8] = *b"DADGONE1";

/// The path of run `n` in `dir`, and of the pools it forgot.
pub(crate) fn path(dir: &Path, n: u64) -> PathBuf {
    dir.join(format!("{RUN}{n:020}"))
}

pub(crate) fn gone_path(dir: &Path, n: u64) -> PathBuf {
    dir.join(format!("{GONE}{n:020}"))
}

/// What a run is written under before it is renamed.
fn making(dir: &Path, n: u64) -> PathBuf {
    dir.join(format!("{RUN}{n:020}.making"))
}

/// **The numbers of the runs in `dir`**, in order.
pub(crate) fn numbers(dir: &Path) -> io::Result<Vec<u64>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if let Some(n) = name
            .strip_prefix(RUN)
            .filter(|digits| digits.len() == 20)
            .and_then(|digits| digits.parse::<u64>().ok())
        {
            out.push(n);
        }
    }
    out.sort_unstable();
    Ok(out)
}

/// **A run, open**: its file (the base's format), and the pools it forgot
/// first, in order.
pub(crate) struct Run {
    pub n: u64,
    pub file: Base,
    pub gone: Vec<Address>,
}

impl Run {
    /// Whether it forgot `pool` before what it notes of it.
    pub fn forgot(&self, pool: &Address) -> bool {
        self.gone.binary_search(pool).is_ok()
    }

    /// The bytes of its entries.
    pub fn bytes(&self) -> u64 {
        self.file.header.data_bytes()
    }

    /// What it holds in memory: its fences and the pools it forgot.
    pub fn held(&self) -> u64 {
        self.file.fences() as u64 * base::FENCE + 32 * self.gone.len() as u64
    }
}

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_string())
}

fn read_gone(path: &Path) -> io::Result<Vec<Address>> {
    let mut bytes = Vec::new();
    File::open(path)?.read_to_end(&mut bytes)?;
    let body = bytes
        .len()
        .checked_sub(4)
        .and_then(|end| bytes.get(..end))
        .ok_or_else(|| bad("a run's pools forgotten"))?;
    let crc = u32::from_le_bytes(bytes[body.len()..].try_into().unwrap_or([0; 4]));
    if body.get(..8) != Some(&MAGIC[..]) || record::crc32(body) != crc {
        return Err(bad("a run's pools forgotten"));
    }
    let count = u64::from_le_bytes(
        body.get(8..16)
            .and_then(|b| b.try_into().ok())
            .unwrap_or([0; 8]),
    );
    let keys = body.get(16..).unwrap_or(&[]);
    if keys.len() as u64 != count.saturating_mul(32) {
        return Err(bad("a run's pools forgotten"));
    }
    let gone: Vec<Address> = keys
        .as_chunks::<32>()
        .0
        .iter()
        .map(|c| Address::new_from_array(*c))
        .collect();
    if !gone.windows(2).all(|w| w[0] < w[1]) {
        return Err(bad("a run's pools forgotten"));
    }
    Ok(gone)
}

/// **Opens run `n` of `dir`**: an error where it, or the pools it forgot,
/// do not read.
pub(crate) fn open(dir: &Path, n: u64) -> io::Result<Run> {
    let file = Base::open(&path(dir, n))?.ok_or_else(|| bad("a run that is not there"))?;
    let gone = read_gone(&gone_path(dir, n))?;
    Ok(Run { n, file, gone })
}

/// **What making a run took**: the records of its log, whether the log's
/// end was torn, and what its fold held in memory at most.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Made {
    pub records: u64,
    pub torn: bool,
    pub held: u64,
}

/// What a pool the fold of a log names takes: its entry in the fold's map,
/// twice (a node of a tree half full).
const FOLDED: u64 = 2 * std::mem::size_of::<(Address, Op)>() as u64;
/// What a note the run writes takes besides: its two places in the list of
/// entries.
const PLACED: u64 = 2 * std::mem::size_of::<(u32, u8)>() as u64;

/// The most one log's fold holds: a log of [`LOG_BYTES`](super::LOG_BYTES)
/// and one record more, of the records that take most in memory for their
/// bytes on disk (forgets, or notes of no read), a note's reads 32 bytes
/// for 32; and the replay's reader.
pub(crate) const fn most_held() -> u64 {
    held_for(super::LOG_BYTES + record::MOST as u64)
}

/// What folding a log of `logs` bytes holds at most.
pub(crate) const fn held_for(logs: u64) -> u64 {
    let forgets = logs / (record::HEAD as u64 + 33) * (FOLDED + 32);
    let notes = logs / (record::HEAD + record::NOTE_FIXED) as u64
        * (FOLDED + super::recent::NOTE_BOX + PLACED);
    let most = if forgets > notes { forgets } else { notes };
    most + logs + log::READER as u64
}

/// **Makes run `n` of `dir` from log `n`**: folded in memory (one log's),
/// its pools forgotten written and synced, then the run under another
/// name, synced and renamed into place. The log is the caller's to let go.
pub(crate) fn make(dir: &Path, n: u64) -> io::Result<(Run, Made)> {
    let mut fold = Fold::default();
    let replayed = log::replay(dir, n, false, |said| fold.apply(said))?;
    let mut made = Made {
        records: replayed.records,
        torn: replayed.torn,
        held: log::READER as u64,
    };
    let mut gone: Vec<Address> = Vec::new();
    let mut notes: Vec<PoolNote> = Vec::new();
    for (pool, op) in fold.pools {
        made.held += FOLDED + 32 * op.reads();
        match op {
            Op::Merge(note) => notes.push(*note),
            Op::Replace(note) => {
                gone.push(pool);
                notes.push(*note);
            }
            Op::Gone => gone.push(pool),
        }
    }
    let mut list: Vec<(u32, u8)> = Vec::with_capacity(2 * notes.len());
    for (at, note) in notes.iter().enumerate() {
        made.held += super::recent::NOTE_BOX + PLACED;
        for &side in base::sides(note) {
            list.push((at as u32, side));
        }
    }
    list.sort_unstable_by_key(|&(at, side)| base::entry_key(side, &notes[at as usize]));

    let mut bytes = Vec::with_capacity(20 + 32 * gone.len());
    bytes.extend_from_slice(&MAGIC);
    bytes.extend_from_slice(&(gone.len() as u64).to_le_bytes());
    for pool in &gone {
        bytes.extend_from_slice(pool.as_ref());
    }
    let crc = record::crc32(&bytes);
    bytes.extend_from_slice(&crc.to_le_bytes());
    let mut file = File::create(gone_path(dir, n))?;
    file.write_all(&bytes)?;
    file.sync_all()?;

    let at = making(dir, n);
    let mut out = BaseWriter::create(&at)?;
    for (i, side) in list {
        out.push(side, &notes[i as usize])?;
    }
    out.finish(n)?;
    fs::rename(&at, path(dir, n))?;
    super::merge::sync_folder(dir)?;
    let run = open(dir, n)?;
    Ok((run, made))
}

/// Lets run `n` of `dir` go, and the pools it forgot.
pub(crate) fn remove(dir: &Path, n: u64) -> io::Result<()> {
    for p in [path(dir, n), gone_path(dir, n), making(dir, n)] {
        match fs::remove_file(p) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// **Lets go what a kill left of runs never renamed**: a run under its
/// other name, and the pools forgotten of a run that is not there.
pub(crate) fn sweep(dir: &Path) -> io::Result<()> {
    let runs = numbers(dir)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let stray = name.starts_with(RUN) && name.ends_with(".making")
            || name
                .strip_prefix(GONE)
                .and_then(|digits| digits.parse::<u64>().ok())
                .is_some_and(|n| runs.binary_search(&n).is_err());
        if stray {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}
