//! **The fixed order of a list of pools**: by the base58 text of each
//! pool's address, read as its [`order`](dad_search::market::order) (its
//! first characters packed into a number) and, where two tie, as text.
//! Never by arrival, a hash or a pointer: two indexes of the same pools
//! list them alike, however the pools came.
//!
//! A list is kept sorted as pools come and go, one change of a boundary
//! at once ([`apply`]): a few found each by a binary search on its
//! place, many merged in one pass. No list is sorted again whole.

use std::collections::BTreeSet;

use dad_search::market::{text_order, PoolId};

/// The fewest changes of one boundary merged in one pass over a list,
/// rather than each found by a search: a pass moves the whole list once,
/// a search and an insert move half of it each time.
const MERGED: usize = 8;

/// **What comes into a list and what leaves it at one boundary.**
#[derive(Debug, Default)]
pub(crate) struct Change {
    pub(crate) come: Vec<PoolId>,
    pub(crate) gone: BTreeSet<PoolId>,
}

/// **Applies `change` to `list`**, in the fixed order: what leaves taken
/// out, what comes put where its place says, once however often it came.
/// `place` gives a pool's order and text.
pub(crate) fn apply<'a>(
    list: &mut Vec<PoolId>,
    change: Change,
    place: impl Fn(PoolId) -> (u32, &'a str),
) {
    let Change { mut come, gone } = change;
    if gone.len() < MERGED {
        for pool in &gone {
            if let Ok(at) = list.binary_search_by(|p| text_order(place(*p), place(*pool))) {
                if list[at] == *pool {
                    list.remove(at);
                }
            }
        }
    } else {
        list.retain(|p| !gone.contains(p));
    }
    come.retain(|p| !gone.contains(p));
    if come.len() < MERGED {
        for pool in come {
            if let Err(at) = list.binary_search_by(|p| text_order(place(*p), place(pool))) {
                list.insert(at, pool);
            }
        }
        return;
    }
    come.sort_by(|a, b| text_order(place(*a), place(*b)));
    come.dedup();
    let mut merged = Vec::with_capacity(list.len() + come.len());
    let (mut i, mut j) = (0, 0);
    while i < list.len() && j < come.len() {
        match text_order(place(list[i]), place(come[j])) {
            std::cmp::Ordering::Less => {
                merged.push(list[i]);
                i += 1;
            }
            std::cmp::Ordering::Greater => {
                merged.push(come[j]);
                j += 1;
            }
            std::cmp::Ordering::Equal => {
                merged.push(list[i]);
                i += 1;
                j += 1;
            }
        }
    }
    merged.extend_from_slice(&list[i..]);
    merged.extend_from_slice(&come[j..]);
    *list = merged;
}

/// Whether `list` is in the fixed order.
#[cfg(test)]
pub(crate) fn sorted<'a>(list: &[PoolId], place: impl Fn(PoolId) -> (u32, &'a str)) -> bool {
    list.windows(2)
        .all(|w| text_order(place(w[0]), place(w[1])) == std::cmp::Ordering::Less)
}

#[cfg(test)]
mod tests {
    use super::*;

    use dad_search::market::order;
    use dad_venue::Address;

    /// Made-up addresses spread over the alphabet at every place, in the
    /// order a draw gives them.
    fn texts(n: u32) -> Vec<String> {
        let mut x = 0x9E37_79B9_7F4A_7C15u64;
        (0..n)
            .map(|_| {
                let mut bytes = [0u8; 32];
                for b in &mut bytes {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    *b = x as u8;
                }
                Address::new_from_array(bytes).to_string()
            })
            .collect()
    }

    /// **Pools put in a few at a time and many at once are in the order
    /// of their texts**, on 100,000 addresses come in the order a draw
    /// gives them; every other one taken out, a few and many at a time,
    /// leaves the rest in order; a pool that comes twice is there once.
    #[test]
    fn pools_put_a_few_or_many_at_a_time_are_in_the_order_of_their_texts() {
        let texts = texts(100_000);
        let orders: Vec<u32> = texts.iter().map(|t| order(t)).collect();
        let place = |p: PoolId| (orders[p.0 as usize], texts[p.0 as usize].as_str());
        let mut list = Vec::new();
        let mut n = 0u32;
        for batch in [1usize, 3, 7, 8, 50, 1_000].iter().cycle() {
            let end = (n + *batch as u32).min(texts.len() as u32);
            let mut come: Vec<PoolId> = (n..end).map(PoolId).collect();
            come.push(PoolId(0));
            apply(
                &mut list,
                Change {
                    come,
                    gone: BTreeSet::new(),
                },
                place,
            );
            n = end;
            if n == texts.len() as u32 {
                break;
            }
        }
        assert_eq!(list.len(), texts.len());
        let by_text: Vec<&str> = list.iter().map(|p| place(*p).1).collect();
        let mut sorted_texts = by_text.clone();
        sorted_texts.sort_unstable();
        assert_eq!(by_text, sorted_texts);
        assert!(sorted(&list, place));
        let mut gone: Vec<PoolId> = (0..texts.len() as u32).step_by(2).map(PoolId).collect();
        for batch in [1usize, 5, 2_000, 9].iter().cycle() {
            if gone.is_empty() {
                break;
            }
            let take = (*batch).min(gone.len());
            let now: BTreeSet<PoolId> = gone.drain(..take).collect();
            apply(
                &mut list,
                Change {
                    come: Vec::new(),
                    gone: now,
                },
                place,
            );
        }
        assert_eq!(list.len(), 50_000);
        assert!(sorted(&list, place));
    }
}
