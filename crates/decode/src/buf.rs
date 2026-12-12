//! **A transaction of one's own** ([`TxBuf`]), and its file.
//!
//! A [`Tx`] borrows; a `TxBuf` owns the same parts, so that a test, a
//! corpus or a tool can keep a transaction and hand it to the decoders as
//! a `Tx` ([`TxBuf::view`]).
//!
//! # The file
//!
//! Eight bytes, `DADTXBUF`, the version as a `u16`, then the parts in the
//! order of [`TxBuf`]'s fields, little-endian throughout:
//!
//! - fixed-size numbers as they are; a `bool` as one byte, 0 or 1;
//! - an `Option` as one byte, 0 for `None`, 1 then the value;
//! - a list as its length (a `u32`) then its items; bytes and text as a
//!   list of bytes, text in UTF-8;
//! - a call as its program, `outer`, `inner`, `height`, its accounts and
//!   its data; a token balance as its account, mint, owner, program,
//!   decimals, before and after; the lamports as one list of
//!   `(before, after)` pairs.
//!
//! Nothing follows the last part. The writer refuses a transaction whose
//! parts do not agree ([`Tx::check`]): no file holds one. The reader takes a file of
//! [`VERSION`] only, and refuses one that is cut, has bytes past its end,
//! a flag that is neither 0 nor 1, text that is not UTF-8, or a
//! transaction whose parts do not agree ([`Tx::check`]): what it hands
//! back always reads.
//!
//! **Named by its hash.** A file's name is the SHA-256 of its bytes in
//! lower-case hex, with the extension [`EXTENSION`]: [`TxBuf::named`]
//! refuses bytes that are not their name's, so a corpus is what its names
//! say.

use solana_address::Address;

use crate::tx::{Call, Header, Lamports, Malformed, TokenBalance, Tx};

/// The first bytes of every file.
pub const MAGIC: [u8; 8] = *b"DADTXBUF";
/// The version this crate writes and reads.
pub const VERSION: u16 = 1;
/// A file's name is its hash with this extension.
pub const EXTENSION: &str = "dadtx";

/// **One call of a [`TxBuf`].**
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallBuf {
    pub program: u8,
    pub accounts: Vec<u8>,
    pub data: Vec<u8>,
    pub outer: u16,
    pub inner: Option<u16>,
    pub height: Option<u8>,
}

/// **A transaction as the chain ran it, owned**: the parts of a [`Tx`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TxBuf {
    pub signature: [u8; 64],
    pub slot: u64,
    pub index: u32,
    pub block_time: Option<i64>,
    pub ok: bool,
    pub fee: u64,
    pub compute_units: Option<u64>,
    pub keys: Vec<Address>,
    pub header: Header,
    pub calls: Vec<CallBuf>,
    pub logs: Option<Vec<String>>,
    /// Before and after, in the order of the keys.
    pub lamports: Option<(Vec<u64>, Vec<u64>)>,
    pub tokens: Option<Vec<TokenBalance>>,
}

/// **A [`TxBuf`] seen as a [`Tx`]**: the lists a `Tx` borrows that a
/// `TxBuf` does not hold as such.
pub struct View<'a> {
    buf: &'a TxBuf,
    calls: Vec<Call<'a>>,
    logs: Option<Vec<&'a str>>,
}

impl<'a> View<'a> {
    pub fn tx(&self) -> Tx<'_> {
        let b = self.buf;
        Tx {
            signature: &b.signature,
            slot: b.slot,
            index: b.index,
            block_time: b.block_time,
            ok: b.ok,
            fee: b.fee,
            compute_units: b.compute_units,
            keys: &b.keys,
            header: b.header,
            calls: &self.calls,
            logs: self.logs.as_deref(),
            lamports: b
                .lamports
                .as_ref()
                .map(|(before, after)| Lamports { before, after }),
            tokens: b.tokens.as_deref(),
        }
    }
}

