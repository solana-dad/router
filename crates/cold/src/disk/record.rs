//! **One record on disk**: its length, its checksum, its bytes; and a
//! note as those bytes.
//!
//! A record is `len: u32`, `crc: u32` (CRC-32 of the bytes, the IEEE
//! polynomial), then `len` bytes, little-endian throughout. A record whose
//! length is past [`MOST`], whose bytes are not all there, or whose
//! checksum does not match is **torn**: what reads after it is not read.
//!
//! A note's bytes are `kind: u8`, the pool, its venue, its two mints,
//! `cut: u8`, the slot it was seen at, the number of its reads (`u16`) and
//! the reads, 110 bytes and 32 a read. A forget is `kind` and the pool.

use dad_source::PoolNote;
use dad_venue::info::VenueId;
use dad_venue::Address;

/// What a record's length and checksum take.
pub(crate) const HEAD: usize = 8;

/// The longest record there is: a note of [`PoolNote::MAX_READS`] reads,
/// with room to spare. A longer length is torn.
pub(crate) const MOST: usize = 16 * 1024;

/// A base entry's sort key: the mint it is kept under, the other mint,
/// the pool.
pub(crate) type Key = (Address, Address, Address);

/// A note, as the log writes it.
pub(crate) const NOTE: u8 = 1;
/// A pool forgotten, as the log writes it.
pub(crate) const FORGET: u8 = 2;
/// A note under its first mint, and under its second, as the base keeps
/// it.
pub(crate) const UNDER_FIRST: u8 = 3;
pub(crate) const UNDER_SECOND: u8 = 4;

/// What a note's bytes take, beside its reads.
pub(crate) const NOTE_FIXED: usize = 1 + 32 + 2 + 64 + 1 + 8 + 2;

const fn table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut n = 0;
    while n < 256 {
        let mut c = n as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 == 1 {
                0xEDB8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[n] = c;
        n += 1;
    }
    table
}

/// A `static`, read where it is: a `const` is copied whole (1 KiB) at
/// each read by a build without optimisation (see `dad_store`'s CRC-32C).
static TABLE: [u32; 256] = table();

/// **CRC-32** (IEEE) of `bytes`.
pub(crate) fn crc32(bytes: &[u8]) -> u32 {
    let mut c = 0xFFFF_FFFFu32;
    for b in bytes {
        c = TABLE[((c ^ u32::from(*b)) & 0xFF) as usize] ^ (c >> 8);
    }
    c ^ 0xFFFF_FFFF
}

/// Appends the record of `payload` to `out`.
pub(crate) fn frame(payload: &[u8], out: &mut Vec<u8>) {
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&crc32(payload).to_le_bytes());
    out.extend_from_slice(payload);
}

/// **The record at `at` of `buf`**: its bytes and where the next starts;
/// `None` at the end of `buf` or where the record is torn (see the
/// [module](self)), which the caller tells apart by `at == buf.len()`.
pub(crate) fn next(buf: &[u8], at: usize) -> Option<(&[u8], usize)> {
    let head = buf.get(at..at.checked_add(HEAD)?)?;
    let len = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
    let crc = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
    if len > MOST {
        return None;
    }
    let start = at + HEAD;
    let bytes = buf.get(start..start + len)?;
    (crc32(bytes) == crc).then_some((bytes, start + len))
}

/// **One step through a buffer of records**.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Step<'a> {
    /// A record that reads, and where the next starts.
    Record(&'a [u8], usize),
    /// A record of a length that fits whose bytes do not match their
    /// checksum: stepped over, the next where its length says.
    Skip(usize),
    /// Bytes that do not read as a record's head: nothing after them is
    /// found from here.
    Lost,
    /// The end of the buffer.
    End,
}

/// **The record at `at` of `buf`**, stepped over where it does not read
/// but its length fits ([`Step`]).
pub(crate) fn step(buf: &[u8], at: usize) -> Step<'_> {
    if at >= buf.len() {
        return Step::End;
    }
    let Some(head) = buf.get(at..at.saturating_add(HEAD)) else {
        return Step::Lost;
    };
    let len = u32::from_le_bytes([head[0], head[1], head[2], head[3]]) as usize;
    let crc = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
    let start = at + HEAD;
    let Some(bytes) = buf
        .get(start..start.saturating_add(len))
        .filter(|_| len <= MOST)
    else {
        return Step::Lost;
    };
    if crc32(bytes) == crc {
        Step::Record(bytes, start + len)
    } else {
        Step::Skip(start + len)
    }
}

/// Appends a note's bytes, of `kind`, to `out`.
pub(crate) fn put_note(kind: u8, n: &PoolNote, out: &mut Vec<u8>) {
    out.push(kind);
    out.extend_from_slice(n.pool.as_ref());
    out.extend_from_slice(&n.venue.0.to_le_bytes());
    out.extend_from_slice(n.mints[0].as_ref());
    out.extend_from_slice(n.mints[1].as_ref());
    out.push(u8::from(n.cut));
    out.extend_from_slice(&n.seen_slot.to_le_bytes());
    let reads = n.reads.len().min(PoolNote::MAX_READS);
    out.extend_from_slice(&(reads as u16).to_le_bytes());
    for key in &n.reads[..reads] {
        out.extend_from_slice(key.as_ref());
    }
}

