//! **The base file**: every note under each of its two mints, sorted by
//! the mint, the other mint and the pool, and a fence every 4 KiB.
//!
//! ```text
//! header   64 B   magic, version, the notes cut, the last log merged
//!                 into it, notes, entries, where the entries end, where
//!                 the fences start, the fences' checksum, the header's
//!                 checksum
//! entries         one record each (`record`): a note under one of its
//!                 mints, in the order of (that mint, the other, the pool)
//! fences   24 B   one a block of at least 4 KiB of entries: the first
//!                 eight bytes of the mint and of the other mint of the
//!                 block's first entry, and where that entry starts
//! ```
//!
//! The fences are read once, at the open, and kept in memory; a lookup is
//! a binary search among them and one positioned read of the blocks that
//! can hold the mint (and the pair), no mapping of the file. The file is
//! written whole by a merge, under another name, synced, then renamed
//! over the last one: a reader never sees half of one.

use std::fs::File;
use std::io::{self, BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use dad_source::PoolNote;
use dad_venue::Address;

use super::record::{self, Said, UNDER_FIRST, UNDER_SECOND};

const MAGIC: [u8; 8] = *b"DADCOLD1";
const VERSION: u32 = 1;
/// What the header takes.
pub(crate) const HEADER: u64 = 64;
/// A block of entries a fence stands for, at least.
pub(crate) const BLOCK: u64 = 4_096;
/// What a fence takes, on disk and in memory.
pub(crate) const FENCE: u64 = 24;
/// The blocks a lookup reads at once: a mint of a few hundred notes is
/// one positioned read.
pub(crate) const GROUP: usize = 16;

/// **What a lookup of the base found** beside its notes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Of {
    /// Records that did not read.
    pub unread: u64,
    /// More entries of the mint than it was asked for: it stopped.
    pub past: bool,
}

/// **Where a block starts**: the first eight bytes of its first entry's
/// mint and other mint, and the entry's offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Fence {
    key: [u8; 16],
    at: u64,
}

/// The fence key of an entry of `mint` and `other`.
fn fence_key(mint: &Address, other: &Address) -> [u8; 16] {
    let mut key = [0u8; 16];
    key[..8].copy_from_slice(&mint.as_array()[..8]);
    key[8..].copy_from_slice(&other.as_array()[..8]);
    key
}

/// **Where the next record that reads starts in `buf`**, from `at` on,
/// byte by byte; the end of `buf` where none does.
fn resync(buf: &[u8], mut at: usize) -> usize {
    while at < buf.len() {
        if matches!(record::step(buf, at), record::Step::Record(..)) {
            return at;
        }
        at += 1;
    }
    buf.len()
}

/// An entry's sort key: its mint, the other mint, the pool.
pub(crate) fn entry_key(side: u8, n: &PoolNote) -> (Address, Address, Address) {
    let (mint, other) = if side == UNDER_SECOND {
        (n.mints[1], n.mints[0])
    } else {
        (n.mints[0], n.mints[1])
    };
    (mint, other, n.pool)
}

/// The sides a note is kept under: both mints, once where they are one.
pub(crate) fn sides(n: &PoolNote) -> &'static [u8] {
    if n.mints[0] == n.mints[1] {
        &[UNDER_FIRST]
    } else {
        &[UNDER_FIRST, UNDER_SECOND]
    }
}

/// What a base file's header says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Header {
    /// The last log merged into it: logs up to it are in it.
    pub merged_to: u64,
    pub notes: u64,
    /// The notes whose reads were cut at [`PoolNote::MAX_READS`].
    pub cut: u32,
    pub entries: u64,
    data_end: u64,
    fences_at: u64,
    fences_crc: u32,
}

