//! **The file's bytes**: the header, the blocks and their records, the
//! footer, each field little-endian at the place the [module](super)'s
//! table gives it, and the CRC-32C a block is checked with.
//!
//! Nothing here reads a default for bytes that do not read: a field out
//! of its range, a flag no version writes, a record that runs past its
//! block, a count that is not the block's, is a block that does not read.

use dad_venue::Address;
use dad_wire::pda::sha256v;

/// The file's first eight bytes.
pub const MAGIC: [u8; 8] = *b"DADSNAP1";
/// The footer's first four bytes.
pub const END: [u8; 4] = *b"END1";
/// The layout this code writes and reads; any other starts cold.
pub const VERSION: u16 = 1;

/// The header's length.
pub const HEADER: usize = 60;
/// A block's header's length.
pub const BLOCK_HEADER: usize = 36;
/// The footer's length.
pub const FOOTER: usize = 80;

/// A block of accounts.
pub const ACCOUNTS: u8 = 1;
/// A block of pools that were open, found from their mint.
pub const OPEN: u8 = 2;
/// A block of pools that stopped, with the bytes they last traded on.
pub const STOPPED: u8 = 3;

/// The codec of a block's bytes as they are: the only one.
pub const RAW: u8 = 0;

/// An account record's length before its bytes.
pub const ACCOUNT_FIXED: usize = 32 + 32 + 8 + 8 + 2 + 4;
/// An open pool's record's length.
pub const OPEN_LEN: usize = 32 + 2 + 32 + 8;
/// A stopped pool's record's length before its bytes.
pub const STOPPED_FIXED: usize = 32 + 8 + 4;

/// An account record's flag: a unit wanted the account.
pub const WANTED: u16 = 1;

/// **The most bytes an account has on chain** (10 MiB): a record of more
/// is not written, and a block that says it holds one does not read.
pub const MAX_DATA: usize = 10 << 20;
/// **The most a block's bytes may be**: the bytes of one account of the
/// most bytes there are, which a block holds alone. A header that says
/// more is not believed, and nothing is sized from it.
pub const MAX_BLOCK: usize = ACCOUNT_FIXED + MAX_DATA;

/// **The header**: what the file is, of which store, written when.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Header {
    pub version: u16,
    pub flags: u16,
    /// The slot the store followed the chain whole to when the save began
    /// ([`crate::Store::settled`]), which a restart resumes below; 0 where
    /// it had none.
    pub settled: u64,
    /// When it was written, in seconds since 1970.
    pub unix_s: u64,
    /// What the router that wrote it ran with: its registry of modules and
    /// its chain ([`fingerprint`](super::fingerprint)).
    pub fingerprint: [u8; 32],
}

impl Header {
    pub fn bytes(&self) -> [u8; HEADER] {
        let mut b = [0u8; HEADER];
        b[0..8].copy_from_slice(&MAGIC);
        b[8..10].copy_from_slice(&self.version.to_le_bytes());
        b[10..12].copy_from_slice(&self.flags.to_le_bytes());
        b[12..20].copy_from_slice(&self.settled.to_le_bytes());
        b[20..28].copy_from_slice(&self.unix_s.to_le_bytes());
        b[28..60].copy_from_slice(&self.fingerprint);
        b
    }

    /// The header of `b`; `None` where it is not a snapshot's.
    pub fn read(b: &[u8; HEADER]) -> Option<Header> {
        (b[0..8] == MAGIC).then(|| Header {
            version: u16_at(b, 8),
            flags: u16_at(b, 10),
            settled: u64_at(b, 12),
            unix_s: u64_at(b, 20),
            fingerprint: array_at(b, 28),
        })
    }
}

/// **A block's header.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Block {
    pub kind: u8,
    pub codec: u8,
    pub reserved: u16,
    pub records: u32,
    /// Its records' bytes.
    pub raw: u32,
    /// Its bytes as the file holds them: `raw`, the codec being raw.
    pub stored: u32,
    /// Of the other 32 bytes of the header, then the stored bytes.
    pub crc32c: u32,
    /// The freshest and least fresh of its records: an account's or a
    /// stopped pool's slot, an open pool's freshness.
    pub freshest: u64,
    pub least: u64,
}

