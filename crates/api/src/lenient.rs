//! **The lenient readers**: what a request's fields are read with.
//!
//! A client writes a number as a number or as text, a list as text with
//! commas or as an array, a switch as `true` or `1` or `yes`; a query
//! string has only text. Each reader here takes every spelling of its
//! kind, everything the router has always taken among them, and a field
//! nobody reads is ignored. What an answer writes is never read here:
//! amounts go out as decimal text, and the rest as they always have.
//!
//! Each is a `deserialize_with` function, and works on bytes and on a
//! parsed value alike.
//!
//! **A request that does not read is a 400 whose `reason` is the reader's
//! sentence.** Where the router refused the same request before, the
//! sentence is the one it gave, word for word (`invalid type: string
//! "maybe", expected a boolean`, `not a u64: x`, `out of range integral
//! type conversion attempted`, `expected u64 or decimal string`), with
//! one exception: a number past its field's type was refused in another
//! language, and is now `<n>: out of range`. A request the router refused
//! and these readers take (a switch or a number written as text, `yes`,
//! `1`) has no sentence; one that fails both ways for another reason (a
//! text that is no number where a number was required as such) says
//! what this reader expected.

use std::fmt;

use serde::de::{self, DeserializeOwned, Deserializer, Visitor};
use serde::Deserialize;
use serde_json::{Map, Value};

/// The fields a query string may repeat, whose values are one list.
pub const LISTS: [&str; 6] = [
    "dexes",
    "excludeDexes",
    "includeDex",
    "excludeDex",
    "middleMints",
    "next",
];

/// A number's text, or `not a u64: <text>`, the text as the client wrote
/// it, in ASCII ([`echoed`](crate::parse::echoed)).
fn parse_u64(text: &str) -> Result<u64, String> {
    text.trim()
        .parse::<u64>()
        .map_err(|_| format!("not a u64: {}", crate::parse::echoed(text)))
}

struct U64;

