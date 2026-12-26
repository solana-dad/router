//! What the page's address says: which board, over which time, with which
//! choices, so that a link shows another person the same.

use std::collections::BTreeMap;

use dash_model::board::Range;

/// What the page shows: `#/board/<name>?…`, `#/page/<name>`, `#/new`, or
/// nothing, the first board.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) enum At {
    #[default]
    First,
    /// A board that is no file yet.
    New,
    Board(String, Asked),
    Page(String),
}

/// What an address asks of a board, past its name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Asked {
    pub range: Option<Range>,
    /// The variables that are not null, by name.
    pub values: BTreeMap<String, String>,
}

/// A variable's name in an address, apart from the range's words.
const VARIABLE: &str = "var-";

impl At {
    pub fn read(hash: &str) -> At {
        let path = hash.trim_start_matches('#').trim_start_matches('/');
        let (path, asked) = path.split_once('?').unwrap_or((path, ""));
        match path.split_once('/') {
            Some(("board", name)) if !name.is_empty() => At::Board(plain(name), Asked::read(asked)),
            Some(("page", name)) => At::Page(plain(name)),
            _ if path == "new" => At::New,
            _ => At::First,
        }
    }

    pub fn hash(&self) -> String {
        match self {
            At::First => "#/".to_string(),
            At::New => "#/new".to_string(),
            At::Page(name) => format!("#/page/{}", quoted(name)),
            At::Board(name, asked) => {
                let asked = asked.text();
                let mark = if asked.is_empty() { "" } else { "?" };
                format!("#/board/{}{mark}{asked}", quoted(name))
            }
        }
    }
}

impl Asked {
    fn read(text: &str) -> Asked {
        let mut words: BTreeMap<String, String> = text
            .split('&')
            .filter_map(|pair| pair.split_once('='))
            .map(|(name, value)| (plain(name), plain(value)))
            .collect();
        let number = |name: &str| words.get(name).and_then(|w| w.parse::<i64>().ok());
        let range = match (number("last"), number("from"), number("to")) {
            (Some(last), ..) if last > 0 => Some(Range::Last {
                last_ms: last.unsigned_abs(),
            }),
            (_, Some(from_ms), Some(to_ms)) if from_ms < to_ms => {
                Some(Range::Between { from_ms, to_ms })
            }
            _ => None,
        };
        words.retain(|name, _| name.starts_with(VARIABLE));
        let name = |(name, value): (String, String)| (name[VARIABLE.len()..].to_string(), value);
        Asked {
            range,
            values: words.into_iter().map(name).collect(),
        }
    }

    fn text(&self) -> String {
        let mut words = match self.range {
            None => Vec::new(),
            Some(Range::Last { last_ms }) => vec![format!("last={last_ms}")],
            Some(Range::Between { from_ms, to_ms }) => {
                vec![format!("from={from_ms}"), format!("to={to_ms}")]
            }
        };
        let value = |(n, v): (&String, &String)| format!("{VARIABLE}{}={}", quoted(n), quoted(v));
        words.extend(self.values.iter().map(value));
        words.join("&")
    }
}

/// A word as an address carries it.
fn quoted(word: &str) -> String {
    let mut out = String::new();
    for b in word.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b.into());
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A word an address carried.
fn plain(word: &str) -> String {
    let mut out = Vec::new();
    let mut rest = word.as_bytes();
    while let Some((b, after)) = rest.split_first() {
        let hex = after.get(..2).filter(|_| *b == b'%');
        let hex = hex.and_then(|h| std::str::from_utf8(h).ok());
        if let Some(byte) = hex.and_then(|h| u8::from_str_radix(h, 16).ok()) {
            out.push(byte);
            rest = &after[2..];
        } else {
            out.push(*b);
            rest = after;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_comes_back_the_same() {
        let values = [("router".to_string(), "ß & 50%=x".to_string())];
        for range in [
            None,
            Some(Range::Last { last_ms: 60_000 }),
            Some(Range::Between {
                from_ms: 5,
                to_ms: 9,
            }),
        ] {
            let asked = Asked {
                range,
                values: values.clone().into(),
            };
            let at = At::Board("a-board".to_string(), asked);
            assert_eq!(At::read(&at.hash()), at, "{}", at.hash());
        }
        for at in [At::First, At::New, At::Page("mine".to_string())] {
            assert_eq!(At::read(&at.hash()), at);
        }
    }

    #[test]
    fn an_address_that_is_wrong_asks_nothing() {
        let own = |hash: &str| At::read(hash);
        let plain = At::Board("a".to_string(), Asked::default());
        assert_eq!(own("#/board/a?last=-5&from=9&to=1&x&=&router=a"), plain);
        assert_eq!(own("#/board/"), At::First);
        assert_eq!(own("#/%zz"), At::First);
    }
}