impl Block {
    pub fn bytes(&self) -> [u8; BLOCK_HEADER] {
        let mut b = [0u8; BLOCK_HEADER];
        b[0] = self.kind;
        b[1] = self.codec;
        b[2..4].copy_from_slice(&self.reserved.to_le_bytes());
        b[4..8].copy_from_slice(&self.records.to_le_bytes());
        b[8..12].copy_from_slice(&self.raw.to_le_bytes());
        b[12..16].copy_from_slice(&self.stored.to_le_bytes());
        b[16..20].copy_from_slice(&self.crc32c.to_le_bytes());
        b[20..28].copy_from_slice(&self.freshest.to_le_bytes());
        b[28..36].copy_from_slice(&self.least.to_le_bytes());
        b
    }

    pub fn read(b: &[u8; BLOCK_HEADER]) -> Block {
        Block {
            kind: b[0],
            codec: b[1],
            reserved: u16_at(b, 2),
            records: u32_at(b, 4),
            raw: u32_at(b, 8),
            stored: u32_at(b, 12),
            crc32c: u32_at(b, 16),
            freshest: u64_at(b, 20),
            least: u64_at(b, 28),
        }
    }

    /// **Whether the header can be a block's**, before a byte of its
    /// bytes is read: a kind and a codec this version writes, its bytes
    /// within [`MAX_BLOCK`] and as many as it says it holds, at least one
    /// record and no more than its bytes can hold. Nothing is read or
    /// sized from a header that cannot be.
    pub fn plausible(&self) -> bool {
        let least = match self.kind {
            ACCOUNTS => ACCOUNT_FIXED,
            OPEN => OPEN_LEN,
            STOPPED => STOPPED_FIXED,
            _ => return false,
        };
        self.codec == RAW
            && self.reserved == 0
            && self.stored == self.raw
            && self.raw as usize <= MAX_BLOCK
            && self.records >= 1
            && self.records as usize <= self.raw as usize / least
            && self.least <= self.freshest
    }

    /// The CRC-32C of the header but its own field, then `stored`.
    pub fn crc_of(&self, stored: &[u8]) -> u32 {
        let b = self.bytes();
        crc32c(crc32c(crc32c(0, &b[..16]), &b[20..]), stored)
    }
}

/// **The footer**: what the file holds, what its save left out, and the
/// file's digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Footer {
    pub blocks: u32,
    pub records: u64,
    /// The bytes of its blocks, headers with them.
    pub bytes: u64,
    /// What its bound or a full disk left out: records, and their bytes.
    pub left_records: u64,
    pub left_bytes: u64,
    /// The least slot of the accounts it holds; 0: none.
    pub least_kept: u64,
    /// SHA-256 of the header, every block's header (its CRC-32C with it)
    /// in order, and the footer's 48 bytes before it.
    pub sha256: [u8; 32],
}

impl Footer {
    /// The 48 bytes before the digest.
    pub fn fields(&self) -> [u8; 48] {
        let mut b = [0u8; 48];
        b[0..4].copy_from_slice(&END);
        b[4..8].copy_from_slice(&self.blocks.to_le_bytes());
        b[8..16].copy_from_slice(&self.records.to_le_bytes());
        b[16..24].copy_from_slice(&self.bytes.to_le_bytes());
        b[24..32].copy_from_slice(&self.left_records.to_le_bytes());
        b[32..40].copy_from_slice(&self.left_bytes.to_le_bytes());
        b[40..48].copy_from_slice(&self.least_kept.to_le_bytes());
        b
    }

    pub fn bytes(&self) -> [u8; FOOTER] {
        let mut b = [0u8; FOOTER];
        b[..48].copy_from_slice(&self.fields());
        b[48..].copy_from_slice(&self.sha256);
        b
    }

