//! **Saving**: what the store holds, read a few hundred rows a lock and
//! written with no lock held, freshest first, into a file beside the old.

use std::fs::{self, File};
use std::io::{self, BufReader, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use dad_venue::Address;
use dad_wire::pda::sha256v;

use super::format::{
    Block, Footer, Header, Record, ACCOUNTS, ACCOUNT_FIXED, BLOCK_HEADER, FOOTER, HEADER, MAX_DATA,
    OPEN, RAW, STOPPED, VERSION, WANTED,
};
use super::load::checked;
use super::{sibling, Left, Pool, BANDS, BLOCK, HOLD, SUSPECT};
use crate::api::{Class, Store};
use crate::histogram::BUCKET_SLOTS;
use crate::keys::Hasher;
use crate::owners::OVERFLOW;
use crate::row::{Flags, Row, State};

/// **What a save is asked.**
#[derive(Debug, Clone, Copy)]
pub struct Save<'a> {
    /// The file. Beside it: `.new` while it is written, `.prev` the one it
    /// replaced, `.suspect` one that replaced nothing.
    pub path: &'a Path,
    /// The most bytes it writes (`snapshot.max_gb`); `None`: no bound.
    pub max_bytes: Option<u64>,
    /// What the registry the router runs with is, as its caller says it,
    /// and the chain it follows (its genesis hash): a file is loaded only
    /// by a router of both ([`fingerprint`](super::fingerprint)).
    pub registry: [u8; 32],
    pub chain: [u8; 32],
    /// When it is written, in seconds since 1970.
    pub unix_s: u64,
}

/// **What ended a save before everything was written.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ended {
    /// Its bound, `snapshot.max_gb`.
    Bound,
    /// The disk was full: the block it was writing was cut away.
    FullDisk,
}

/// **Where a save's file went.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kept {
    /// It is the snapshot now; the one it replaced, if any, is `.prev`.
    Current,
    /// It holds under a tenth of the records the snapshot held, from a
    /// store holding under a tenth of its bound: a store that lost what it
    /// held. It is `.suspect`, and replaced nothing.
    Suspect {
        /// The records of the snapshot it did not replace.
        last: u64,
    },
}

/// **What a save wrote.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Saved {
    pub kept: Kept,
    /// The store's head when it began; 0 where it had none.
    pub head: u64,
    pub blocks: u32,
    /// The records written: accounts, then pools.
    pub accounts: u64,
    pub pools: u64,
    /// The file's length.
    pub bytes: u64,
    /// What it left out, and why it ended early.
    pub left_out: Left,
    pub ended: Option<Ended>,
    /// The least slot of the accounts written; 0: none.
    pub least_kept: u64,
    /// The longest it held a shard's lock, and the most rows' places it
    /// looked at under one.
    pub longest_hold: Duration,
    pub most_places_a_hold: u32,
}

impl Saved {
    /// What the store and its pools held: what it wrote and left out.
    pub fn held(&self) -> u64 {
        self.accounts + self.pools + self.left_out.records
    }
}

/// **Saves `store` and the pools of `pools` to `save.path`.**
///
/// The file is written as `.new` beside it and made durable; then, where
/// it is not suspect, the file it replaces becomes `.prev` (any older one
/// goes) and it takes its name; a suspect one becomes `.suspect`. An error
/// of the disk other than a full one fails the save and leaves the files
/// as they were. One save at a time a file: the caller's.
///
/// A store's shard is read under its lock a [`HOLD`] places at a time:
/// the rows in the band being written are cloned (each account's bytes
/// shared, not copied) and the lock let go before a byte of them is
/// written. The writer waits at most for one such clone.
pub fn save(
    store: &Store,
    pools: &mut dyn Iterator<Item = Pool>,
    save: &Save<'_>,
) -> io::Result<Saved> {
    let new = sibling(save.path, ".new");
    let written = (|| {
        let mut file = File::create(&new)?;
        let saved = write(store, pools, save, BLOCK, &mut file)?;
        file.sync_all()?;
        Ok(saved)
    })();
    let mut saved = match written {
        Ok(saved) => saved,
        Err(e) => {
            let _ = fs::remove_file(&new);
            return Err(e);
        }
    };
    let last = held_by(save.path, &super::fingerprint(&save.registry, &save.chain));
    let collapsed = last.is_some_and(|last| saved.held().saturating_mul(SUSPECT) < last)
        && holds_under_a_tenth(store);
    if collapsed {
        fs::rename(&new, sibling(save.path, ".suspect"))?;
        saved.kept = Kept::Suspect {
            last: last.unwrap_or(0),
        };
    } else {
        let prev = sibling(save.path, ".prev");
        match fs::remove_file(&prev) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        if save.path.exists() && fs::hard_link(save.path, &prev).is_err() {
            fs::rename(save.path, &prev)?;
        }
        fs::rename(&new, save.path)?;
    }
    let dir = match save.path.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    File::open(dir)?.sync_all()?;
    Ok(saved)
}

