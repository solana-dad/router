//! **Loading**: a snapshot's records put into the store as the writer
//! puts any write, while the store has room, before the router listens.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::sync::Arc;

use dad_source::{AccountWrite, Gap, GapCause, WriteOrder};
use dad_venue::Role;

use super::format::{
    reads, Block, Footer, Header, Names, Record, Records, ACCOUNTS, BLOCK_HEADER, END, FOOTER,
    HEADER, VERSION, WANTED,
};
use super::{sibling, Left, Pool};
use crate::api::{Class, Origin, Put, UnitId, Writer};

/// **What a load is asked.**
#[derive(Debug, Clone, Copy)]
pub struct Load<'a> {
    /// The file a save wrote; where it is missing, or does not load, the
    /// one it replaced (`.prev`) is read.
    pub path: &'a Path,
    /// What the registry the router runs with is, as its caller says it.
    pub registry: [u8; 32],
    /// What chain the router follows: its genesis hash. With the registry,
    /// what a file must have been written with to be loaded
    /// ([`fingerprint`](super::fingerprint)).
    pub chain: [u8; 32],
}

/// **Why a load took nothing**: the router starts cold, and says why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cold {
    /// No file, nor one before it.
    Missing,
    /// The file could not be opened or its header read.
    Unreadable(io::ErrorKind),
    /// It does not begin as a snapshot does.
    NotASnapshot,
    /// Another layout, or flags this one does not write.
    Version { version: u16, flags: u16 },
    /// Written by a router of another registry of modules, or on another
    /// chain.
    Foreign,
}

/// **How a load ended.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing taken.
    Cold(Cold),
    /// Every block read, and the footer counts what was read and names
    /// the file as it was read: its digest checks.
    Whole,
    /// The file ends before its footer (a save cut short, a copy cut):
    /// its whole blocks were read, nothing of the one it ends in.
    Cut,
    /// A block or the footer does not read as it says (its CRC-32C, its
    /// records, its counts, the file's digest): what was before it was
    /// read, nothing of it or after it.
    Bad,
}

/// **Which file a load read.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Current,
    /// The snapshot was missing, or did not load: the one it replaced.
    Prev,
}

/// **What a load did.** Nothing in it is sized from what the file says:
/// every count is of what was read, and what only the header or the
/// footer says is told only when the file's digest checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Loaded {
    pub outcome: Outcome,
    pub source: Option<Source>,
    /// The file's header, where the file is [`Outcome::Whole`]: the slot
    /// the store followed the chain whole to when it was saved (0: none;
    /// never the store's head now), and when it was written.
    pub settled: Option<u64>,
    pub unix_s: Option<u64>,
    /// The blocks read whole.
    pub blocks: u32,
    /// Accounts put that the store did not hold.
    pub accounts: u64,
    /// Accounts the file held twice (one forgotten and admitted again
    /// while the save ran), whose later copy, of a higher slot, replaced
    /// the earlier.
    pub fresher: u64,
    /// Accounts the store held as of a later write already, or a watched
    /// input: a record replaces nothing the chain wrote.
    pub older: u64,
    /// Accounts a shard had no place for (a refusal, which must not
    /// happen).
    pub refused: u64,
    /// Pools handed on.
    pub pools: u64,
    /// The accounts not put for want of room: from the first one that
    /// would have taken the store to 90 % of its bound, every later one.
    pub no_room: Left,
    /// What the save that wrote the file left out, as its footer says,
    /// where the file is [`Outcome::Whole`].
    pub left_out: Option<Left>,
}

impl Loaded {
    /// A load that read nothing, for `why`.
    pub fn cold(why: Cold) -> Loaded {
        Loaded {
            outcome: Outcome::Cold(why),
            source: None,
            settled: None,
            unix_s: None,
            blocks: 0,
            accounts: 0,
            fresher: 0,
            older: 0,
            refused: 0,
            pools: 0,
            no_room: Left::default(),
            left_out: None,
        }
    }
}