impl<'de> Visitor<'de> for U64 {
    type Value = u64;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("u64 or decimal string")
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<u64, E> {
        Ok(v)
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<u64, E> {
        u64::try_from(v).map_err(E::custom)
    }

    fn visit_u128<E: de::Error>(self, v: u128) -> Result<u64, E> {
        u64::try_from(v).map_err(E::custom)
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<u64, E> {
        parse_u64(v).map_err(E::custom)
    }
}

struct OptionU64;

impl<'de> Visitor<'de> for OptionU64 {
    type Value = Option<u64>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("u64, decimal string, or null")
    }

    fn visit_unit<E: de::Error>(self) -> Result<Option<u64>, E> {
        Ok(None)
    }

    fn visit_none<E: de::Error>(self) -> Result<Option<u64>, E> {
        Ok(None)
    }

    fn visit_some<D: Deserializer<'de>>(self, d: D) -> Result<Option<u64>, D::Error> {
        d.deserialize_any(U64).map(Some)
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<Option<u64>, E> {
        U64.visit_u64(v).map(Some)
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<Option<u64>, E> {
        U64.visit_i64(v).map(Some)
    }

    fn visit_u128<E: de::Error>(self, v: u128) -> Result<Option<u64>, E> {
        U64.visit_u128(v).map(Some)
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<Option<u64>, E> {
        if v.is_empty() {
            return Ok(None);
        }
        U64.visit_str(v).map(Some)
    }
}

/// **An amount**: a u64 as a number or as decimal text.
pub fn amount<'de, D: Deserializer<'de>>(d: D) -> Result<u64, D::Error> {
    d.deserialize_any(U64)
}

/// [`amount`], or nothing: absent, `null` or empty text.
pub fn amount_opt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<u64>, D::Error> {
    d.deserialize_any(OptionU64)
}

/// **A smaller number**, as a number or as decimal text, or nothing; one
/// past its type is refused, `<n>: out of range`.
pub fn number<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<u64>,
{
    match d.deserialize_any(OptionU64)? {
        None => Ok(None),
        Some(n) => T::try_from(n)
            .map(Some)
            .map_err(|_| de::Error::custom(format!("{n}: out of range"))),
    }
}

/// [`number`], where the field must be there.
pub fn count<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<u64>,
{
    let n = d.deserialize_any(U64)?;
    T::try_from(n).map_err(|_| de::Error::custom(format!("{n}: out of range")))
}

struct Text;

impl<'de> Visitor<'de> for Text {
    type Value = String;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a string")
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<String, E> {
        Ok(v.to_string())
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<String, E> {
        U64.visit_i64(v).map(|v| v.to_string())
    }

    fn visit_u128<E: de::Error>(self, v: u128) -> Result<String, E> {
        Ok(v.to_string())
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<String, E> {
        Ok(v.to_string())
    }

    fn visit_string<E: de::Error>(self, v: String) -> Result<String, E> {
        Ok(v)
    }
}

/// **An amount kept as its text**: text as it was written, a number as
/// its digits. For a quote sent back, whose amounts its checks read with
/// the field's name.
pub fn amount_text<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    d.deserialize_any(Text)
}

/// [`amount_text`], or nothing.
pub fn amount_text_opt<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    match Option::<Value>::deserialize(d)? {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(Value::Number(n)) if n.is_u64() => Ok(Some(n.to_string())),
        Some(other) => Err(de::Error::invalid_type(unexpected(&other), &"a string")),
    }
}

/// **A field this router added to an answer, read back** where a client
/// sends the answer back (a quote inside a build's request): a value that
/// does not read is absent, as a key the client does not know of is.
/// Nothing is refused for it.
pub fn added<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned,
{
    Ok(T::deserialize(Value::deserialize(d)?).ok())
}

/// [`added`], a number read by [`number`].
pub fn added_number<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: TryFrom<u64>,
{
    let read: Result<Option<T>, serde_json::Error> = number(Value::deserialize(d)?);
    Ok(read.ok().flatten())
}

/// [`added`], a switch read by [`switch`].
pub fn added_switch<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    let read: Result<Option<bool>, serde_json::Error> = switch(Value::deserialize(d)?);
    Ok(read.ok().flatten())
}

/// [`added`], an amount kept as its text by [`amount_text_opt`].
pub fn added_amount_text<'de, D: Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    let read: Result<Option<String>, serde_json::Error> = amount_text_opt(Value::deserialize(d)?);
    Ok(read.ok().flatten())
}

/// The switch a text says, any case: `true`, `1`, `yes`, `false`, `0`,
/// `no`.
pub fn switch_text(text: &str) -> Option<bool> {
    const ON: [&str; 3] = ["true", "1", "yes"];
    const OFF: [&str; 3] = ["false", "0", "no"];
    let text = text.trim();
    if ON.iter().any(|w| w.eq_ignore_ascii_case(text)) {
        Some(true)
    } else if OFF.iter().any(|w| w.eq_ignore_ascii_case(text)) {
        Some(false)
    } else {
        None
    }
}

/// What a value is, in the words serde refuses it with.
fn unexpected(value: &Value) -> de::Unexpected<'_> {
    match value {
        Value::Null => de::Unexpected::Unit,
        Value::Bool(b) => de::Unexpected::Bool(*b),
        Value::Number(n) => match (n.as_u64(), n.as_i64(), n.as_f64()) {
            (Some(u), _, _) => de::Unexpected::Unsigned(u),
            (None, Some(i), _) => de::Unexpected::Signed(i),
            (_, _, Some(f)) => de::Unexpected::Float(f),
            _ => de::Unexpected::Other("number"),
        },
        Value::String(s) => de::Unexpected::Str(s),
        Value::Array(_) => de::Unexpected::Seq,
        Value::Object(_) => de::Unexpected::Map,
    }
}