/// **Why a file is not read.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BufError {
    /// It does not start with [`MAGIC`].
    Magic,
    /// Another version than [`VERSION`].
    Version(u16),
    /// It ends inside a part.
    Cut,
    /// A flag that is neither 0 nor 1, at this offset.
    Flag(usize),
    /// Text that is not UTF-8.
    Text,
    /// Bytes after the last part.
    Trailing(usize),
    /// Its bytes are not its name's.
    Name,
    /// A transaction whose parts do not agree.
    Malformed(Malformed),
    /// A list longer than a `u32` counts, which no file holds.
    TooLong,
}

impl std::fmt::Display for BufError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BufError::Magic => write!(f, "not a transaction's file"),
            BufError::Version(v) => write!(f, "a file of version {v}, and this reads {VERSION}"),
            BufError::Cut => write!(f, "the file is cut"),
            BufError::Flag(at) => write!(f, "a flag that is neither 0 nor 1 at byte {at}"),
            BufError::Text => write!(f, "a log line that is not UTF-8"),
            BufError::Trailing(n) => write!(f, "{n} bytes past the end"),
            BufError::Name => write!(f, "the bytes are not their name's"),
            BufError::Malformed(m) => write!(f, "{m}"),
            BufError::TooLong => write!(f, "a list longer than a file counts"),
        }
    }
}

impl std::error::Error for BufError {}

/// What is written for a list's length, which [`TxBuf::to_bytes`] has
/// found to fit a `u32`.
fn length(n: usize) -> [u8; 4] {
    u32::try_from(n).unwrap_or(u32::MAX).to_le_bytes()
}

struct Put(Vec<u8>);

impl Put {
    fn bytes(&mut self, b: &[u8]) {
        self.0.extend_from_slice(b);
    }
    fn flag(&mut self, b: bool) {
        self.0.push(u8::from(b));
    }
    fn list(&mut self, b: &[u8]) {
        self.bytes(&length(b.len()));
        self.bytes(b);
    }
    fn option<T>(&mut self, v: Option<T>, put: impl FnOnce(&mut Put, T)) {
        self.flag(v.is_some());
        if let Some(v) = v {
            put(self, v);
        }
    }
}

struct Take<'a> {
    all: &'a [u8],
    at: usize,
}

impl<'a> Take<'a> {
    fn bytes(&mut self, n: usize) -> Result<&'a [u8], BufError> {
        let end = self.at.checked_add(n).ok_or(BufError::Cut)?;
        let b = self.all.get(self.at..end).ok_or(BufError::Cut)?;
        self.at = end;
        Ok(b)
    }
    fn array<const N: usize>(&mut self) -> Result<[u8; N], BufError> {
        let mut out = [0u8; N];
        out.copy_from_slice(self.bytes(N)?);
        Ok(out)
    }
    fn u8(&mut self) -> Result<u8, BufError> {
        Ok(self.array::<1>()?[0])
    }
    fn u16(&mut self) -> Result<u16, BufError> {
        Ok(u16::from_le_bytes(self.array()?))
    }
    fn u32(&mut self) -> Result<u32, BufError> {
        Ok(u32::from_le_bytes(self.array()?))
    }
    fn u64(&mut self) -> Result<u64, BufError> {
        Ok(u64::from_le_bytes(self.array()?))
    }
    fn address(&mut self) -> Result<Address, BufError> {
        Ok(Address::new_from_array(self.array()?))
    }
    fn flag(&mut self) -> Result<bool, BufError> {
        let at = self.at;
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(BufError::Flag(at)),
        }
    }
    fn option<T>(
        &mut self,
        take: impl FnOnce(&mut Take<'a>) -> Result<T, BufError>,
    ) -> Result<Option<T>, BufError> {
        if self.flag()? {
            take(self).map(Some)
        } else {
            Ok(None)
        }
    }
    /// A list's length, of items of at least `size` bytes each: one the
    /// rest of the file cannot hold is a cut file, and nothing is set
    /// aside for it.
    fn count(&mut self, size: usize) -> Result<usize, BufError> {
        let n = self.u32()? as usize;
        let left = self.all.len() - self.at;
        if n.checked_mul(size).is_none_or(|need| need > left) {
            return Err(BufError::Cut);
        }
        Ok(n)
    }
    fn list(&mut self) -> Result<&'a [u8], BufError> {
        let n = self.count(1)?;
        self.bytes(n)
    }
}

