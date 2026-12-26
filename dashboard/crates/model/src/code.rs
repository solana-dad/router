//! **The router's codes in words**: what each means and what to do of it,
//! from `codes.json`. The router's tests hold that every code it answers is
//! there.

use std::collections::BTreeMap;
use std::sync::OnceLock;

/// A code's two sentences.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
pub struct Words(
    /// What it means.
    pub String,
    /// What to do: empty where nothing helps.
    pub String,
);

/// The words of `code`, whatever it names after a colon (`held_out:<venue>`);
/// none of one a newer router says.
pub fn words(code: &str) -> Option<&'static Words> {
    let code = code.split_once(':').map_or(code, |(code, _)| code);
    static ALL: OnceLock<BTreeMap<String, Words>> = OnceLock::new();
    let all = ALL.get_or_init(|| {
        serde_json::from_str(include_str!("../codes.json"))
            .unwrap_or_else(|e| unreachable!("codes.json is part of the crate: {e}"))
    });
    all.get(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_has_its_words() {
        let words = words("reread_busy").expect("a code of the router");
        assert!(words.0.contains("read again") && words.1.contains("second"));
        assert_eq!(super::words("held_out:a venue"), super::words("held_out"));
        assert_eq!(super::words("of a newer router"), None);
    }
}