/// **Loads the snapshot at `load.path` into the store `w` writes**, each
/// pool it holds handed to `pools`, on the writer before it is handed to
/// the writer's loop. Never an error: a file that is missing, of another
/// version, registry or chain starts the router cold (the one it replaced
/// is tried first), and one cut or bad loads what is before it; the report
/// says which.
///
/// Every account is put as [`Writer::put`] puts a write, with
/// [`Origin::Snapshot`], while what it adds leaves the store under 90 % of
/// its bound; from the first that would not, none is: they are counted,
/// and the store is left with room. A record replaces nothing the chain
/// wrote and fills no watched input; it keeps its slot, as fresh as when
/// it was saved. Where an account was put, the store's coverage begins
/// after the freshest account of the blocks read, each checked: everything
/// loaded is unverified until a repair reads it again
/// ([`crate::Store::unverified`]).
pub fn load(w: &mut Writer<'_>, load: &Load<'_>, pools: &mut dyn FnMut(Pool)) -> Loaded {
    let fingerprint = super::fingerprint(&load.registry, &load.chain);
    let current = match File::open(load.path) {
        Ok(file) => read(w, file, &fingerprint, pools),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Loaded::cold(Cold::Missing),
        Err(e) => Loaded::cold(Cold::Unreadable(e.kind())),
    };
    if !matches!(current.outcome, Outcome::Cold(_)) {
        return Loaded {
            source: Some(Source::Current),
            ..current
        };
    }
    // A cold file took nothing: the one it replaced may load.
    let prev = match File::open(sibling(load.path, ".prev")) {
        Ok(file) => read(w, file, &fingerprint, pools),
        Err(_) => return current,
    };
    if matches!(prev.outcome, Outcome::Cold(_)) {
        return current;
    }
    Loaded {
        source: Some(Source::Prev),
        ..prev
    }
}

/// **A file read whole names the slot a restart resumes from**: the slot
/// its header says settled, checked by the file's digest,
/// [`super::RESUME_MARGIN`] slots below. Every account changed since was
/// written by a block past it, and what the store holds above it is read
/// again: the start's hole is the slots past it, read by their blocks
/// where that costs less than reading everything again. A file cut short
/// or bad names none, nor one saved with no slot settled: the start reads
/// everything again.
fn resume(w: &mut Writer<'_>, loaded: &Loaded) {
    if !matches!(loaded.outcome, Outcome::Whole) || loaded.accounts == 0 {
        return;
    }
    if let Some(settled) = loaded.settled.filter(|s| *s > super::RESUME_MARGIN) {
        w.store.head.set_resume(settled - super::RESUME_MARGIN);
    }
}