impl TxBuf {
    /// A copy of `tx`.
    pub fn of(tx: &Tx<'_>) -> TxBuf {
        TxBuf {
            signature: *tx.signature,
            slot: tx.slot,
            index: tx.index,
            block_time: tx.block_time,
            ok: tx.ok,
            fee: tx.fee,
            compute_units: tx.compute_units,
            keys: tx.keys.to_vec(),
            header: tx.header,
            calls: tx
                .calls
                .iter()
                .map(|c| CallBuf {
                    program: c.program,
                    accounts: c.accounts.to_vec(),
                    data: c.data.to_vec(),
                    outer: c.outer,
                    inner: c.inner,
                    height: c.height,
                })
                .collect(),
            logs: tx
                .logs
                .map(|lines| lines.iter().map(|l| l.to_string()).collect()),
            lamports: tx.lamports.map(|l| (l.before.to_vec(), l.after.to_vec())),
            tokens: tx.tokens.map(<[TokenBalance]>::to_vec),
        }
    }

    /// The lists a [`Tx`] of this one borrows.
    pub fn view(&self) -> View<'_> {
        View {
            buf: self,
            calls: self
                .calls
                .iter()
                .map(|c| Call {
                    program: c.program,
                    accounts: &c.accounts,
                    data: &c.data,
                    outer: c.outer,
                    inner: c.inner,
                    height: c.height,
                })
                .collect(),
            logs: self
                .logs
                .as_ref()
                .map(|lines| lines.iter().map(String::as_str).collect()),
        }
    }

    /// **Its file's bytes**, or why it has none: a transaction whose parts
    /// do not agree ([`Tx::check`]) is no transaction's file, and a list
    /// longer than a `u32` counts does not fit one.
    pub fn to_bytes(&self) -> Result<Vec<u8>, BufError> {
        self.view().tx().check().map_err(BufError::Malformed)?;
        let fits = |n: usize| u32::try_from(n).is_ok();
        let lists = [self.keys.len(), self.calls.len()]
            .into_iter()
            .chain(
                self.calls
                    .iter()
                    .flat_map(|c| [c.accounts.len(), c.data.len()]),
            )
            .chain(
                self.logs
                    .iter()
                    .flat_map(|l| std::iter::once(l.len()).chain(l.iter().map(String::len))),
            )
            .chain(self.tokens.iter().map(Vec::len));
        if !lists.into_iter().all(fits) {
            return Err(BufError::TooLong);
        }
        let mut p = Put(Vec::new());
        p.bytes(&MAGIC);
        p.bytes(&VERSION.to_le_bytes());
        p.bytes(&self.signature);
        p.bytes(&self.slot.to_le_bytes());
        p.bytes(&self.index.to_le_bytes());
        p.option(self.block_time, |p, t| p.bytes(&t.to_le_bytes()));
        p.flag(self.ok);
        p.bytes(&self.fee.to_le_bytes());
        p.option(self.compute_units, |p, u| p.bytes(&u.to_le_bytes()));
        let h = &self.header;
        p.bytes(&[
            h.signers,
            h.readonly_signed,
            h.readonly_unsigned,
            h.loaded_writable,
            h.loaded_readonly,
        ]);
        p.bytes(&length(self.keys.len()));
        for key in &self.keys {
            p.bytes(key.as_array());
        }
        p.bytes(&length(self.calls.len()));
        for c in &self.calls {
            p.bytes(&[c.program]);
            p.bytes(&c.outer.to_le_bytes());
            p.option(c.inner, |p, i| p.bytes(&i.to_le_bytes()));
            p.option(c.height, |p, h| p.bytes(&[h]));
            p.list(&c.accounts);
            p.list(&c.data);
        }
        p.option(self.logs.as_ref(), |p, lines| {
            p.bytes(&length(lines.len()));
            for line in lines {
                p.list(line.as_bytes());
            }
        });
        p.option(self.lamports.as_ref(), |p, (before, after)| {
            // One pair a key: `Tx::check` has held both lists to the keys.
            p.bytes(&length(before.len()));
            for (b, a) in before.iter().zip(after) {
                p.bytes(&b.to_le_bytes());
                p.bytes(&a.to_le_bytes());
            }
        });
        p.option(self.tokens.as_ref(), |p, tokens| {
            p.bytes(&length(tokens.len()));
            for t in tokens {
                p.bytes(&[t.account]);
                p.bytes(t.mint.as_array());
                p.option(t.owner, |p, o| p.bytes(o.as_array()));
                p.option(t.program, |p, o| p.bytes(o.as_array()));
                p.bytes(&[t.decimals]);
                p.option(t.before, |p, v| p.bytes(&v.to_le_bytes()));
                p.option(t.after, |p, v| p.bytes(&v.to_le_bytes()));
            }
        });
        Ok(p.0)
    }

    /// **The transaction of a file's bytes**, or why they are not one.
    pub fn from_bytes(bytes: &[u8]) -> Result<TxBuf, BufError> {
        let mut t = Take { all: bytes, at: 0 };
        if t.bytes(MAGIC.len()).map_err(|_| BufError::Magic)? != MAGIC {
            return Err(BufError::Magic);
        }
        let version = t.u16()?;
        if version != VERSION {
            return Err(BufError::Version(version));
        }
        let signature = t.array::<64>()?;
        let slot = t.u64()?;
        let index = t.u32()?;
        let block_time = t.option(|t| t.u64().map(|v| v as i64))?;
        let ok = t.flag()?;
        let fee = t.u64()?;
        let compute_units = t.option(Take::u64)?;
        let [signers, readonly_signed, readonly_unsigned, loaded_writable, loaded_readonly] =
            t.array::<5>()?;
        let header = Header {
            signers,
            readonly_signed,
            readonly_unsigned,
            loaded_writable,
            loaded_readonly,
        };
        let n = t.count(32)?;
        let keys = (0..n).map(|_| t.address()).collect::<Result<Vec<_>, _>>()?;
        // A call is at least 13 bytes: its program, outer, two flags and
        // two lengths.
        let n = t.count(13)?;
        let mut calls = Vec::with_capacity(n);
        for _ in 0..n {
            let program = t.u8()?;
            let outer = t.u16()?;
            let inner = t.option(Take::u16)?;
            let height = t.option(Take::u8)?;
            let accounts = t.list()?.to_vec();
            let data = t.list()?.to_vec();
            calls.push(CallBuf {
                program,
                accounts,
                data,
                outer,
                inner,
                height,
            });
        }
        let logs = t.option(|t| {
            let n = t.count(4)?;
            let mut lines = Vec::with_capacity(n);
            for _ in 0..n {
                let line = std::str::from_utf8(t.list()?).map_err(|_| BufError::Text)?;
                lines.push(line.to_string());
            }
            Ok(lines)
        })?;
        let lamports = t.option(|t| {
            let n = t.count(16)?;
            let (mut before, mut after) = (Vec::with_capacity(n), Vec::with_capacity(n));
            for _ in 0..n {
                before.push(t.u64()?);
                after.push(t.u64()?);
            }
            Ok((before, after))
        })?;
        let tokens = t.option(|t| {
            // Its account, its mint, four flags and its decimals.
            let n = t.count(38)?;
            let mut tokens = Vec::with_capacity(n);
            for _ in 0..n {
                tokens.push(TokenBalance {
                    account: t.u8()?,
                    mint: t.address()?,
                    owner: t.option(Take::address)?,
                    program: t.option(Take::address)?,
                    decimals: t.u8()?,
                    before: t.option(Take::u64)?,
                    after: t.option(Take::u64)?,
                });
            }
            Ok(tokens)
        })?;
        if t.at != bytes.len() {
            return Err(BufError::Trailing(bytes.len() - t.at));
        }
        let buf = TxBuf {
            signature,
            slot,
            index,
            block_time,
            ok,
            fee,
            compute_units,
            keys,
            header,
            calls,
            logs,
            lamports,
            tokens,
        };
        buf.view().tx().check().map_err(BufError::Malformed)?;
        Ok(buf)
    }

    /// **The name of a file of `bytes`**: their SHA-256, in lower-case hex.
    pub fn name(bytes: &[u8]) -> String {
        sha256(bytes).iter().map(|b| format!("{b:02x}")).collect()
    }

    /// **The transaction of a file named `name`** (its name without the
    /// extension), refused where the bytes are not that name's.
    pub fn named(name: &str, bytes: &[u8]) -> Result<TxBuf, BufError> {
        if TxBuf::name(bytes) != name {
            return Err(BufError::Name);
        }
        TxBuf::from_bytes(bytes)
    }
}

