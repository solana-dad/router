//! **Which bin array a swap goes to next**: the program's search of the
//! arrays with liquidity, through the pair's own bitmap and, past it, the
//! bitmap extension.
//!
//! A bit is set while its array holds liquidity, not while the account
//! exists: an array emptied stays on chain with its bit off, and one never
//! made has it off too. A swap that leaves an array goes to the next one
//! whose bit is set, however far: the arrays between are not read, and
//! the bins between are not crossed.
//!
//! The pair's bitmap holds the arrays from −512 to 511, the extension the
//! ones from 512 to 6,655 over it and from −513 to −6,656 under it. The
//! search is one scan over the three, read here as one bitmap of 13,312
//! bits: the extension's side under the pair's is laid with its bits in
//! the other order, since there the array's index falls as the bit rises.
//! A scan that comes to the extension where the program is not given it
//! fails; this module says so ([`Next::NeedsExtension`]).

use crate::accounts::{Extension, EXTENSION_HIGHEST, EXTENSION_LOWEST};

/// The bitmap as one: its words, from the lowest array to the highest.
const WORDS: usize = 208;
/// The word of the pair's first, and of the extension's side over it.
const PAIR_WORD: usize = 96;
const OVER_WORD: usize = 112;

/// What the search found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Next {
    /// The next array with liquidity, from where the search started.
    Array(i32),
    /// The search reaches the extension, which it was not given.
    NeedsExtension,
    /// No array that way has liquidity.
    None,
}

/// Word `at` of the whole bitmap: bit `b` is the array `64 · at + b −
/// 6,656`. `None` where the word is the extension's and there is none.
fn word(pair: &[u64; 16], extension: Option<&Extension<'_>>, at: usize) -> Option<u64> {
    if at < PAIR_WORD {
        // The extension's group and word, counted from the pair outward,
        // and its bits reversed.
        let from_pair = PAIR_WORD - 1 - at;
        extension?
            .word(false, from_pair / 8, from_pair % 8)
            .map(u64::reverse_bits)
    } else if at < OVER_WORD {
        pair.get(at - PAIR_WORD).copied()
    } else {
        let from_pair = at - OVER_WORD;
        extension?.word(true, from_pair / 8, from_pair % 8)
    }
}

