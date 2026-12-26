//! **A board's file** (`<name>.board.json`): the panels, where each stands,
//! and what it asks and how it is drawn. A board holds no address, no key
//! and no result, so it may be copied and shared as it is.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Map;

/// The format this crate reads and writes.
pub const FORMAT: u32 = 1;

/// The grid's columns. A row of it is 40 px high.
pub const COLUMNS: u32 = 12;

/// The rows a board has at most.
pub const ROWS: u32 = 10_000;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Board {
    pub format: u32,
    pub title: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub about: String,
    /// The stretch of time it opens on.
    #[serde(default)]
    pub range: Range,
    /// How often a panel's query runs again while the board is live, where
    /// its tables have something new.
    #[serde(default = "second")]
    pub every_ms: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<Variable>,
    pub panels: Vec<Panel>,
}

fn second() -> u32 {
    1_000
}

/// The stretch of time a board shows: `$from` and `$to` of its queries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Range {
    /// The last so many milliseconds, up to now: live.
    Last { last_ms: u64 },
    /// From one moment to another, Unix milliseconds: still.
    Between { from_ms: i64, to_ms: i64 },
}

impl Default for Range {
    fn default() -> Range {
        Range::Last {
            last_ms: 15 * 60 * 1_000,
        }
    }
}

/// A choice at the top of the board, `$<name>` in its queries: a value of
/// the first column of `query`, or one of `choices`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Variable {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub query: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<Value>,
    /// What it is until the user chooses.
    #[serde(default)]
    pub value: Value,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Panel {
    /// One of its own in the board: what the editor and a link name it by.
    pub id: String,
    #[serde(default)]
    pub title: String,
    pub place: Place,
    /// SQL over the tables, with `$from`, `$to`, `$step` and the variables.
    pub query: String,
    /// What it says where there is no row, and why that may be.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub empty: String,
    /// The most rows it draws, where it is not what every query has
    /// (100,000): past them it is cut, and says so.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rows: Option<u32>,
    /// The visual that draws it, by name. A build that has no such visual
    /// says so in the panel, and keeps the panel as it is.
    pub visual: String,
    /// The units of columns the query worked out, by name: a column that
    /// comes from a table as it is keeps its own.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub units: BTreeMap<String, String>,
    /// The visual's own options: it says which it takes.
    #[serde(default, skip_serializing_if = "Map::is_empty")]
    pub options: Map,
}

/// Where a panel stands, in columns and rows from the top left. On a narrow
/// screen the panels stand one under another, by `y`, then by `x`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl Place {
    fn meets(&self, other: &Place) -> bool {
        self.x < other.x + other.w
            && other.x < self.x + self.w
            && self.y < other.y + other.h
            && other.y < self.y + self.h
    }
}

/// **Makes room**: no two panels on one another, and none with an empty
/// room above it. The panel `first`, one a person moves, has its place
/// before the others that want it.
pub fn settle(panels: &mut [Panel], first: Option<&str>) {
    for p in panels.iter_mut() {
        p.place.w = p.place.w.clamp(1, COLUMNS);
        p.place.h = p.place.h.max(1);
        p.place.x = p.place.x.min(COLUMNS - p.place.w);
    }
    let mut order: Vec<usize> = (0..panels.len()).collect();
    order.sort_by_key(|i| {
        let p = &panels[*i];
        (p.place.y, Some(p.id.as_str()) != first, p.place.x)
    });
    let mut settled: Vec<Place> = Vec::new();
    for i in order {
        let mut place = panels[i].place;
        let free = |p: &Place| !settled.iter().any(|s| s.meets(p));
        while !free(&place) {
            place.y += 1;
        }
        while place.y > 0
            && free(&Place {
                y: place.y - 1,
                ..place
            })
        {
            place.y -= 1;
        }
        settled.push(place);
        panels[i].place = place;
    }
}

impl Board {
    /// A board with nothing on it.
    pub fn empty(title: &str) -> Board {
        Board {
            format: FORMAT,
            title: title.to_string(),
            about: String::new(),
            range: Range::default(),
            every_ms: second(),
            variables: Vec::new(),
            panels: Vec::new(),
        }
    }

    /// An id no panel has.
    pub fn free_id(&self) -> String {
        let taken = |id: &String| self.panels.iter().any(|p| p.id == *id);
        let ids = (self.panels.len() + 1..).map(|n| format!("panel-{n}"));
        ids.into_iter().find(|id| !taken(id)).unwrap_or_default()
    }

    /// The board in `text`, or why it is not one, in words for who wrote it.
    pub fn read(text: &str) -> Result<Board, String> {
        let board: Board = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if board.format != FORMAT {
            return Err(format!(
                "the board is of format {}, and this dashboard reads {FORMAT}",
                board.format
            ));
        }
        let mut ids: Vec<&str> = Vec::new();
        for p in &board.panels {
            if p.id.is_empty() || ids.contains(&p.id.as_str()) {
                return Err(format!("panel `{}`: its id is empty or another's", p.id));
            }
            ids.push(&p.id);
            let Place { x, y, w, h } = p.place;
            if w == 0 || h == 0 || x.saturating_add(w) > COLUMNS || y.saturating_add(h) > ROWS {
                return Err(format!(
                    "panel `{}`: it does not fit the {COLUMNS} columns and {ROWS} rows",
                    p.id
                ));
            }
        }
        Ok(board)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LEAST: &str = r#"{"format":1,"title":"T","panels":[
        {"id":"a","place":{"x":0,"y":0,"w":12,"h":4},"query":"select 1","visual":"table"}]}"#;

    #[test]
    fn the_least_a_board_says_reads_and_comes_back_the_same() {
        let board = Board::read(LEAST).expect("reads");
        assert_eq!((board.range, board.every_ms), (Range::default(), 1_000));
        let text = serde_json::to_string(&board).expect("writes");
        assert_eq!(Board::read(&text), Ok(board));
    }

    #[test]
    fn a_panel_moved_takes_its_place_and_the_others_make_room() {
        let board = Board::read(LEAST).expect("reads");
        let panel = |id: &str, x, y, w, h| {
            let mut p = board.panels[0].clone();
            (p.id, p.place) = (id.to_string(), Place { x, y, w, h });
            p
        };
        // `c` was put over `a`, and `b` is left with nothing above it.
        let mut panels = vec![
            panel("a", 0, 0, 6, 4),
            panel("b", 6, 9, 9, 2),
            panel("c", 0, 0, 6, 3),
        ];
        settle(&mut panels, Some("c"));
        let places: Vec<(u32, u32, u32)> = panels
            .iter()
            .map(|p| (p.place.x, p.place.y, p.place.w))
            .collect();
        assert_eq!(places, [(0, 3, 6), (3, 7, 9), (0, 0, 6)]);
        let settled = panels.clone();
        settle(&mut panels, None);
        assert_eq!(panels, settled, "settled stays");
    }

    #[test]
    fn a_board_that_cannot_be_drawn_says_why() {
        let wrong = |from: &str, to: &str| Board::read(&LEAST.replace(from, to)).unwrap_err();
        assert!(wrong("\"format\":1", "\"format\":2").contains("format 2"));
        assert!(wrong("\"x\":0", "\"x\":1").contains("12 columns"));
        assert!(wrong("\"id\":\"a\"", "\"id\":\"\"").contains("id"));
    }
}
