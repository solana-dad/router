//! **What a token and a venue are called**: the names the page read from
//! the tables `tokens` and `venues`, for every visual.
//!
//! There are a few hundred venues, and every page has the names of all. The
//! tokens a router meets are tens of thousands, more each day: a page asks
//! for those it writes ([`mint`] keeps account of them), and no others.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use dash_model::board::Range;
use dash_model::query::Ask;

use crate::text::short;
use crate::Frame;

/// The coins every wallet names: these alone may be called so.
const COINS: [(&str, &str); 3] = [
    ("So11111111111111111111111111111111111111112", "SOL"),
    ("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", "USDC"),
    ("Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB", "USDT"),
];

/// The mints asked at once: what is written past them is asked next.
const ASKED: usize = 2_000;

/// A token's symbol and its longer name, or a venue's name alone.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Name {
    symbol: String,
    name: String,
    /// Another token has the symbol too.
    shared: bool,
}

#[derive(Default)]
struct Held {
    /// By mint, and by the router's word for a venue.
    names: BTreeMap<String, Name>,
    /// The mints written since the last were asked.
    written: BTreeSet<String>,
    /// The mints asked last.
    asked: BTreeSet<String>,
}

thread_local! {
    static HELD: RefCell<Held> = RefCell::default();
}

fn asks(sql: &str) -> Ask {
    Ask {
        sql: sql.to_string(),
        range: Range::default(),
        points: 1,
        variables: BTreeMap::new(),
        rows: 20_000,
    }
}

/// Asks for the name of every venue.
pub fn venues() -> Ask {
    asks(
        "select venue, max(label), '', false from venues \
         where at > (select max(at) from venues) - interval '1 hour' group by venue",
    )
}

/// **Asks for the names of the mints written**, once there is one that was
/// not asked: those with no name yet before the others, and with them the
/// ones asked last, whose symbol another token may come to have.
pub fn tokens() -> Option<Ask> {
    HELD.with_borrow_mut(|held| {
        if held.written.is_subset(&held.asked) {
            return None;
        }
        let written = std::mem::take(&mut held.written);
        let asked = std::mem::take(&mut held.asked);
        let before: Vec<String> = asked.difference(&written).cloned().collect();
        let mut mints: Vec<String> = written.into_iter().collect();
        mints.sort_by_key(|m| (held.names.contains_key(m), asked.contains(m)));
        mints.extend(before);
        let rest = mints.split_off(mints.len().min(ASKED));
        let unnamed = rest.into_iter().filter(|m| !held.names.contains_key(m));
        held.written = unnamed.filter(|m| !asked.contains(m)).collect();
        held.asked = mints.into_iter().collect();
        // One word of them all: a query of a word each takes thrice as long.
        let mut ask = asks(
            "with written as (select mint, max(symbol) as symbol, max(name) as name from tokens \
             where mint in (select unnest(string_to_array($mints, ','))) group by mint) \
             select w.mint, w.symbol, w.name, min(t.mint) <> max(t.mint) from written w \
             left join tokens t on lower(t.symbol) = lower(w.symbol) group by 1, 2, 3",
        );
        let mints: Vec<&str> = held.asked.iter().map(String::as_str).collect();
        ask.variables
            .insert("mints".to_string(), mints.join(",").into());
        Some(ask)
    })
}

/// Takes the names that answer [`venues`] or [`tokens`]; whether any is new
/// or changed.
pub fn take(frame: &Frame) -> bool {
    HELD.with_borrow_mut(|held| {
        let mut changed = false;
        for row in 0..frame.rows() {
            let name = Name {
                symbol: frame.plain(1, row),
                name: frame.plain(2, row),
                shared: frame.plain(3, row) == "true",
            };
            let of = frame.plain(0, row);
            if held.names.get(&of) != Some(&name) {
                held.names.insert(of, name);
                changed = true;
            }
        }
        changed
    })
}