/// **The records the snapshot at `path` held**, written and left out, as
/// its footer says: of a file this router would load, its header and
/// every block's header named by the footer's digest
/// ([`checked`](super::load::checked)); `None` for any other, which a
/// save does not weigh itself against.
fn held_by(path: &Path, fingerprint: &[u8; 32]) -> Option<u64> {
    let f = checked(BufReader::new(File::open(path).ok()?), fingerprint)?;
    Some(f.records.saturating_add(f.left_records))
}

/// Whether the store holds under a tenth of its bound (always, with no
/// bound): a store at a bound lowered since the last snapshot is not one
/// that collapsed.
fn holds_under_a_tenth(store: &Store) -> bool {
    let Some(part) = store.rows_part else {
        return true;
    };
    let bound = store.ledger.bound(part);
    bound == u64::MAX || store.held().saturating_mul(SUSPECT) < bound
}

/// **Where a save's bytes go**: a file, or what a test makes of one.
pub(crate) trait Out {
    /// All of `bytes`, after what was put; an error of a full disk may
    /// come after part of them.
    fn put(&mut self, bytes: &[u8]) -> io::Result<()>;
    /// What was put cut back to its first `len` bytes, the next put after
    /// them.
    fn cut(&mut self, len: u64) -> io::Result<()>;
}

impl Out for File {
    fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.write_all(bytes)
    }

    fn cut(&mut self, len: u64) -> io::Result<()> {
        self.set_len(len)?;
        self.seek(SeekFrom::Start(len)).map(|_| ())
    }
}

/// Whether `e` says the disk is full.
fn full(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    )
}

/// **The file as it is written**: the block being filled, what was put,
/// and what was left out.
struct Emit<'o, O: Out> {
    out: &'o mut O,
    max: u64,
    block_len: usize,
    header: [u8; HEADER],
    /// The block being filled: room for its header, then its records.
    block: Vec<u8>,
    kind: u8,
    records: u32,
    freshest: u64,
    least: u64,
    /// What was put: the header and every whole block.
    put: u64,
    /// Each block put.
    marks: Vec<Mark>,
    left: Left,
    ended: Option<Ended>,
}

/// **A block put**: where it begins, what it holds, its header.
struct Mark {
    start: u64,
    kind: u8,
    records: u32,
    raw: u32,
    least: u64,
    head: [u8; BLOCK_HEADER],
}

impl<'o, O: Out> Emit<'o, O> {
    fn new(out: &'o mut O, header: Header, max: Option<u64>, block_len: usize) -> io::Result<Self> {
        let header = header.bytes();
        out.put(&header)?;
        Ok(Emit {
            out,
            max: max.unwrap_or(u64::MAX),
            block_len,
            header,
            block: vec![0; BLOCK_HEADER],
            kind: 0,
            records: 0,
            freshest: 0,
            least: u64::MAX,
            put: HEADER as u64,
            marks: Vec::new(),
            left: Left::default(),
            ended: None,
        })
    }

    /// The bytes of the block being filled, its header aside.
    fn filled(&self) -> usize {
        self.block.len() - BLOCK_HEADER
    }

    /// **A record**, of `kind`, written where it fits the bound; else, and
    /// after the save ended, counted as left out.
    fn record(&mut self, kind: u8, r: &Record<'_>) -> io::Result<()> {
        let len = r.len();
        if self.ended.is_none()
            && self.records > 0
            && (kind != self.kind || self.filled() + len > self.block_len)
        {
            self.flush()?;
        }
        // The file with it, once its block and the footer are written.
        let after = self.put + (BLOCK_HEADER + self.filled() + len + FOOTER) as u64;
        if self.ended.is_none() && after > self.max {
            self.ended = Some(Ended::Bound);
        }
        if self.ended.is_some() {
            self.left.add(len);
            return Ok(());
        }
        r.write(&mut self.block);
        self.kind = kind;
        self.records += 1;
        self.freshest = self.freshest.max(r.fresh());
        self.least = self.least.min(r.fresh());
        Ok(())
    }

    /// What a record of `len` bytes would have been, left out.
    fn left_out(&mut self, len: usize) {
        self.left.add(len);
    }