/// The bytes a note's record takes, its head included.
pub(crate) fn note_len(n: &PoolNote) -> usize {
    HEAD + NOTE_FIXED + 32 * n.reads.len().min(PoolNote::MAX_READS)
}

/// Appends a forget's bytes to `out`.
pub(crate) fn put_forget(pool: &Address, out: &mut Vec<u8>) {
    out.push(FORGET);
    out.extend_from_slice(pool.as_ref());
}

fn key(bytes: &[u8], at: usize) -> Option<Address> {
    let slice: [u8; 32] = bytes.get(at..at + 32)?.try_into().ok()?;
    Some(Address::new_from_array(slice))
}

/// **The mint and other mint a base entry's bytes are kept under**,
/// read without the rest: `None` where they do not read as an entry.
pub(crate) fn under(bytes: &[u8]) -> Option<(Address, Address)> {
    let (first, second) = (key(bytes, 35)?, key(bytes, 67)?);
    match *bytes.first()? {
        UNDER_FIRST => Some((first, second)),
        UNDER_SECOND => Some((second, first)),
        _ => None,
    }
}

/// **What a base entry's bytes say beside its reads**, read without
/// them: its side, its key (the mint it is kept under, the other mint,
/// the pool), whether its reads were cut and the slot it was seen at.
/// `None` where the bytes do not read as an entry of a note.
pub(crate) fn entry_head(bytes: &[u8]) -> Option<(u8, Key, bool, u64)> {
    let (mint, other) = under(bytes)?;
    let pool = key(bytes, 1)?;
    let cut = match *bytes.get(99)? {
        0 => false,
        1 => true,
        _ => return None,
    };
    let seen = u64::from_le_bytes(bytes.get(100..108)?.try_into().ok()?);
    let count = u16::from_le_bytes(bytes.get(108..110)?.try_into().ok()?) as usize;
    (count <= PoolNote::MAX_READS && bytes.len() == NOTE_FIXED + 32 * count).then_some((
        bytes[0],
        (mint, other, pool),
        cut,
        seen,
    ))
}

/// **What a record says**, read back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Said {
    /// A note, of its kind ([`NOTE`], [`UNDER_FIRST`], [`UNDER_SECOND`]).
    Note(u8, PoolNote),
    Forget(Address),
}

/// **Reads a record's bytes back**: `None` where they do not read as a
/// note or a forget, every byte accounted for.
pub(crate) fn read(bytes: &[u8]) -> Option<Said> {
    let kind = *bytes.first()?;
    match kind {
        FORGET if bytes.len() == 33 => Some(Said::Forget(key(bytes, 1)?)),
        NOTE | UNDER_FIRST | UNDER_SECOND => {
            let pool = key(bytes, 1)?;
            let venue = VenueId(u16::from_le_bytes(bytes.get(33..35)?.try_into().ok()?));
            let mints = [key(bytes, 35)?, key(bytes, 67)?];
            let cut = match *bytes.get(99)? {
                0 => false,
                1 => true,
                _ => return None,
            };
            let seen_slot = u64::from_le_bytes(bytes.get(100..108)?.try_into().ok()?);
            let count = u16::from_le_bytes(bytes.get(108..110)?.try_into().ok()?) as usize;
            if count > PoolNote::MAX_READS || bytes.len() != NOTE_FIXED + 32 * count {
                return None;
            }
            let reads = (0..count)
                .map(|n| key(bytes, NOTE_FIXED + 32 * n))
                .collect::<Option<Vec<_>>>()?;
            Some(Said::Note(
                kind,
                PoolNote {
                    pool,
                    venue,
                    mints,
                    reads,
                    cut,
                    seen_slot,
                },
            ))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_checksum_is_crc32_of_the_ieee_polynomial() {
        // The check value every CRC-32 implementation is held to.
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn a_record_reads_back_and_a_torn_one_does_not() {
        let note = PoolNote::new(
            Address::new_from_array([1; 32]),
            VenueId(7),
            [
                Address::new_from_array([2; 32]),
                Address::new_from_array([3; 32]),
            ],
            [Address::new_from_array([4; 32])],
            99,
        );
        let mut payload = Vec::new();
        put_note(NOTE, &note, &mut payload);
        let mut buf = Vec::new();
        frame(&payload, &mut buf);
        assert_eq!(buf.len(), note_len(&note));
        let (bytes, end) = next(&buf, 0).unwrap();
        assert_eq!(end, buf.len());
        assert_eq!(read(bytes), Some(Said::Note(NOTE, note)));
        // Every cut of it is torn, and a byte changed is.
        for cut in 0..buf.len() {
            assert!(next(&buf[..cut], 0).is_none(), "cut at {cut}");
        }
        let mut changed = buf.clone();
        changed[20] ^= 1;
        assert!(next(&changed, 0).is_none());
    }
}