/// Reads into `b` until it is full or the input ends: how many it read.
fn fill<R: Read>(r: &mut R, b: &mut [u8]) -> io::Result<usize> {
    let mut n = 0;
    while n < b.len() {
        match r.read(&mut b[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// What a record admitted as the store kept it is said to be: a role is
/// what admits a key the store does not hold, and a record is of an
/// account the store kept (a venue's, or one a unit wanted).
const KEPT: Role = Role::Other;

/// The most a store of `bound` holds and still has room: under 90 % of
/// it, as forgetting reads it.
fn most_with_room(bound: u64) -> u64 {
    let most = (u128::from(bound) * 90).div_ceil(100).saturating_sub(1);
    u64::try_from(most).unwrap_or(u64::MAX)
}

/// **The load of a snapshot from `r`**: [`load`], from the header on.
pub(crate) fn read<R: Read>(
    w: &mut Writer<'_>,
    mut r: R,
    fingerprint: &[u8; 32],
    pools: &mut dyn FnMut(Pool),
) -> Loaded {
    let mut b = [0u8; HEADER];
    match fill(&mut r, &mut b) {
        Ok(HEADER) => {}
        Ok(_) => return Loaded::cold(Cold::NotASnapshot),
        Err(e) => return Loaded::cold(Cold::Unreadable(e.kind())),
    }
    let header = match opened(&b, fingerprint) {
        Ok(header) => header,
        Err(why) => return Loaded::cold(why),
    };
    let mut loaded = Loaded {
        outcome: Outcome::Cut,
        ..Loaded::cold(Cold::Missing)
    };
    let mut names = Names::new(b);
    let (mut records, mut bytes) = (0u64, 0u64);
    // The freshest account of the blocks of accounts read, each checked.
    let mut freshest = None;
    let mut stored: Vec<u8> = Vec::new();
    let mut room = true;
    loaded.outcome = loop {
        let mut head = [0u8; FOOTER];
        let Ok(n) = fill(&mut r, &mut head[..BLOCK_HEADER]) else {
            break Outcome::Cut;
        };
        if n >= END.len() && head[..END.len()] == END {
            match footer(
                &mut r,
                &mut head,
                n,
                (loaded.blocks, records, bytes),
                &names,
            ) {
                Ok(f) => {
                    loaded.left_out = Some(Left {
                        records: f.left_records,
                        bytes: f.left_bytes,
                    });
                    loaded.settled = Some(header.settled);
                    loaded.unix_s = Some(header.unix_s);
                    break Outcome::Whole;
                }
                Err(outcome) => break outcome,
            }
        }
        if n < BLOCK_HEADER {
            break Outcome::Cut;
        }
        let mut h = [0u8; BLOCK_HEADER];
        h.copy_from_slice(&head[..BLOCK_HEADER]);
        let block = Block::read(&h);
        if !block.plausible() {
            break Outcome::Bad;
        }
        let len = u64::from(block.stored);
        // Read and checked whole, the accounts for which there is no room
        // with them: what is counted is what was read.
        stored.resize(len as usize, 0);
        match fill(&mut r, &mut stored) {
            Ok(n) if n == stored.len() => {}
            _ => break Outcome::Cut,
        }
        if block.crc_of(&stored) != block.crc32c || !reads(&block, &stored) {
            break Outcome::Bad;
        }
        if block.kind == ACCOUNTS {
            freshest = freshest.max(Some(block.freshest));
        }
        for record in Records::new(block.kind, &stored) {
            take(w, &record, &mut room, &mut loaded, pools);
        }
        names.push(h);
        loaded.blocks += 1;
        records += u64::from(block.records);
        bytes += BLOCK_HEADER as u64 + len;
    };
    if let (true, Some(freshest)) = (loaded.accounts > 0, freshest) {
        // What was loaded is as of the slots its blocks hold, the freshest
        // among them, each checked against its records: a hole from there
        // to the feed's first write, which the repair reads again. Never the
        // header's slot, which no check covers before the footer.
        w.gap(&Gap {
            last: freshest,
            resume: freshest.saturating_add(1),
            cause: GapCause::Started,
        });
    }
    resume(w, &loaded);
    loaded
}

/// **The header of a file this router loads**: a snapshot's, of this
/// version, written with `fingerprint`; else why not.
fn opened(b: &[u8; HEADER], fingerprint: &[u8; 32]) -> Result<Header, Cold> {
    let header = Header::read(b).ok_or(Cold::NotASnapshot)?;
    if header.version != VERSION || header.flags != 0 {
        return Err(Cold::Version {
            version: header.version,
            flags: header.flags,
        });
    }
    if header.fingerprint != *fingerprint {
        return Err(Cold::Foreign);
    }
    Ok(header)
}

/// **The footer of a file this router loads, checked without reading its
/// records**: of a header [`opened`] takes, every block's header as a
/// block's can be and the footer counting them and naming the file by its
/// digest, the file ending with it. What a save weighs the last snapshot
/// by ([`super::save`]); `None` for any other file.
pub(crate) fn checked<R: Read + Seek>(mut r: R, fingerprint: &[u8; 32]) -> Option<Footer> {
    let mut b = [0u8; HEADER];
    if fill(&mut r, &mut b).ok()? != HEADER {
        return None;
    }
    opened(&b, fingerprint).ok()?;
    let mut names = Names::new(b);
    let (mut blocks, mut records, mut bytes) = (0u32, 0u64, 0u64);
    loop {
        let mut head = [0u8; FOOTER];
        let n = fill(&mut r, &mut head[..BLOCK_HEADER]).ok()?;
        if n >= END.len() && head[..END.len()] == END {
            return footer(&mut r, &mut head, n, (blocks, records, bytes), &names).ok();
        }
        if n < BLOCK_HEADER {
            return None;
        }
        let mut h = [0u8; BLOCK_HEADER];
        h.copy_from_slice(&head[..BLOCK_HEADER]);
        let block = Block::read(&h);
        if !block.plausible() {
            return None;
        }
        r.seek(SeekFrom::Current(i64::from(block.stored))).ok()?;
        names.push(h);
        blocks += 1;
        records += u64::from(block.records);
        bytes += BLOCK_HEADER as u64 + u64::from(block.stored);
    }
}

/// **The footer, its first `n` bytes in `head`**: where it counts the
/// blocks, records and bytes read, its digest is that of what `names`
/// gathered, and the file ends with it; else how the load ends.
fn footer<R: Read>(
    r: &mut R,
    head: &mut [u8; FOOTER],
    n: usize,
    read: (u32, u64, u64),
    names: &Names,
) -> Result<Footer, Outcome> {
    match fill(r, &mut head[n..]) {
        Ok(k) if n + k == FOOTER => {}
        _ => return Err(Outcome::Cut),
    }
    let f = Footer::read(head).ok_or(Outcome::Bad)?;
    let mut past = [0u8; 1];
    let ends = matches!(fill(r, &mut past), Ok(0));
    let named = names.digest(&f.fields()) == Some(f.sha256);
    if (f.blocks, f.records, f.bytes) != read || !ends || !named {
        return Err(Outcome::Bad);
    }
    Ok(f)
}

/// **One record**: an account put while the store has room, a pool
/// handed on.
fn take(
    w: &mut Writer<'_>,
    record: &Record<'_>,
    room: &mut bool,
    loaded: &mut Loaded,
    pools: &mut dyn FnMut(Pool),
) {
    match *record {
        Record::Account {
            key,
            owner,
            lamports,
            slot,
            flags,
            data,
        } => {
            if !*room {
                loaded.no_room.add(record.len());
                return;
            }
            let write = AccountWrite {
                key,
                owner,
                lamports,
                data: Arc::from(data),
                slot,
                order: WriteOrder::UNKNOWN,
                cause: None,
            };
            let left = w
                .bound()
                .map(|bound| i128::from(most_with_room(bound)) - i128::from(w.store.held()));
            match w.admit_within(&write, Some(KEPT), Origin::Snapshot, left) {
                Ok(put) => {
                    w.settle();
                    match put {
                        Put::New(_) | Put::Replaced(_) => {
                            match put {
                                Put::New(_) => loaded.accounts += 1,
                                _ => loaded.fresher += 1,
                            }
                            if flags & WANTED != 0 {
                                w.want(key, UnitId::NONE, Class::Own);
                            }
                        }
                        Put::Older(_) => loaded.older += 1,
                        Put::Unwanted => loaded.refused += 1,
                    }
                }
                Err(_) => {
                    *room = false;
                    loaded.no_room.add(record.len());
                }
            }
        }
        Record::Open {
            address,
            venue,
            mint,
            freshness,
        } => {
            loaded.pools += 1;
            pools(Pool::Open {
                address,
                venue,
                mint,
                freshness,
            });
        }
        Record::Stopped {
            address,
            slot,
            bytes,
        } => {
            loaded.pools += 1;
            pools(Pool::Stopped {
                address,
                slot,
                bytes: Arc::from(bytes),
            });
        }
    }
}