    /// The footer of `b`; `None` where it does not begin as one.
    pub fn read(b: &[u8; FOOTER]) -> Option<Footer> {
        (b[0..4] == END).then(|| Footer {
            blocks: u32_at(b, 4),
            records: u64_at(b, 8),
            bytes: u64_at(b, 16),
            left_records: u64_at(b, 24),
            left_bytes: u64_at(b, 32),
            least_kept: u64_at(b, 40),
            sha256: array_at(b, 48),
        })
    }
}

/// **The most block headers a check keeps** to weigh a file's digest
/// with (2.25 MiB of them, a file of 256 GiB of whole blocks): past them
/// the digest is not checked, and the file is not believed whole.
pub const MAX_BLOCKS: usize = 1 << 16;

/// **What names a file**: its header and every block's header, gathered
/// as its blocks are read or written, and weighed against its footer's
/// digest.
pub struct Names {
    header: [u8; HEADER],
    heads: Vec<[u8; BLOCK_HEADER]>,
    over: bool,
}

impl Names {
    pub fn new(header: [u8; HEADER]) -> Names {
        Names {
            header,
            heads: Vec::new(),
            over: false,
        }
    }

    /// A block's header, the next; past [`MAX_BLOCKS`], none is kept.
    pub fn push(&mut self, head: [u8; BLOCK_HEADER]) {
        if self.heads.len() < MAX_BLOCKS {
            self.heads.push(head);
        } else {
            self.over = true;
        }
    }

    /// **The file's digest**, with the footer's `fields`: SHA-256 of the
    /// header, every block's header in order and the fields; `None` past
    /// [`MAX_BLOCKS`].
    pub fn digest(&self, fields: &[u8; 48]) -> Option<[u8; 32]> {
        if self.over {
            return None;
        }
        let mut parts: Vec<&[u8]> = Vec::with_capacity(self.heads.len() + 2);
        parts.push(&self.header);
        parts.extend(self.heads.iter().map(|h| &h[..]));
        parts.push(fields);
        Some(sha256v(&parts))
    }
}

/// **A record as a block holds it**, borrowed from the block's bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Record<'b> {
    /// An account, or its absence (no lamports, no bytes), at its slot.
    Account {
        key: Address,
        owner: Address,
        lamports: u64,
        slot: u64,
        flags: u16,
        data: &'b [u8],
    },
    Open {
        address: Address,
        venue: u16,
        mint: Address,
        freshness: u64,
    },
    Stopped {
        address: Address,
        slot: u64,
        bytes: &'b [u8],
    },
}

impl Record<'_> {
    /// What orders it in its block: its slot, or an open pool's freshness.
    pub fn fresh(&self) -> u64 {
        match self {
            Record::Account { slot, .. } | Record::Stopped { slot, .. } => *slot,
            Record::Open { freshness, .. } => *freshness,
        }
    }

    /// Its length in a block.
    pub fn len(&self) -> usize {
        match self {
            Record::Account { data, .. } => ACCOUNT_FIXED + data.len(),
            Record::Open { .. } => OPEN_LEN,
            Record::Stopped { bytes, .. } => STOPPED_FIXED + bytes.len(),
        }
    }

    /// Its bytes, after `out`'s.
    pub fn write(&self, out: &mut Vec<u8>) {
        match self {
            Record::Account {
                key,
                owner,
                lamports,
                slot,
                flags,
                data,
            } => {
                out.extend_from_slice(key.as_ref());
                out.extend_from_slice(owner.as_ref());
                out.extend_from_slice(&lamports.to_le_bytes());
                out.extend_from_slice(&slot.to_le_bytes());
                out.extend_from_slice(&flags.to_le_bytes());
                out.extend_from_slice(&(data.len() as u32).to_le_bytes());
                out.extend_from_slice(data);
            }
            Record::Open {
                address,
                venue,
                mint,
                freshness,
            } => {
                out.extend_from_slice(address.as_ref());
                out.extend_from_slice(&venue.to_le_bytes());
                out.extend_from_slice(mint.as_ref());
                out.extend_from_slice(&freshness.to_le_bytes());
            }
            Record::Stopped {
                address,
                slot,
                bytes,
            } => {
                out.extend_from_slice(address.as_ref());
                out.extend_from_slice(&slot.to_le_bytes());
                out.extend_from_slice(&(bytes.len() as u32).to_le_bytes());
                out.extend_from_slice(bytes);
            }
        }
    }
}