// SHA-256 (FIPS 180-4): what a file is named by.

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

/// The SHA-256 of `data`.
pub fn sha256(data: &[u8]) -> [u8; 32] {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bits = (data.len() as u64).wrapping_mul(8);
    let (blocks, rest) = data.as_chunks::<64>();
    for block in blocks {
        compress(&mut h, block);
    }
    // The rest, the bit after it, zeros, and the length: one block or two.
    let mut tail = [0u8; 128];
    tail[..rest.len()].copy_from_slice(rest);
    tail[rest.len()] = 0x80;
    let end = if rest.len() < 56 { 64 } else { 128 };
    tail[end - 8..end].copy_from_slice(&bits.to_be_bytes());
    for block in tail[..end].as_chunks::<64>().0 {
        compress(&mut h, block);
    }
    let mut out = [0u8; 32];
    for (o, w) in out.as_chunks_mut::<4>().0.iter_mut().zip(h) {
        *o = w.to_be_bytes();
    }
    out
}

fn compress(h: &mut [u32; 8], block: &[u8; 64]) {
    let mut w = [0u32; 64];
    for (wi, c) in w.iter_mut().zip(block.as_chunks::<4>().0) {
        *wi = u32::from_be_bytes(*c);
    }
    for i in 16..64 {
        let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
        let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
        w[i] = w[i - 16]
            .wrapping_add(s0)
            .wrapping_add(w[i - 7])
            .wrapping_add(s1);
    }
    let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = *h;
    for (k, wi) in K.iter().zip(w) {
        let t1 = hh
            .wrapping_add(e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25))
            .wrapping_add((e & f) ^ (!e & g))
            .wrapping_add(*k)
            .wrapping_add(wi);
        let t2 = (a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22))
            .wrapping_add((a & b) ^ (a & c) ^ (b & c));
        hh = g;
        g = f;
        f = e;
        e = d.wrapping_add(t1);
        d = c;
        c = b;
        b = a;
        a = t1.wrapping_add(t2);
    }
    for (x, y) in h.iter_mut().zip([a, b, c, d, e, f, g, hh]) {
        *x = x.wrapping_add(y);
    }
}

#[cfg(test)]
mod tests {
    use super::sha256;

    fn hex(b: [u8; 32]) -> String {
        b.iter().map(|b| format!("{b:02x}")).collect()
    }

    #[test]
    fn sha256_is_sha256() {
        // FIPS 180-2's examples, and the lengths at the edges of a block.
        assert_eq!(
            hex(sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(sha256(
                b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"
            )),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(
            hex(sha256(&[b'a'; 64])),
            "ffe054fe7ae0cb6dc65c3af9b61d5209f439851db43d0ba5997337df154668eb"
        );
        assert_eq!(
            hex(sha256(&[b'a'; 1000])),
            "41edece42d63e8d9bf515a9ba6932e1c20cbc9f5a5d134645adb5db1b9737ea3"
        );
    }
}