    /// **The block being filled, put**: its header written before its
    /// records, its header kept. A full disk cuts what of it was put and
    /// ends the save, its records left out.
    fn flush(&mut self) -> io::Result<()> {
        if self.records == 0 {
            return Ok(());
        }
        let raw = self.filled() as u32;
        let mut head = Block {
            kind: self.kind,
            codec: RAW,
            reserved: 0,
            records: self.records,
            raw,
            stored: raw,
            crc32c: 0,
            freshest: self.freshest,
            least: self.least,
        };
        head.crc32c = head.crc_of(&self.block[BLOCK_HEADER..]);
        self.block[..BLOCK_HEADER].copy_from_slice(&head.bytes());
        match self.out.put(&self.block) {
            Ok(()) => {
                self.marks.push(Mark {
                    start: self.put,
                    kind: self.kind,
                    records: self.records,
                    raw,
                    least: self.least,
                    head: head.bytes(),
                });
                self.put += self.block.len() as u64;
            }
            Err(e) if full(&e) => {
                self.out.cut(self.put)?;
                self.ended = Some(Ended::FullDisk);
                self.left.records += u64::from(self.records);
                self.left.bytes += u64::from(raw);
            }
            Err(e) => return Err(e),
        }
        self.block.truncate(BLOCK_HEADER);
        self.records = 0;
        self.freshest = 0;
        self.least = u64::MAX;
        Ok(())
    }

    /// The records of the blocks put of accounts, or of pools.
    fn put_of(&self, accounts: bool) -> u64 {
        self.marks
            .iter()
            .filter(|m| (m.kind == ACCOUNTS) == accounts)
            .map(|m| u64::from(m.records))
            .sum()
    }

    /// The footer of the blocks put.
    fn footer(&self) -> Footer {
        let least_kept = self
            .marks
            .iter()
            .filter(|m| m.kind == ACCOUNTS)
            .map(|m| m.least)
            .min()
            .unwrap_or(0);
        let mut footer = Footer {
            blocks: self.marks.len() as u32,
            records: self.put_of(true) + self.put_of(false),
            bytes: self.put - HEADER as u64,
            left_records: self.left.records,
            left_bytes: self.left.bytes,
            least_kept,
            sha256: [0; 32],
        };
        let fields = footer.fields();
        let mut parts: Vec<&[u8]> = Vec::with_capacity(self.marks.len() + 2);
        parts.push(&self.header);
        parts.extend(self.marks.iter().map(|m| &m.head[..]));
        parts.push(&fields);
        footer.sha256 = sha256v(&parts);
        footer
    }

    /// **The last block and the footer, put.** A full disk that leaves no
    /// room for the footer cuts away the last block put, its records left
    /// out, until it fits: the file always ends with a footer that counts
    /// what it holds, or the save fails.
    fn finish(mut self, head: u64, longest_hold: Duration, most_places: u32) -> io::Result<Saved> {
        self.flush()?;
        let footer = loop {
            let footer = self.footer();
            match self.out.put(&footer.bytes()) {
                Ok(()) => break footer,
                Err(e) if full(&e) => {
                    let Some(last) = self.marks.pop() else {
                        return Err(e);
                    };
                    self.out.cut(last.start)?;
                    self.put = last.start;
                    self.left.records += u64::from(last.records);
                    self.left.bytes += u64::from(last.raw);
                    self.ended = Some(Ended::FullDisk);
                }
                Err(e) => return Err(e),
            }
        };
        Ok(Saved {
            kept: Kept::Current,
            head,
            blocks: footer.blocks,
            accounts: self.put_of(true),
            pools: self.put_of(false),
            bytes: self.put + FOOTER as u64,
            left_out: self.left,
            ended: self.ended,
            least_kept: footer.least_kept,
            longest_hold,
            most_places_a_hold: most_places,
        })
    }
}

/// An account as a save clones it under a shard's lock.
struct Copied {
    key: Address,
    /// Its owner; `None` where the store has none for its number, which
    /// must not happen: it is left out, counted.
    owner: Option<Address>,
    lamports: u64,
    slot: u64,
    wanted: bool,
    /// Its bytes, shared; `None` for an absence, and once the save ended
    /// and only their length is counted.
    data: Option<Arc<[u8]>>,
    len: usize,
}

/// The band of an account `age` slots old: 0 for the freshest.
fn band(age: u64) -> usize {
    BANDS.iter().position(|b| age < *b).unwrap_or(BANDS.len())
}

/// **How fresh `row` is, as the store forgets by it**: its slot, or, for
/// one unit's own, the later of its slot and the last quote served through
/// the unit ([`Store::used`]), read with no lock. A shared account and a
/// far array are as fresh as their own write.
fn fresh(store: &Store, row: &Row) -> u64 {
    let own = row.tenants == 1 && row.flags.class() == Class::Own;
    match store.uses.get(row.unit).filter(|_| own) {
        Some(bucket) => row.slot.max(bucket.saturating_mul(BUCKET_SLOTS)),
        None => row.slot,
    }
}