impl Header {
    fn bytes(&self) -> [u8; HEADER as usize] {
        let mut out = [0u8; HEADER as usize];
        out[..8].copy_from_slice(&MAGIC);
        out[8..12].copy_from_slice(&VERSION.to_le_bytes());
        out[12..16].copy_from_slice(&self.cut.to_le_bytes());
        out[16..24].copy_from_slice(&self.merged_to.to_le_bytes());
        out[24..32].copy_from_slice(&self.notes.to_le_bytes());
        out[32..40].copy_from_slice(&self.entries.to_le_bytes());
        out[40..48].copy_from_slice(&self.data_end.to_le_bytes());
        out[48..56].copy_from_slice(&self.fences_at.to_le_bytes());
        out[56..60].copy_from_slice(&self.fences_crc.to_le_bytes());
        let crc = record::crc32(&out[..60]);
        out[60..64].copy_from_slice(&crc.to_le_bytes());
        out
    }

    fn read(b: &[u8; HEADER as usize]) -> Option<Header> {
        let u64_at = |at: usize| u64::from_le_bytes(b[at..at + 8].try_into().unwrap_or([0; 8]));
        let u32_at = |at: usize| u32::from_le_bytes(b[at..at + 4].try_into().unwrap_or([0; 4]));
        if b[..8] != MAGIC || u32_at(8) != VERSION || u32_at(60) != record::crc32(&b[..60]) {
            return None;
        }
        let header = Header {
            merged_to: u64_at(16),
            cut: u32_at(12),
            notes: u64_at(24),
            entries: u64_at(32),
            data_end: u64_at(40),
            fences_at: u64_at(48),
            fences_crc: u32_at(56),
        };
        (header.data_end >= HEADER && header.fences_at >= header.data_end).then_some(header)
    }

    /// The bytes of its entries.
    pub fn data_bytes(&self) -> u64 {
        self.data_end - HEADER
    }
}

/// **A base file, open**: its header and fences.
pub(crate) struct Base {
    file: File,
    pub header: Header,
    fences: Vec<Fence>,
}

#[cfg(unix)]
fn read_at(file: &File, buf: &mut [u8], at: u64) -> io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, buf, at)
}

#[cfg(windows)]
fn read_at(file: &File, mut buf: &mut [u8], mut at: u64) -> io::Result<()> {
    while !buf.is_empty() {
        match std::os::windows::fs::FileExt::seek_read(file, buf, at)? {
            0 => return Err(io::ErrorKind::UnexpectedEof.into()),
            n => {
                buf = &mut buf[n..];
                at += n as u64;
            }
        }
    }
    Ok(())
}

fn bad(why: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, why.to_string())
}