/// **A switch**: `true` or `false`, `1` or `0` as a number, or one of
/// [`switch_text`]'s words as text; or nothing. Anything else is refused
/// as serde refuses it where a boolean is wanted.
pub fn switch<'de, D: Deserializer<'de>>(d: D) -> Result<Option<bool>, D::Error> {
    let value = match Option::<Value>::deserialize(d)? {
        None | Some(Value::Null) => return Ok(None),
        Some(value) => value,
    };
    let read = match &value {
        Value::Bool(b) => Some(*b),
        Value::Number(n) if n.as_u64() == Some(1) => Some(true),
        Value::Number(n) if n.as_u64() == Some(0) => Some(false),
        Value::String(s) => switch_text(s),
        _ => None,
    };
    read.map(Some)
        .ok_or_else(|| de::Error::invalid_type(unexpected(&value), &"a boolean"))
}

/// **A list of names**, as the router has always read one: text with
/// commas, or an array whose texts and numbers are names (a number by its
/// digits) and whose other items are dropped; each name trimmed, empty
/// ones dropped. Nothing, `null`, a switch or an object is no list: no
/// filter.
pub fn names<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    fn split(text: &str, out: &mut Vec<String>) {
        out.extend(
            text.split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string),
        );
    }
    let mut out = Vec::new();
    match Option::<Value>::deserialize(d)? {
        Some(Value::String(s)) => split(&s, &mut out),
        Some(Value::Number(n)) => out.push(n.to_string()),
        Some(Value::Array(items)) => {
            for item in items {
                match item {
                    Value::String(s) => split(&s, &mut out),
                    Value::Number(n) => out.push(n.to_string()),
                    Value::Null | Value::Bool(_) | Value::Array(_) | Value::Object(_) => {}
                }
            }
        }
        None | Some(Value::Null | Value::Bool(_) | Value::Object(_)) => {}
    }
    Ok(out)
}

/// The most names a list of venues holds (`includeDex`, `excludeDex`):
/// as many as a set of venues has places, every spelling of every venue
/// a router serves with room to spare, and a client that lists all a
/// provider's labels to keep one out within it.
pub const VENUES_MOST: usize = dad_search::route::VenueSet::PLACES as usize;

/// **A list of venues**: a list ([`names`]) of [`VENUES_MOST`] names at
/// most. A longer one refuses the request before a name is looked up,
/// or repeated in an answer.
pub fn venues<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    let names = names(d)?;
    if names.len() > VENUES_MOST {
        return Err(de::Error::custom(format!(
            "{} venues named: {VENUES_MOST} at most",
            names.len()
        )));
    }
    Ok(names)
}

/// **A list of amounts**: an array whose items are amounts ([`amount`]),
/// or text with commas between them; nothing or `null` is none. An item
/// that is no amount refuses the request with [`amount`]'s sentence.
pub fn amounts<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<u64>, D::Error> {
    let mut out = Vec::new();
    match Option::<Value>::deserialize(d)? {
        None | Some(Value::Null) => {}
        Some(Value::String(s)) => {
            for item in s.split(',').filter(|item| !item.trim().is_empty()) {
                out.push(parse_u64(item).map_err(de::Error::custom)?);
            }
        }
        Some(Value::Array(items)) => {
            for item in items {
                out.push(amount(item).map_err(de::Error::custom)?);
            }
        }
        Some(other) => out.push(amount(other).map_err(de::Error::custom)?),
    }
    Ok(out)
}