/// **The records of a block's bytes**, one at a time; `None` at the end,
/// and at the first that does not read, after which [`Records::broken`]
/// says so.
pub struct Records<'b> {
    kind: u8,
    rest: &'b [u8],
    broken: bool,
}

impl<'b> Records<'b> {
    pub fn new(kind: u8, bytes: &'b [u8]) -> Records<'b> {
        Records {
            kind,
            rest: bytes,
            broken: false,
        }
    }

    /// Whether a record did not read.
    pub fn broken(&self) -> bool {
        self.broken
    }

    fn take(&mut self, n: usize) -> Option<&'b [u8]> {
        if self.rest.len() < n {
            return None;
        }
        let (head, rest) = self.rest.split_at(n);
        self.rest = rest;
        Some(head)
    }

    fn address(&mut self) -> Option<Address> {
        self.take(32)
            .map(|b| Address::new_from_array(array_at(b, 0)))
    }

    fn u16(&mut self) -> Option<u16> {
        self.take(2).map(|b| u16_at(b, 0))
    }

    fn u32(&mut self) -> Option<u32> {
        self.take(4).map(|b| u32_at(b, 0))
    }

    fn u64(&mut self) -> Option<u64> {
        self.take(8).map(|b| u64_at(b, 0))
    }

    /// `len` bytes, where a record may have that many.
    fn data(&mut self) -> Option<&'b [u8]> {
        let len = self.u32()? as usize;
        if len > MAX_DATA {
            return None;
        }
        self.take(len)
    }

    fn record(&mut self) -> Option<Record<'b>> {
        match self.kind {
            ACCOUNTS => {
                let (key, owner) = (self.address()?, self.address()?);
                let (lamports, slot, flags) = (self.u64()?, self.u64()?, self.u16()?);
                let data = self.data()?;
                // A flag no version writes, or bytes beside no lamports,
                // which the store would read as an absence.
                let reads = flags & !WANTED == 0 && (lamports > 0 || data.is_empty());
                reads.then_some(Record::Account {
                    key,
                    owner,
                    lamports,
                    slot,
                    flags,
                    data,
                })
            }
            OPEN => Some(Record::Open {
                address: self.address()?,
                venue: self.u16()?,
                mint: self.address()?,
                freshness: self.u64()?,
            }),
            STOPPED => Some(Record::Stopped {
                address: self.address()?,
                slot: self.u64()?,
                bytes: self.data()?,
            }),
            _ => None,
        }
    }
}

impl<'b> Iterator for Records<'b> {
    type Item = Record<'b>;

    fn next(&mut self) -> Option<Record<'b>> {
        if self.rest.is_empty() || self.broken {
            return None;
        }
        let record = self.record();
        self.broken = record.is_none();
        record
    }
}

/// **Whether a block's bytes read as its header says**: every record
/// whole, as many as it says, no byte past the last, each as fresh as
/// its header's bounds and the bounds those of its records.
pub fn reads(block: &Block, bytes: &[u8]) -> bool {
    let mut records = Records::new(block.kind, bytes);
    let (mut n, mut freshest, mut least) = (0u64, 0u64, u64::MAX);
    for r in &mut records {
        n += 1;
        freshest = freshest.max(r.fresh());
        least = least.min(r.fresh());
    }
    !records.broken()
        && n == u64::from(block.records)
        && freshest == block.freshest
        && least == block.least
}

// --- CRC-32C (Castagnoli), reflected, eight bytes a step ---------------

const POLY: u32 = 0x82F6_3B78;