/// **The first array with liquidity from `from` on**, `from` included,
/// down (`down`, the way a sale of X goes) or up.
pub fn next(pair: &[u64; 16], extension: Option<&Extension<'_>>, from: i32, down: bool) -> Next {
    if !(EXTENSION_LOWEST..=EXTENSION_HIGHEST).contains(&from) {
        return Next::None;
    }
    // In range: from 0 to 13,311.
    let place = (from - EXTENSION_LOWEST) as usize;
    let (mut at, bit) = (place / 64, place % 64);
    // The first word keeps the bits from `from` on, that way.
    let mut mask = if down {
        u64::MAX >> (63 - bit)
    } else {
        u64::MAX << bit
    };
    loop {
        let Some(bits) = word(pair, extension, at) else {
            return Next::NeedsExtension;
        };
        let bits = bits & mask;
        if bits != 0 {
            let b = if down {
                63 - bits.leading_zeros() as usize
            } else {
                bits.trailing_zeros() as usize
            };
            // Under 13,312: an i32.
            return Next::Array((at * 64 + b) as i32 + EXTENSION_LOWEST);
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

/// Whether the array of index `index` has its bit in the pair's own
/// bitmap.
pub fn in_pair(index: i32) -> bool {
    (crate::accounts::PAIR_LOWEST..=crate::accounts::PAIR_HIGHEST).contains(&index)
}

/// The arrays of one group of the extension, on either side of the pair.
const GROUP: i32 = 512;

/// **The groups of the extension a search from array `from` to array `to`
/// reads**, either way: each group of 512 arrays, over the pair or under
/// it, that holds an index between the two, both included. None where
/// both are in the pair's own bitmap.
pub fn groups_read(from: i32, to: i32) -> u32 {
    use crate::accounts::{PAIR_HIGHEST, PAIR_LOWEST};
    let (low, high) = (from.min(to), from.max(to));
    // Each side counted from the pair outward: its group of an index.
    let over = |index: i32| (index - PAIR_HIGHEST - 1) / GROUP;
    let under = |index: i32| (PAIR_LOWEST - 1 - index) / GROUP;
    let mut groups = 0;
    if high > PAIR_HIGHEST {
        let nearest = if low > PAIR_HIGHEST { over(low) } else { 0 };
        groups += over(high) - nearest + 1;
    }
    if low < PAIR_LOWEST {
        let nearest = if high < PAIR_LOWEST { under(high) } else { 0 };
        groups += under(low) - nearest + 1;
    }
    groups as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A search reads each group of the extension between its two ends,
    /// on each side, and none inside the pair's bitmap.
    #[test]
    fn a_search_reads_the_groups_between_its_ends() {
        for (from, to, groups) in [
            (0, 511, 0),
            (-512, 511, 0),
            (511, 512, 1),
            (0, 1_023, 1),
            (0, 1_024, 2),
            (600, 6_655, 12),
            (6_655, 600, 12),
            (-1, -512, 0),
            (-512, -513, 1),
            (0, -1_024, 1),
            (0, -1_025, 2),
            (-600, -6_656, 12),
            (-600, 600, 2),
            (-6_656, 6_655, 24),
            (1_100, 1_200, 1),
            (-1_100, -1_200, 1),
        ] {
            assert_eq!(groups_read(from, to), groups, "{from} to {to}");
        }
    }
    use crate::accounts::EXTENSION_LEN;
    use crate::program::account;
    use dad_venue::Address;

    fn pair_with(indices: &[i32]) -> [u64; 16] {
        let mut bitmap = [0u64; 16];
        for &i in indices {
            let place = (i + 512) as usize;
            bitmap[place / 64] |= 1 << (place % 64);
        }
        bitmap
    }

    /// An extension with the bits of `indices` set where the program sets
    /// them: over the pair, group `i / 512 − 1`, bit `i % 512`; under it,
    /// with `k = −i − 1`, group `k / 512 − 1`, bit `k % 512`. Written in
    /// those terms, not through the one bitmap the search reads.
    fn extension_with(indices: &[i32]) -> Vec<u8> {
        let mut d = vec![0u8; EXTENSION_LEN];
        d[..8].copy_from_slice(&account::BITMAP_EXTENSION);
        d[8..40].copy_from_slice(&[3; 32]);
        for &i in indices {
            let (side, k) = if i > 0 {
                (40, i)
            } else {
                (40 + 12 * 64, -i - 1)
            };
            let (group, bit) = ((k / 512 - 1) as usize, (k % 512) as usize);
            let at = side + group * 64 + bit / 64 * 8;
            let mut w = u64::from_le_bytes(d[at..at + 8].try_into().unwrap());
            w |= 1 << (bit % 64);
            d[at..at + 8].copy_from_slice(&w.to_le_bytes());
        }
        d
    }

    fn walk(
        pair: &[u64; 16],
        ext: Option<&Extension<'_>>,
        from: i32,
        down: bool,
        most: usize,
    ) -> (Vec<i32>, Next) {
        let mut found = Vec::new();
        let mut at = from;
        loop {
            match next(pair, ext, at, down) {
                Next::Array(i) if found.len() < most => {
                    found.push(i);
                    at = if down { i - 1 } else { i + 1 };
                }
                other => return (found, other),
            }
        }
    }

    /// The arrays without liquidity are jumped, however many, and the
    /// array a search starts from counts.
    #[test]
    fn the_search_jumps_the_arrays_without_liquidity() {
        let pair = pair_with(&[-3, 0, 4, 5, 9]);
        assert_eq!(
            walk(&pair, None, 0, false, 9),
            (vec![0, 4, 5, 9], Next::NeedsExtension)
        );
        assert_eq!(
            walk(&pair, None, 2, true, 9),
            (vec![0, -3], Next::NeedsExtension)
        );
        assert_eq!(next(&pair, None, 7, false), Next::Array(9));
        assert_eq!(next(&pair, None, 7, true), Next::Array(5));
        assert_eq!(next(&pair, None, 5, true), Next::Array(5));
        assert_eq!(next(&pair_with(&[]), None, 0, true), Next::NeedsExtension);
    }

    /// Past the pair's bitmap the extension goes on, both ways and in its
    /// own order of bits, to the ends of the scale; without it the search
    /// stops where the program asks for it.
    #[test]
    fn the_extension_continues_the_pairs_bitmap_both_ways() {
        let pair = pair_with(&[-512, 511]);
        let data = extension_with(&[
            512, 1_023, 1_024, 6_655, -513, -1_024, -1_025, -1_089, -6_656,
        ]);
        let ext = Extension::decode(&data).unwrap();
        let e = Some(&ext);
        assert_eq!(
            walk(&pair, e, 511, false, 9),
            (vec![511, 512, 1_023, 1_024, 6_655], Next::None)
        );
        assert_eq!(
            walk(&pair, e, -512, true, 9),
            (vec![-512, -513, -1_024, -1_025, -1_089, -6_656], Next::None)
        );
        assert_eq!(next(&pair, e, 1_000, true), Next::Array(512));
        assert_eq!(next(&pair, e, -1_050, false), Next::Array(-1_025));
        assert_eq!(next(&pair, e, 600, true), Next::Array(512));
        assert_eq!(next(&pair, e, -600, false), Next::Array(-513));
        assert_eq!(
            walk(&pair, None, 511, false, 9),
            (vec![511], Next::NeedsExtension)
        );
        assert_eq!(next(&pair, None, 600, true), Next::NeedsExtension);
        assert_eq!(next(&pair, e, 6_656, false), Next::None);
        assert_eq!(next(&pair, e, -6_657, true), Next::None);
        let empty = extension_with(&[]);
        let empty = Extension::decode(&empty).unwrap();
        assert_eq!(next(&[0; 16], Some(&empty), 0, false), Next::None);
        assert_eq!(next(&[0; 16], Some(&empty), 0, true), Next::None);
    }

    /// The search against one that looks at one index at a time, on random
    /// bitmaps with and without the extension.
    #[test]
    fn the_search_is_the_one_index_at_a_time_search() {
        let mut s = 0x9E37_79B9_7F4A_7C15u64;
        let mut rnd = move || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            s
        };
        for round in 0..400 {
            let density = [1u64, 5, 50, 500][round % 4];
            let set: Vec<i32> = (-6_656..6_656)
                .filter(|_| rnd() % 10_000 < density)
                .collect();
            let (inner, outer): (Vec<i32>, Vec<i32>) = set.iter().partition(|i| in_pair(**i));
            let pair = pair_with(&inner);
            let data = extension_with(&outer);
            let ext = Extension::decode(&data).unwrap();
            let with = round % 3 != 0;
            let e = with.then_some(&ext);
            let from = (rnd() % 13_312) as i32 - 6_656;
            let down = rnd() % 2 == 0;
            let one_at_a_time = {
                let mut i = from;
                loop {
                    if !(-6_656..6_656).contains(&i) {
                        break Next::None;
                    }
                    if !in_pair(i) && !with {
                        break Next::NeedsExtension;
                    }
                    if set.contains(&i) {
                        break Next::Array(i);
                    }
                    i += if down { -1 } else { 1 };
                }
            };
            assert_eq!(
                next(&pair, e, from, down),
                one_at_a_time,
                "{round}: {from} {down}"
            );
        }
        let _ = Address::default();
    }
}
