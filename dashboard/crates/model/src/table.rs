//! **Tables**: a name, and columns with a type and a unit. Who fills a
//! table announces it ([`crate::event::Hello`], or a source of a build's
//! own), so the dashboard stores and shows a table it never heard of.

use serde::{Deserialize, Serialize};

/// A table: `name` in SQL, what a row of it is, its columns after the
/// [`common`] ones.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Table {
    pub name: String,
    #[serde(default)]
    pub about: String,
    pub columns: Vec<Column>,
}

/// A column. Every column but the common ones may hold no value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    /// How a number or a word is read: `bps`, `%`, `us`, `ms`, `bytes`,
    /// `slot`, `atoms`, `mint`, `venue`, `address`, `signature`, `code`,
    /// `id`; empty for none. It goes with
    /// the column through a query (the field's metadata `unit`), and a unit
    /// no visual knows is shown as none.
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub about: String,
}

/// The types a column may be of.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Text,
    U64,
    I64,
    F64,
    Bool,
    /// Microseconds since 1970, UTC.
    Time,
    /// A type a newer router knows: kept as its JSON text.
    #[serde(other)]
    Other,
}

/// **The columns every table has**, before its own: when the event was made
/// (by the router's clock), which router, which run of it, and the event's
/// number in the run. An event is one (router, run, event).
pub fn common() -> Vec<Column> {
    let column = |name: &str, kind, about: &str| Column {
        name: name.to_string(),
        kind,
        unit: String::new(),
        about: about.to_string(),
    };
    vec![
        column(
            "at",
            Kind::Time,
            "When the event was made, by the router's clock.",
        ),
        column(
            "router",
            Kind::Text,
            "The router, by the name the dashboard was given for it.",
        ),
        column(
            "run",
            Kind::Text,
            "The run of the router: another at each start.",
        ),
        column("event", Kind::U64, "The event's number in its run."),
    ]
}

/// **The public tables**, from `tables.json`: the ones the public router
/// announces, or will, and the dashboard's own (`losses`).
pub fn public() -> Vec<Table> {
    serde_json::from_str(include_str!("../tables.json"))
        .unwrap_or_else(|e| unreachable!("tables.json is part of the crate: {e}"))
}

impl Table {
    /// Whether the table and its columns may be named in SQL as they are:
    /// lower case words of 64 letters at most, no column twice, none of the
    /// common ones.
    pub fn check(&self) -> Result<(), String> {
        let word = |s: &str| {
            s.len() <= 64
                && s.starts_with(|c: char| c.is_ascii_lowercase())
                && s.chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_')
        };
        if !word(&self.name) {
            return Err(format!("`{}` is not a table's name", self.name));
        }
        let mut seen: Vec<String> = common().into_iter().map(|c| c.name).collect();
        for c in &self.columns {
            if !word(&c.name) {
                return Err(format!("`{}.{}` is not a column's name", self.name, c.name));
            }
            if seen.contains(&c.name) {
                return Err(format!("`{}.{}` is there twice", self.name, c.name));
            }
            seen.push(c.name.clone());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_public_tables_read_and_each_is_there_once() {
        let tables = public();
        let mut names: Vec<&str> = tables.iter().map(|t| t.name.as_str()).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), tables.len());
        for t in &tables {
            t.check().expect("a table that can be asked");
            assert!(
                t.columns.iter().all(|c| c.kind != Kind::Other),
                "{}",
                t.name
            );
        }
    }

    #[test]
    fn a_name_sql_would_not_take_is_refused() {
        let table = |name: &str, column: &str| Table {
            name: name.into(),
            about: String::new(),
            columns: vec![Column {
                name: column.into(),
                kind: Kind::Text,
                unit: String::new(),
                about: String::new(),
            }],
        };
        assert!(table("t", "a").check().is_ok());
        assert!(table("T", "a").check().is_err());
        assert!(table("t; drop", "a").check().is_err());
        assert!(table("t", "at").check().is_err(), "a common one");
    }

    #[test]
    fn a_type_of_a_newer_router_reads() {
        let c: Column = serde_json::from_str(r#"{"name":"x","type":"decimal"}"#).expect("reads");
        assert_eq!(c.kind, Kind::Other);
    }
}
