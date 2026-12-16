//! **Which tick array a swap goes to next**: the program's search of the
//! arrays that hold something, through the pool's own bitmap and, past it,
//! the bitmap extension.
//!
//! A bit is set while its array has a tick with liquidity or orders. The
//! pool's bitmap holds the arrays from −512 to 511, the extension the 3,072
//! over them and the 3,072 under them. The three are read here as one
//! bitmap; under the pool's, the extension's bits are in the other order,
//! since there the array's index falls as the bit rises.

use crate::accounts::Extension;

/// The lowest and the highest array of the whole bitmap.
pub const LOWEST: i32 = -3_584;
pub const HIGHEST: i32 = 3_583;
/// The whole bitmap's words, and the first of the pool's own and of the
/// extension's side over it.
const WORDS: usize = 112;
const POOL_WORD: usize = 48;
const OVER_WORD: usize = 64;

/// What the search has of the extension.
#[derive(Debug, Clone, Copy)]
pub enum Far<'a> {
    /// The pool has none: nothing is out there.
    Nothing,
    /// The pool has one, which was not read.
    Unread,
    /// The pool's extension.
    Read(&'a Extension<'a>),
}

/// What the search found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    Array(i32),
    /// The search reaches the extension, which was not read.
    NeedsExtension,
    /// No array that way holds anything.
    None,
}

/// Word `at` of the whole bitmap, or `None` where it is not read.
fn word(pool: &[u64; 16], far: Far<'_>, at: usize) -> Option<u64> {
    if (POOL_WORD..OVER_WORD).contains(&at) {
        return pool.get(at - POOL_WORD).copied();
    }
    match far {
        Far::Nothing => Some(0),
        Far::Unread => None,
        Far::Read(extension) if at < POOL_WORD => extension
            .word(false, POOL_WORD - 1 - at)
            .map(u64::reverse_bits),
        Far::Read(extension) => extension.word(true, at - OVER_WORD),
    }
}

/// **The first array that holds something from `from` on**, `from`
/// included, down (`down`, the way a sale of X goes) or up.
pub fn next(pool: &[u64; 16], far: Far<'_>, from: i32, down: bool) -> Next {
    if !(LOWEST..=HIGHEST).contains(&from) {
        return Next::None;
    }
    // In range: from 0 to 7,167.
    let place = (from - LOWEST) as usize;
    let (mut at, bit) = (place / 64, place % 64);
    let mut mask = if down {
        u64::MAX >> (63 - bit)
    } else {
        u64::MAX << bit
    };
    loop {
        let Some(bits) = word(pool, far, at) else {
            return Next::NeedsExtension;
        };
        let bits = bits & mask;
        if bits != 0 {
            let b = if down {
                63 - bits.leading_zeros()
            } else {
                bits.trailing_zeros()
            };
            return Next::Array((at * 64) as i32 + b as i32 + LOWEST);
        }
        mask = u64::MAX;
        if down {
            match at.checked_sub(1) {
                Some(below) => at = below,
                None => return Next::None,
            }
        } else {
            at += 1;
            if at == WORDS {
                return Next::None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::accounts::EXTENSION_LEN;
    use crate::program::account;

    /// The pool's bitmap and its extension with the bits of `indices` set
    /// where the program sets them: over the pool bit `i % 512` of group
    /// `i / 512 − 1`, under it the same of `−i − 1`.
    fn with(indices: &[i32]) -> ([u64; 16], Vec<u8>) {
        let (mut pool, mut far) = ([0u64; 16], vec![0u8; EXTENSION_LEN]);
        far[..8].copy_from_slice(&account::BITMAP_EXTENSION);
        for &i in indices {
            if (-512..512).contains(&i) {
                let at = (i + 512) as usize;
                pool[at / 64] |= 1 << (at % 64);
                continue;
            }
            let (side, i) = if i > 0 { (40, i) } else { (424, -i - 1) };
            let at = (i - 512) as usize;
            far[side + at / 8] |= 1 << (at % 8);
        }
        (pool, far)
    }

    /// Every array set is found from either side, and nothing else is.
    #[test]
    fn the_search_goes_over_the_three_bitmaps_as_one() {
        let set = [
            -3_584, -1_025, -1_024, -600, -513, -512, -1, 0, 511, 512, 1_023, 1_024, 3_583,
        ];
        let (pool, far) = with(&set);
        let extension = Extension::decode(&far).unwrap();
        for from in LOWEST..=HIGHEST {
            let up = set.iter().copied().find(|i| *i >= from);
            let down = set.iter().rev().copied().find(|i| *i <= from);
            for (way, found) in [(false, up), (true, down)] {
                assert_eq!(
                    next(&pool, Far::Read(&extension), from, way),
                    found.map_or(Next::None, Next::Array),
                    "from {from}, down {way}"
                );
            }
        }
        assert_eq!(next(&pool, Far::Read(&extension), 3_584, true), Next::None);
    }

    /// A pool without an extension has nothing past its own bitmap, and a
    /// price out there still comes back to it.
    #[test]
    fn a_pool_without_an_extension_ends_at_its_own_bitmap() {
        let (pool, _) = with(&[-512, 511]);
        assert_eq!(next(&pool, Far::Nothing, -513, false), Next::Array(-512));
        assert_eq!(next(&pool, Far::Nothing, 900, true), Next::Array(511));
        assert_eq!(next(&pool, Far::Nothing, -513, true), Next::None);
        assert_eq!(next(&pool, Far::Unread, -513, false), Next::NeedsExtension);
        assert_eq!(next(&pool, Far::Unread, 0, false), Next::Array(511));
    }
}