/// **A query string's pairs as the object a body would be**, its pairs
/// already decoded, as the router has always read them: `true` and
/// `false`, in any case, are switches and every other value is text; a
/// field of [`LISTS`] repeated after text is one text, its values joined
/// with commas; any other repeated keeps its last.
pub fn query<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Map<String, Value> {
    let mut map = Map::new();
    for (key, value) in pairs {
        let read = if value.eq_ignore_ascii_case("true") {
            Value::Bool(true)
        } else if value.eq_ignore_ascii_case("false") {
            Value::Bool(false)
        } else {
            Value::String(value.to_string())
        };
        match map.get_mut(key) {
            Some(Value::String(joined)) if LISTS.contains(&key) => {
                joined.push(',');
                joined.push_str(value);
            }
            _ => {
                map.insert(key.to_string(), read);
            }
        }
    }
    map
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::Deserialize;

    #[derive(Debug, Deserialize, PartialEq, Default)]
    #[serde(rename_all = "camelCase")]
    struct Read {
        #[serde(default, deserialize_with = "amount_opt")]
        amount: Option<u64>,
        #[serde(default, deserialize_with = "number")]
        small: Option<u8>,
        #[serde(default, deserialize_with = "switch")]
        on: Option<bool>,
        #[serde(default, deserialize_with = "names")]
        list: Vec<String>,
        #[serde(default, deserialize_with = "venues")]
        venues: Vec<String>,
        #[serde(default, deserialize_with = "amount_text_opt")]
        text: Option<String>,
    }

    fn read(json: &str) -> Result<Read, String> {
        serde_json::from_str(json).map_err(|e| e.to_string())
    }

    #[test]
    fn a_number_reads_as_a_number_or_as_its_text() {
        assert_eq!(read(r#"{"amount":7}"#).unwrap().amount, Some(7));
        assert_eq!(read(r#"{"amount":"7"}"#).unwrap().amount, Some(7));
        assert_eq!(read(r#"{"amount":" 7 "}"#).unwrap().amount, Some(7));
        assert_eq!(read(r#"{"amount":""}"#).unwrap().amount, None);
        assert_eq!(read(r#"{"amount":null}"#).unwrap().amount, None);
        assert_eq!(
            read(r#"{"amount":"18446744073709551615"}"#).unwrap().amount,
            Some(u64::MAX)
        );
        assert!(read(r#"{"amount":"18446744073709551616"}"#)
            .unwrap_err()
            .starts_with("not a u64: 18446744073709551616"));
        // What the client wrote is repeated in ASCII.
        assert!(read("{\"amount\":\"\u{4e00}\"}")
            .unwrap_err()
            .starts_with("not a u64: \\u{4e00}"));
        // Refused in the words the router has always refused them with.
        assert!(read(r#"{"amount":-1}"#)
            .unwrap_err()
            .starts_with("out of range integral type conversion attempted"));
        assert!(read(r#"{"amount":[1]}"#)
            .unwrap_err()
            .starts_with("invalid type: sequence, expected u64, decimal string, or null"));
        assert!(read(r#"{"amount":"1e3"}"#).is_err());
        assert!(read(r#"{"amount":1.5}"#).is_err());
        assert_eq!(read(r#"{"small":"255"}"#).unwrap().small, Some(255));
        assert!(read(r#"{"small":256}"#)
            .unwrap_err()
            .starts_with("256: out of range"));
    }

    #[test]
    fn a_switch_reads_in_every_spelling_and_no_other() {
        for (text, on) in [
            ("true", true),
            ("TRUE", true),
            ("1", true),
            ("yes", true),
            ("Yes", true),
            ("false", false),
            ("0", false),
            ("no", false),
            ("NO", false),
        ] {
            assert_eq!(switch_text(text), Some(on), "{text}");
            assert_eq!(read(&format!(r#"{{"on":"{text}"}}"#)).unwrap().on, Some(on));
        }
        assert_eq!(read(r#"{"on":true}"#).unwrap().on, Some(true));
        assert_eq!(read(r#"{"on":0}"#).unwrap().on, Some(false));
        assert_eq!(read(r#"{}"#).unwrap().on, None);
        assert!(read(r#"{"on":"maybe"}"#)
            .unwrap_err()
            .starts_with(r#"invalid type: string "maybe", expected a boolean"#));
        assert!(read(r#"{"on":2}"#)
            .unwrap_err()
            .starts_with("invalid type: integer `2`, expected a boolean"));
        assert!(read(r#"{"on":[true]}"#)
            .unwrap_err()
            .starts_with("invalid type: sequence, expected a boolean"));
    }

    #[test]
    fn a_list_reads_from_commas_or_an_array() {
        let want = vec!["Kit Vaults".to_string(), "kit-walk".to_string()];
        assert_eq!(
            read(r#"{"list":"Kit Vaults, kit-walk"}"#).unwrap().list,
            want
        );
        assert_eq!(
            read(r#"{"list":"Kit Vaults,,kit-walk,"}"#).unwrap().list,
            want
        );
        assert_eq!(
            read(r#"{"list":["Kit Vaults","kit-walk"]}"#).unwrap().list,
            want
        );
        assert_eq!(
            read(r#"{"list":["Kit Vaults,kit-walk",""]}"#).unwrap().list,
            want
        );
        assert_eq!(read(r#"{"list":[7]}"#).unwrap().list, ["7"]);
        assert!(read(r#"{"list":""}"#).unwrap().list.is_empty());
        assert!(read(r#"{"list":","}"#).unwrap().list.is_empty());
        assert!(read(r#"{"list":null}"#).unwrap().list.is_empty());
        // What is no name is no filter alone, and dropped from an array.
        assert!(read(r#"{"list":true}"#).unwrap().list.is_empty());
        assert!(read(r#"{"list":false}"#).unwrap().list.is_empty());
        assert!(read(r#"{"list":{"a":1}}"#).unwrap().list.is_empty());
        assert_eq!(
            read(r#"{"list":[true,{"a":1},"Kit Vaults",null,["x"],"kit-walk"]}"#)
                .unwrap()
                .list,
            want
        );
    }

    /// A list of venues longer than a set has places is refused, written
    /// as an array or as text with commas.
    #[test]
    fn a_list_of_venues_has_a_most() {
        let most = vec!["kit-walk"; VENUES_MOST];
        let json = serde_json::json!({ "venues": most }).to_string();
        assert_eq!(read(&json).unwrap().venues.len(), VENUES_MOST);
        let over = vec!["kit-walk"; VENUES_MOST + 1];
        for json in [
            serde_json::json!({ "venues": over }).to_string(),
            serde_json::json!({ "venues": over.join(",") }).to_string(),
        ] {
            assert!(read(&json)
                .unwrap_err()
                .starts_with("257 venues named: 256 at most"));
        }
        assert_eq!(
            read(&serde_json::json!({ "list": over }).to_string())
                .unwrap()
                .list
                .len(),
            257
        );
    }

    #[test]
    fn an_amount_kept_as_text_is_the_text_written() {
        assert_eq!(
            read(r#"{"text":"0100"}"#).unwrap().text.as_deref(),
            Some("0100")
        );
        assert_eq!(
            read(r#"{"text":5000}"#).unwrap().text.as_deref(),
            Some("5000")
        );
        assert_eq!(read(r#"{"text":null}"#).unwrap().text, None);
        assert!(read(r#"{"text":[1]}"#)
            .unwrap_err()
            .starts_with("invalid type: sequence, expected a string"));
    }

    /// A query's pairs are the object a body would be: `true` and
    /// `false` are switches, a list repeated after text is one text with
    /// commas, anything else keeps its last value.
    #[test]
    fn a_query_is_the_object_a_body_would_be() {
        let map = query([
            ("amount", "5"),
            ("dexes", "Kit Vaults"),
            ("slippageBps", "10"),
            ("dexes", "kit-walk"),
            ("slippageBps", "50"),
            ("onlyDirectRoutes", "TRUE"),
            ("includeDex", "false"),
            ("excludeDex", "true"),
            ("excludeDex", "kit-curve"),
        ]);
        assert_eq!(
            Value::Object(map),
            serde_json::json!({
                "amount": "5",
                "dexes": "Kit Vaults,kit-walk",
                "slippageBps": "50",
                "onlyDirectRoutes": true,
                "includeDex": false,
                "excludeDex": "kit-curve",
            })
        );
    }
}