/// The eight tables of a step of eight bytes: `T[0]` is a byte's, `T[k]`
/// a byte's followed by `k` zero bytes. A `static`, read where it is: a
/// `const` is a value, which a build without optimisation copies whole
/// (8 KiB) at each of the eight reads of a step, some 23 GB for a
/// snapshot of 3 MB, at a speed set by where the binary's layout puts the
/// table against the stack (a save of 5.5 s against 0.3 s, longer than a
/// stop waits for it).
static T: [[u32; 256]; 8] = tables();

const fn tables() -> [[u32; 256]; 8] {
    let mut t = [[0u32; 256]; 8];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { (c >> 1) ^ POLY } else { c >> 1 };
            k += 1;
        }
        t[0][i] = c;
        i += 1;
    }
    let mut i = 0;
    while i < 256 {
        let mut s = 1;
        while s < 8 {
            t[s][i] = (t[s - 1][i] >> 8) ^ t[0][(t[s - 1][i] & 0xFF) as usize];
            s += 1;
        }
        i += 1;
    }
    t
}

/// **The CRC-32C of `bytes` after `crc`** (0 to begin): what iSCSI and
/// ext4 compute.
pub fn crc32c(crc: u32, bytes: &[u8]) -> u32 {
    let mut c = !crc;
    let (steps, rest) = bytes.as_chunks::<8>();
    for s in steps {
        let lo = u32::from_le_bytes([s[0], s[1], s[2], s[3]]) ^ c;
        let hi = u32::from_le_bytes([s[4], s[5], s[6], s[7]]);
        c = T[7][(lo & 0xFF) as usize]
            ^ T[6][((lo >> 8) & 0xFF) as usize]
            ^ T[5][((lo >> 16) & 0xFF) as usize]
            ^ T[4][(lo >> 24) as usize]
            ^ T[3][(hi & 0xFF) as usize]
            ^ T[2][((hi >> 8) & 0xFF) as usize]
            ^ T[1][((hi >> 16) & 0xFF) as usize]
            ^ T[0][(hi >> 24) as usize];
    }
    for &b in rest {
        c = T[0][((c ^ u32::from(b)) & 0xFF) as usize] ^ (c >> 8);
    }
    !c
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(array_at(b, at))
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(array_at(b, at))
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(array_at(b, at))
}