impl Base {
    /// **Opens the base file at `path`**: `None` where there is none; an
    /// error where it does not read (its header, its length or its
    /// fences).
    pub fn open(path: &Path) -> io::Result<Option<Base>> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        let len = file.metadata()?.len();
        let mut head = [0u8; HEADER as usize];
        if len < HEADER {
            return Err(bad("a base file shorter than its header"));
        }
        read_at(&file, &mut head, 0)?;
        let header = Header::read(&head).ok_or_else(|| bad("a base file's header"))?;
        let span = len
            .checked_sub(header.fences_at)
            .filter(|span| span % FENCE == 0 && header.data_end <= len)
            .ok_or_else(|| bad("a base file's length"))?;
        let mut bytes = vec![0u8; span as usize];
        read_at(&file, &mut bytes, header.fences_at)?;
        if record::crc32(&bytes) != header.fences_crc {
            return Err(bad("a base file's fences"));
        }
        let fences = bytes
            .as_chunks::<{ FENCE as usize }>()
            .0
            .iter()
            .map(|c| Fence {
                key: c[..16].try_into().unwrap_or([0; 16]),
                at: u64::from_le_bytes(c[16..24].try_into().unwrap_or([0; 8])),
            })
            .collect::<Vec<_>>();
        let ordered = fences
            .windows(2)
            .all(|w| w[0].key <= w[1].key && w[0].at < w[1].at);
        let inside = fences
            .iter()
            .all(|f| (HEADER..header.data_end).contains(&f.at));
        if !ordered || !inside || (fences.is_empty() != (header.entries == 0)) {
            return Err(bad("a base file's fences"));
        }
        Ok(Some(Base {
            file,
            header,
            fences,
        }))
    }

    /// The fences it keeps in memory.
    pub fn fences(&self) -> usize {
        self.fences.len()
    }

    /// **The blocks that can hold entries whose fence key is within
    /// `lo..=hi`**, as fences: from the block before the first fence at
    /// `lo` or past it, to the first fence past `hi`.
    fn span(&self, lo: [u8; 16], hi: [u8; 16]) -> (usize, usize) {
        let first = self.fences.partition_point(|f| f.key < lo);
        let start = first.saturating_sub(1);
        let end = self.fences.partition_point(|f| f.key <= hi);
        (start, end.max(start))
    }

    /// Where the block of fence `at` starts; the end of the entries past
    /// the last.
    fn at(&self, at: usize) -> u64 {
        self.fences.get(at).map_or(self.header.data_end, |f| f.at)
    }

    /// **The notes it holds of `mint`**, and of `pair` too where given,
    /// appended to `out` in the order of the other mint and the pool, each
    /// as kept under `mint`. Read a group of [`GROUP`] blocks at a time,
    /// each one positioned read; asked by mint alone, it stops past `most`
    /// entries of the mint, counted before any is read whole
    /// ([`Of::past`], `out` then not all there is).
    pub fn of(
        &self,
        mint: &Address,
        pair: Option<&Address>,
        most: usize,
        buf: &mut Vec<u8>,
        out: &mut Vec<PoolNote>,
    ) -> io::Result<Of> {
        let (lo, hi) = match pair {
            Some(other) => (fence_key(mint, other), fence_key(mint, other)),
            None => {
                let mut lo = [0u8; 16];
                lo[..8].copy_from_slice(&mint.as_array()[..8]);
                let mut hi = [0xFFu8; 16];
                hi[..8].copy_from_slice(&mint.as_array()[..8]);
                (lo, hi)
            }
        };
        let (start, end) = self.span(lo, hi);
        let mut of = Of::default();
        let matches = |bytes: &[u8]| {
            record::under(bytes).map(|(m, other)| m == *mint && pair.is_none_or(|p| *p == other))
        };
        // Asked by mint over more than one read: its entries counted first,
        // none read whole, and nothing more read past `most`.
        if pair.is_none() && end - start > GROUP {
            let mut found = 0usize;
            let mut group = start;
            while group < end {
                let next = (group + GROUP).min(end);
                self.read_blocks(group, next, buf)?;
                group = next;
                let mut at = 0;
                loop {
                    match record::step(buf, at) {
                        record::Step::Record(bytes, after) => {
                            at = after;
                            found += usize::from(matches(bytes) == Some(true));
                        }
                        record::Step::Skip(after) => at = after,
                        record::Step::Lost | record::Step::End => break,
                    }
                }
                if found > most {
                    of.past = true;
                    return Ok(of);
                }
            }
        }
        let mut found = 0usize;
        let mut group = start;
        while group < end {
            let next = (group + GROUP).min(end);
            self.read_blocks(group, next, buf)?;
            group = next;
            let mut at = 0;
            let mut whole = Vec::new();
            // A record that does not read is stepped over where its length
            // fits, the rest of its block read from the next fence where
            // not; either way counted.
            loop {
                match record::step(buf, at) {
                    record::Step::Record(bytes, after) => {
                        match matches(bytes) {
                            None => of.unread += 1,
                            Some(true) => whole.push((at, after)),
                            Some(false) => {}
                        }
                        at = after;
                    }
                    record::Step::Skip(after) => {
                        of.unread += 1;
                        at = after;
                    }
                    record::Step::Lost => {
                        // On byte by byte to the next record that reads.
                        of.unread += 1;
                        at = resync(buf, at + 1);
                    }
                    record::Step::End => break,
                }
            }
            found += whole.len();
            if pair.is_none() && found > most {
                of.past = true;
                return Ok(of);
            }
            // Only the entries of the mint are read whole.
            for (from, to) in whole {
                match record::next(&buf[from..to], 0).and_then(|(bytes, _)| record::read(bytes)) {
                    Some(Said::Note(_, n)) => out.push(n),
                    _ => of.unread += 1,
                }
            }
        }
        Ok(of)
    }

    /// The blocks of fences `from..to` read into `buf`, one positioned
    /// read.
    fn read_blocks(&self, from: usize, to: usize, buf: &mut Vec<u8>) -> io::Result<()> {
        let (start, end) = (self.at(from), self.at(to));
        buf.clear();
        buf.resize(end.saturating_sub(start) as usize, 0);
        read_at(&self.file, buf, start)
    }

    /// **Every entry, in order**, read once from the start: what a merge
    /// streams, through a reader of `buffer` bytes.
    pub fn entries(&self, buffer: usize) -> io::Result<Entries> {
        let mut file = self.file.try_clone()?;
        file.seek(SeekFrom::Start(HEADER))?;
        Ok(Entries {
            reader: BufReader::with_capacity(buffer, file),
            at: HEADER,
            end: self.header.data_end,
            fences: self.fences.iter().map(|f| f.at).collect(),
            buf: Vec::new(),
            unread: 0,
        })
    }
}