/// A venue, as people call it: else the router's word.
pub fn venue(word: &str) -> String {
    HELD.with_borrow(|held| {
        let name = held.names.get(word).filter(|n| !n.symbol.is_empty());
        name.map_or(word, |n| &n.symbol).to_string()
    })
}

/// A mint, as it is read: its symbol, else its two ends. A token's maker
/// writes its symbol, so one that is a known coin's, or another token's
/// too, has the address beside it; and one with a letter past the plain
/// ones, which may look like another or like none.
pub fn mint(address: &str) -> String {
    if let Some((_, coin)) = COINS.iter().find(|(a, _)| *a == address) {
        return (*coin).to_string();
    }
    HELD.with_borrow_mut(|held| {
        if !address.is_empty() && !address.contains(',') {
            held.written.insert(address.to_string());
        }
        let Some(name) = held.names.get(address).filter(|n| !n.symbol.is_empty()) else {
            return short(address);
        };
        let same = |s: &str| s.eq_ignore_ascii_case(&name.symbol);
        let coin = COINS.iter().any(|(_, coin)| same(coin));
        let plain = name.symbol.bytes().all(|b| b.is_ascii_graphic());
        if !plain || coin || name.shared {
            return format!("{} ({})", name.symbol, short(address));
        }
        name.symbol.clone()
    })
}

/// The whole of what is known of a mint: its longer name and its address.
pub fn whole(address: &str) -> String {
    HELD.with_borrow(|held| match held.names.get(address) {
        Some(n) if !n.name.is_empty() => format!("{}\n{address}", n.name),
        _ => address.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The names a store answered.
    fn hold<const N: usize>(names: [(&str, &str, bool); N]) {
        HELD.with_borrow_mut(|held| {
            for (of, symbol, shared) in names {
                let (symbol, name) = (symbol.to_string(), "A token".to_string());
                let name = Name {
                    symbol,
                    name,
                    shared,
                };
                held.names.insert(of.to_string(), name);
            }
        });
    }

    #[test]
    fn a_symbol_two_tokens_have_shows_which_one_it_is() {
        let mint_of = |c: char| c.to_string().repeat(40);
        let (one, two, false_coin, like) = (mint_of('a'), mint_of('b'), mint_of('d'), mint_of('e'));
        assert_eq!(mint(&one), "aaaa…aaaa", "not read yet");
        assert_eq!(venue("TideAmm"), "TideAmm", "not read yet");
        hold([
            (&one, "ONE", false),
            (&two, "TWO", true),
            (&false_coin, "USDC", false),
            (&like, "USD\u{ad}C", false),
            ("TideAmm", "Tide AMM", false),
        ]);
        assert_eq!(mint(&one), "ONE");
        assert_eq!(mint(&two), "TWO (bbbb…bbbb)");
        assert_eq!(mint(&false_coin), "USDC (dddd…dddd)");
        assert_eq!(mint("So11111111111111111111111111111111111111112"), "SOL");
        assert_eq!(mint(&like), "USD\u{ad}C (eeee…eeee)");
        assert_eq!(whole(&one), format!("A token\n{one}"));
        assert_eq!(venue("TideAmm"), "Tide AMM");
    }

    #[test]
    fn the_mints_written_are_asked_and_each_once() {
        let of = |n: usize| format!("{n:0>40}");
        assert_eq!(tokens(), None, "none is written");
        // More than are asked at once: the rest next, though no page writes
        // them again.
        for n in 0..=ASKED {
            mint(&of(n));
        }
        let asked = |n| tokens().map(|ask| ask.variables["mints"].to_string().contains(&of(n)));
        assert_eq!(asked(0), Some(true));
        assert_eq!(asked(ASKED), Some(true));
        assert_eq!(tokens(), None, "all are asked");
        mint(&of(ASKED));
        assert_eq!(tokens(), None, "it was asked");
    }
}
