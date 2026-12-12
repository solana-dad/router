//! **A digest of a census** ([`Index::digest`]): 32 bytes, the same for
//! two indexes that hold the same, whatever they were built from. Four
//! lanes of a 64-bit FNV-1a, each from its own start: not a cryptographic
//! hash, which no adversary needs here.

use crate::api::Index;
use crate::census::Census;
use crate::state::Read;

impl Index {
    /// **A digest of what the index holds** ([`Index::census`]): each
    /// pool by address with its venue's place, what the index says of it,
    /// its slot, its mints, its depth, what it pays each way and the
    /// accounts of its state with their slots and bytes, and each mint's
    /// pools in the fixed order. Not the numbers given to
    /// pools and mints, the epochs, the head or the clock.
    pub fn digest(&self) -> [u8; 32] {
        digest(&self.census())
    }
}

/// **The digest of `census`.**
pub fn digest(census: &Census) -> [u8; 32] {
    let mut d = Lanes::new();
    d.word(census.pools.len() as u64);
    for pool in &census.pools {
        d.bytes(pool.key.as_ref());
        d.word(u64::from(pool.venue));
        d.bytes(format!("{:?}", pool.status).as_bytes());
        d.word(pool.state_slot);
        for mint in &pool.mints {
            d.bytes(mint.as_ref());
        }
        for depth in pool.depth {
            d.word(depth);
        }
        d.bytes(format!("{:?}", pool.quotes).as_bytes());
        d.word(pool.reads.len() as u64);
        for (key, read, bytes) in &pool.reads {
            d.bytes(key.as_ref());
            let (tag, slot) = match read {
                Read::Present(slot) => (2, *slot),
                Read::Absent(slot) => (1, *slot),
                Read::NotHeld => (0, 0),
            };
            d.word(tag);
            d.word(slot);
            d.word(*bytes);
        }
    }
    d.word(census.mints.len() as u64);
    for mint in &census.mints {
        d.bytes(mint.key.as_ref());
        d.word(mint.pools.len() as u64);
        for pool in &mint.pools {
            d.bytes(pool.as_ref());
        }
    }
    d.finish()
}

/// Four FNV-1a lanes.
struct Lanes([u64; 4]);

impl Lanes {
    const PRIME: u64 = 0x0000_0100_0000_01b3;

    fn new() -> Lanes {
        Lanes([
            0xcbf2_9ce4_8422_2325,
            0x8422_2325_cbf2_9ce4,
            0x6c62_272e_07bb_0142,
            0x1465_0fb0_739d_0383,
        ])
    }

    fn byte(&mut self, b: u8) {
        for (lane, h) in self.0.iter_mut().enumerate() {
            *h ^= u64::from(b ^ (lane as u8).wrapping_mul(0x5B));
            *h = h.wrapping_mul(Self::PRIME);
        }
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.word(bytes.len() as u64);
        for &b in bytes {
            self.byte(b);
        }
    }

    fn word(&mut self, word: u64) {
        for b in word.to_le_bytes() {
            self.byte(b);
        }
    }

    fn finish(self) -> [u8; 32] {
        let mut out = [0u8; 32];
        for (lane, h) in self.0.iter().enumerate() {
            out[lane * 8..lane * 8 + 8].copy_from_slice(&h.to_le_bytes());
        }
        out
    }
}