/// **A file's entries, streamed** ([`Base::entries`]): each entry's head
/// ([`Raw`]), its record's bytes as they are on disk, and its note read
/// whole only where asked. A record that does not read is stepped over
/// where its length fits, and the stream goes on from the next fence where
/// not; each is counted in `unread`.
pub(crate) struct Entries {
    reader: BufReader<File>,
    at: u64,
    end: u64,
    fences: Vec<u64>,
    buf: Vec<u8>,
    pub unread: u64,
}

/// **An entry's head**: what a merge needs of it without its reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Raw {
    pub side: u8,
    /// The mint it is kept under, the other mint, the pool.
    pub key: (Address, Address, Address),
    pub cut: bool,
    pub seen: u64,
}

impl Entries {
    /// **The next entry's head**, its record checked and kept for
    /// [`Entries::record`] and [`Entries::note`].
    pub fn next_raw(&mut self) -> Option<Raw> {
        loop {
            if self.at >= self.end {
                return None;
            }
            let mut head = [0u8; record::HEAD];
            let len = self
                .reader
                .read_exact(&mut head)
                .ok()
                .map(|()| u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize)
                .filter(|len| {
                    *len <= record::MOST && self.at + (record::HEAD + len) as u64 <= self.end
                });
            let Some(len) = len else {
                // Bytes that do not read as a head: on byte by byte to the
                // next record that reads, no further than the next fence,
                // where an entry starts.
                self.unread += 1;
                let here = self.at;
                let fence = self
                    .fences
                    .iter()
                    .copied()
                    .find(|f| *f > here)
                    .unwrap_or(self.end);
                let mut block = vec![0u8; (fence - here) as usize];
                self.reader.seek(SeekFrom::Start(here)).ok()?;
                self.reader.read_exact(&mut block).ok()?;
                let next = here + resync(&block, 1) as u64;
                self.reader.seek(SeekFrom::Start(next)).ok()?;
                self.at = next;
                continue;
            };
            self.buf.clear();
            self.buf.extend_from_slice(&head);
            self.buf.resize(record::HEAD + len, 0);
            if self
                .reader
                .read_exact(&mut self.buf[record::HEAD..])
                .is_err()
            {
                self.unread += 1;
                return None;
            }
            self.at += self.buf.len() as u64;
            let raw = record::next(&self.buf, 0)
                .and_then(|(bytes, _)| record::entry_head(bytes))
                .map(|(side, key, cut, seen)| Raw {
                    side,
                    key,
                    cut,
                    seen,
                });
            match raw {
                Some(raw) => return Some(raw),
                // Its length fits: stepped over.
                None => self.unread += 1,
            }
        }
    }

