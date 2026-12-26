//! **The dashboard's contract, as types**: what the crates say to one
//! another, and nothing of how any of them does its part. `CONTRACT.md` at
//! the top of the workspace is the same contract in words.
//!
//! - [`table`]: a table, its columns, the ones every table has, and the
//!   public tables ([`table::public`], the file `tables.json`);
//! - [`event`]: the lines a router streams;
//! - [`board`]: a board's file;
//! - [`code`]: the router's codes in words, the file `codes.json`;
//! - [`query`]: what the browser asks the server, and how.
//!
//! No I/O, no clock, no DOM: it builds for the server and for the browser.

pub mod board;
pub mod code;
pub mod event;
pub mod query;
pub mod table;

/// A row, or the options of a panel: names and JSON values.
pub type Map = serde_json::Map<String, serde_json::Value>;