/// The `N` bytes of `b` at `at`; zeros past its end, which no caller
/// asks: each reads within a length it checked.
fn array_at<const N: usize>(b: &[u8], at: usize) -> [u8; N] {
    let mut out = [0u8; N];
    if let Some(src) = b.get(at..at + N) {
        out.copy_from_slice(src);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The check value of CRC-32C, and a run long enough to take the
    /// eight-byte steps, against a byte at a time.
    #[test]
    fn crc32c_is_the_castagnoli_crc() {
        assert_eq!(crc32c(0, b"123456789"), 0xE306_9283);
        assert_eq!(crc32c(0, &[0u8; 32]), 0x8A91_36AA);
        let bytes: Vec<u8> = (0..1_000u32).map(|n| (n * 31 % 251) as u8).collect();
        let slow = bytes.iter().fold(!0u32, |c, &b| {
            let mut c = c ^ u32::from(b);
            for _ in 0..8 {
                c = if c & 1 != 0 { (c >> 1) ^ POLY } else { c >> 1 };
            }
            c
        });
        assert_eq!(crc32c(0, &bytes), !slow);
        let (a, b) = bytes.split_at(333);
        assert_eq!(crc32c(crc32c(0, a), b), crc32c(0, &bytes));
    }

    /// **The tables are read where they are**: the CRC-32C of a block runs
    /// on a thread of 32 KiB of stack, and says what it says on the test's
    /// own (red with the tables a `const`: a build without optimisation
    /// copies them whole, 8 KiB, to the stack at each of a step's eight
    /// reads, a frame of some 72 KiB, and the thread overflows its stack;
    /// those copies are what made a save of 3 MB take 5.5 s or 0.3 s by
    /// the binary's layout alone).
    #[test]
    fn the_tables_are_read_where_they_are() {
        let bytes: Vec<u8> = (0..1_000u32).map(|n| (n * 31 % 251) as u8).collect();
        let want = crc32c(0, &bytes);
        let small = std::thread::Builder::new()
            .name("crc32c-small-stack".into())
            .stack_size(32 << 10)
            .spawn(move || crc32c(0, &bytes))
            .expect("a thread");
        assert_eq!(small.join().expect("its answer"), want);
    }

    /// Each header reads back as it was written, and a block's header
    /// that cannot be one is not believed.
    #[test]
    fn headers_read_back_and_an_implausible_block_is_not_believed() {
        let h = Header {
            version: VERSION,
            flags: 0,
            settled: 7,
            unix_s: 9,
            fingerprint: [3; 32],
        };
        assert_eq!(Header::read(&h.bytes()), Some(h));
        let mut wrong = h.bytes();
        wrong[0] = b'X';
        assert_eq!(Header::read(&wrong), None);
        let f = Footer {
            blocks: 2,
            records: 3,
            bytes: 4,
            left_records: 5,
            left_bytes: 6,
            least_kept: 7,
            sha256: [8; 32],
        };
        assert_eq!(Footer::read(&f.bytes()), Some(f));
        let b = Block {
            kind: ACCOUNTS,
            codec: RAW,
            reserved: 0,
            records: 2,
            raw: 2 * ACCOUNT_FIXED as u32,
            stored: 2 * ACCOUNT_FIXED as u32,
            crc32c: 1,
            freshest: 9,
            least: 8,
        };
        assert_eq!(Block::read(&b.bytes()), b);
        assert!(b.plausible());
        for wrong in [
            Block { kind: 4, ..b },
            Block { codec: 1, ..b },
            Block { reserved: 1, ..b },
            Block { records: 0, ..b },
            Block { records: 3, ..b },
            Block {
                stored: b.raw + 1,
                ..b
            },
            Block {
                raw: MAX_BLOCK as u32 + 1,
                stored: MAX_BLOCK as u32 + 1,
                ..b
            },
            Block { least: 10, ..b },
        ] {
            assert!(!wrong.plausible(), "{wrong:?}");
        }
    }

    /// Records read back as written; one cut, with a flag no version
    /// writes, or with bytes and no lamports does not read.
    #[test]
    fn records_read_back_and_one_that_does_not_read_breaks_the_block() {
        let key = Address::new_from_array([1; 32]);
        let records = [
            Record::Account {
                key,
                owner: key,
                lamports: 5,
                slot: 9,
                flags: WANTED,
                data: &[1, 2, 3],
            },
            Record::Account {
                key,
                owner: key,
                lamports: 0,
                slot: 8,
                flags: 0,
                data: &[],
            },
        ];
        let mut bytes = Vec::new();
        for r in &records {
            r.write(&mut bytes);
        }
        assert_eq!(bytes.len(), records.iter().map(Record::len).sum::<usize>());
        let read: Vec<Record<'_>> = Records::new(ACCOUNTS, &bytes).collect();
        assert_eq!(read, records);
        let block = |records: u32| Block {
            kind: ACCOUNTS,
            codec: RAW,
            reserved: 0,
            records,
            raw: bytes.len() as u32,
            stored: bytes.len() as u32,
            crc32c: 0,
            freshest: 9,
            least: 8,
        };
        assert!(reads(&block(2), &bytes));
        assert!(!reads(&block(3), &bytes), "a count that is not the block's");
        assert!(!reads(&block(2), &bytes[..bytes.len() - 1]), "cut");
        let mut flag = bytes.clone();
        flag[80] |= 2;
        assert!(!reads(&block(2), &flag), "a flag no version writes");
        let mut no_lamports = bytes.clone();
        no_lamports[64..72].copy_from_slice(&0u64.to_le_bytes());
        assert!(!reads(&block(2), &no_lamports), "bytes and no lamports");
    }
}
