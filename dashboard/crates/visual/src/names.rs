//! **What a token and a venue are called**: the names the page read from
//! the tables `tokens` and `venues`, for every visual.

use std::cell::RefCell;
use std::collections::BTreeMap;

use crate::text::short;

/// The coins every wallet names: these alone may be called so.
const COINS: [(&str, &str); 3] = [
    ("So11111111111111111111111111111111111111112", "SOL"),
    ("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", "USDC"),
    ("Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB", "USDT"),
];

/// A token's symbol and its longer name, or a venue's name alone.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Name {
    pub symbol: String,
    pub name: String,
}

thread_local! {
    static NAMES: RefCell<BTreeMap<String, Name>> = RefCell::default();
}

/// Takes the names there are, by mint and by the router's word for a venue;
/// whether any changed.
pub fn set(names: BTreeMap<String, Name>) -> bool {
    NAMES.with_borrow_mut(|held| {
        let changed = *held != names;
        *held = names;
        changed
    })
}

/// A venue, as people call it: else the router's word.
pub fn venue(word: &str) -> String {
    NAMES.with_borrow(|names| {
        let name = names.get(word).filter(|n| !n.symbol.is_empty());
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
    NAMES.with_borrow(|names| {
        let Some(name) = names.get(address).filter(|n| !n.symbol.is_empty()) else {
            return short(address);
        };
        let same = |s: &str| s.eq_ignore_ascii_case(&name.symbol);
        let coin = COINS.iter().any(|(_, coin)| same(coin));
        let plain = name.symbol.bytes().all(|b| b.is_ascii_graphic());
        if !plain || coin || names.values().filter(|n| same(&n.symbol)).count() > 1 {
            return format!("{} ({})", name.symbol, short(address));
        }
        name.symbol.clone()
    })
}

/// The whole of what is known of a mint: its longer name and its address.
pub fn whole(address: &str) -> String {
    NAMES.with_borrow(|names| match names.get(address) {
        Some(n) if !n.name.is_empty() => format!("{}\n{address}", n.name),
        _ => address.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_symbol_two_tokens_have_shows_which_one_it_is() {
        let name = |symbol: &str| Name {
            symbol: symbol.to_string(),
            name: "A token".to_string(),
        };
        let mint_of = |c: char| c.to_string().repeat(40);
        let (one, two, three, false_coin) =
            (mint_of('a'), mint_of('b'), mint_of('c'), mint_of('d'));
        assert_eq!(mint(&one), "aaaa…aaaa", "not read yet");
        let names = [
            (one.clone(), name("ONE")),
            (two.clone(), name("TWO")),
            (three.clone(), name("two")),
            (false_coin.clone(), name("USDC")),
        ];
        assert!(set(names.clone().into()));
        assert!(!set(names.into()));
        assert_eq!(mint(&one), "ONE");
        assert_eq!(mint(&two), "TWO (bbbb…bbbb)");
        assert_eq!(mint(&false_coin), "USDC (dddd…dddd)");
        assert_eq!(mint("So11111111111111111111111111111111111111112"), "SOL");
        let like = mint_of('e');
        assert!(set([(like.clone(), name("USD\u{ad}C"))].into()));
        assert_eq!(mint(&like), "USD\u{ad}C (eeee…eeee)");
        set([(one.clone(), name("ONE"))].into());
        assert_eq!(whole(&one), format!("A token\n{one}"));
        assert_eq!(venue("TideAmm"), "TideAmm", "not read yet");
        set([("TideAmm".to_string(), name("Tide AMM"))].into());
        assert_eq!(venue("TideAmm"), "Tide AMM");
    }
}