/// **Writes the snapshot of `store` and `pools` into `out`**, in blocks of
/// up to `block_len` bytes of records: the header, the pools in the order
/// given, then the accounts by bands of age ([`fresh`]), freshest first, one pass over
/// the shards a band; the footer last. A pass takes the accounts of its
/// band and those of a fresher one it finds not taken yet (written since
/// an earlier pass went by them): each account held through the save is
/// taken once, as it was when its pass read it. A place is taken for the
/// key it held: one given to another key since is not, so that an
/// account forgotten and admitted again while the save runs is taken in
/// its new place, once more where the save had taken it before (a load
/// keeps the later copy, of a higher slot).
pub(crate) fn write<O: Out>(
    store: &Store,
    pools: &mut dyn Iterator<Item = Pool>,
    save: &Save<'_>,
    block_len: usize,
    out: &mut O,
) -> io::Result<Saved> {
    let head = store.head();
    let header = Header {
        version: VERSION,
        flags: 0,
        settled: store.settled(),
        unix_s: save.unix_s,
        fingerprint: super::fingerprint(&save.registry, &save.chain),
    };
    let mut e = Emit::new(out, header, save.max_bytes, block_len)?;
    for pool in pools {
        match &pool {
            Pool::Open {
                address,
                venue,
                mint,
                freshness,
            } => e.record(
                OPEN,
                &Record::Open {
                    address: *address,
                    venue: *venue,
                    mint: *mint,
                    freshness: *freshness,
                },
            )?,
            Pool::Stopped {
                address,
                slot,
                bytes,
            } if bytes.len() <= MAX_DATA => e.record(
                STOPPED,
                &Record::Stopped {
                    address: *address,
                    slot: *slot,
                    bytes,
                },
            )?,
            Pool::Stopped { bytes, .. } => e.left_out(super::format::STOPPED_FIXED + bytes.len()),
        }
    }
    let mut batch: Vec<Copied> = Vec::with_capacity(HOLD as usize);
    let (mut longest, mut most) = (Duration::ZERO, 0u32);
    // For each place of each shard, the tag of the key whose account was
    // taken there; 0: none. Four bytes a place, sized before a lock.
    let mut taken: Vec<Vec<u32>> = vec![Vec::new(); store.shards.len()];
    for pass in 0..=BANDS.len() {
        for (locked, taken) in store.shards.iter().zip(&mut taken) {
            let mut from = 0u32;
            loop {
                let count_only = e.ended.is_some();
                let places = (from + HOLD) as usize;
                if taken.len() < places {
                    taken.resize(places, 0);
                }
                let (places, more, held) = {
                    let shard = locked.read();
                    let at = Instant::now();
                    let mut place = from;
                    while place < from + HOLD {
                        let Some(row) = shard.row(place) else {
                            break;
                        };
                        let kept = match row.state() {
                            State::Present => row.lamports > 0 && !row.flags.has(Flags::PARTIAL),
                            // One no unit holds is a request's: where a coin's
                            // pools could be and are not. Read again when asked.
                            State::Absent => row.tenants > 0,
                            State::Free | State::Awaiting => false,
                        };
                        let candidate = kept
                            && !row.flags.has(Flags::PINNED)
                            && band(head.saturating_sub(fresh(store, row))) <= pass;
                        let tag = if candidate {
                            Hasher::tag(store.hasher.hash(&row.key)).max(1)
                        } else {
                            0
                        };
                        if candidate && taken[place as usize] != tag {
                            taken[place as usize] = tag;
                            let owner = match row.owner {
                                _ if row.state() == State::Absent => Some(Address::default()),
                                OVERFLOW => shard.overflow.get(&place).copied(),
                                n => store.owners.get(n),
                            };
                            let len = row.data.as_ref().map_or(0, |d| d.len());
                            let copy = !count_only && owner.is_some();
                            batch.push(Copied {
                                key: row.key,
                                owner,
                                lamports: row.lamports,
                                slot: row.slot,
                                wanted: row.flags.has(Flags::WANTED),
                                data: if copy { row.data.clone() } else { None },
                                len,
                            });
                        }
                        place += 1;
                    }
                    (place - from, shard.row(place).is_some(), at.elapsed())
                };
                longest = longest.max(held);
                most = most.max(places);
                for c in batch.drain(..) {
                    let Some(owner) = c.owner else {
                        e.left_out(ACCOUNT_FIXED + c.len);
                        continue;
                    };
                    if c.len > MAX_DATA || (c.data.is_none() && c.lamports > 0) {
                        e.left_out(ACCOUNT_FIXED + c.len);
                        continue;
                    }
                    let data: &[u8] = c.data.as_deref().unwrap_or(&[]);
                    e.record(
                        ACCOUNTS,
                        &Record::Account {
                            key: c.key,
                            owner,
                            lamports: c.lamports,
                            slot: c.slot,
                            flags: if c.wanted { WANTED } else { 0 },
                            data,
                        },
                    )?;
                }
                if !more {
                    break;
                }
                from += HOLD;
            }
        }
    }
    e.finish(head, longest, most)
}