    /// The last entry's record, its length and checksum with it.
    pub fn record(&self) -> &[u8] {
        &self.buf
    }

    /// The last entry's note, read whole.
    pub fn note(&self) -> Option<PoolNote> {
        match record::read(self.buf.get(record::HEAD..)?)? {
            Said::Note(_, n) => Some(n),
            Said::Forget(_) => None,
        }
    }
}

/// **Writes a base file**, entries in their order ([`BaseWriter::push`]),
/// then its fences and its header ([`BaseWriter::finish`]).
pub(crate) struct BaseWriter {
    out: BufWriter<File>,
    at: u64,
    block_from: Option<u64>,
    fences: Vec<Fence>,
    header: Header,
    last: Option<(Address, Address, Address)>,
    buf: Vec<u8>,
    payload: Vec<u8>,
}

impl BaseWriter {
    /// A base file at `path`, made anew.
    pub fn create(path: &Path) -> io::Result<BaseWriter> {
        let mut out = BufWriter::with_capacity(1 << 20, File::create(path)?);
        out.write_all(&[0u8; HEADER as usize])?;
        Ok(BaseWriter {
            out,
            at: HEADER,
            block_from: None,
            fences: Vec::new(),
            header: Header::default(),
            last: None,
            buf: Vec::new(),
            payload: Vec::new(),
        })
    }

    /// **Writes `n` under `side`**; an entry out of order is an error.
    pub fn push(&mut self, side: u8, n: &PoolNote) -> io::Result<()> {
        let key = entry_key(side, n);
        if self.last.is_some_and(|last| last >= key) {
            return Err(bad("a base file's entries out of order"));
        }
        self.last = Some(key);
        self.fence(key);
        self.payload.clear();
        record::put_note(side, n, &mut self.payload);
        self.buf.clear();
        record::frame(&self.payload, &mut self.buf);
        self.out.write_all(&self.buf)?;
        self.at += self.buf.len() as u64;
        self.header.entries += 1;
        if side == UNDER_FIRST {
            self.header.notes += 1;
            self.header.cut += u32::from(n.cut);
        }
        Ok(())
    }

    /// **Writes an entry of another base as it was read**: its head and
    /// its record's bytes, checked when read.
    pub fn push_raw(&mut self, raw: &Raw, record: &[u8]) -> io::Result<()> {
        if self.last.is_some_and(|last| last >= raw.key) {
            return Err(bad("a base file's entries out of order"));
        }
        self.last = Some(raw.key);
        self.fence(raw.key);
        self.out.write_all(record)?;
        self.at += record.len() as u64;
        self.header.entries += 1;
        if raw.side == UNDER_FIRST {
            self.header.notes += 1;
            self.header.cut += u32::from(raw.cut);
        }
        Ok(())
    }

    /// A fence where a block starts at the entry of `key`.
    fn fence(&mut self, key: (Address, Address, Address)) {
        if self.block_from.is_none_or(|from| self.at - from >= BLOCK) {
            self.block_from = Some(self.at);
            self.fences.push(Fence {
                key: fence_key(&key.0, &key.1),
                at: self.at,
            });
        }
    }

    /// **Ends the file**: its fences, its header saying `merged_to`, then
    /// its bytes synced to the disk. What it wrote, in bytes.
    pub fn finish(mut self, merged_to: u64) -> io::Result<Header> {
        self.header.merged_to = merged_to;
        self.header.data_end = self.at;
        self.header.fences_at = self.at;
        let mut fences = Vec::with_capacity(self.fences.len() * FENCE as usize);
        for f in &self.fences {
            fences.extend_from_slice(&f.key);
            fences.extend_from_slice(&f.at.to_le_bytes());
        }
        self.header.fences_crc = record::crc32(&fences);
        self.out.write_all(&fences)?;
        let mut file = self.out.into_inner().map_err(|e| e.into_error())?;
        file.seek(SeekFrom::Start(0))?;
        file.write_all(&self.header.bytes())?;
        file.sync_all()?;
        Ok(self.header)
    }
}
