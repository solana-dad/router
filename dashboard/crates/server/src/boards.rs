//! The boards: a build's own, and those people save, each a file
//! `<data>/boards/<name>.board.json`. A saved one stands before the build's
//! of the same name, which comes back when it is deleted.

use std::fs;
use std::path::PathBuf;

use dash_model::board::Board;
use serde::Serialize;

/// A board of the build: the name its address has, and its file's text.
#[derive(Debug, Clone, Copy)]
pub struct NamedBoard {
    pub name: &'static str,
    pub text: &'static str,
}

/// The public boards, in the order the page lists them.
pub(crate) fn public() -> Vec<NamedBoard> {
    let board = |name, text| NamedBoard { name, text };
    vec![
        board(
            "monitoring",
            include_str!("../boards/monitoring.board.json"),
        ),
        board("quotes", include_str!("../boards/quotes.board.json")),
        board("venues", include_str!("../boards/venues.board.json")),
        board("trades", include_str!("../boards/trades.board.json")),
        board("pools", include_str!("../boards/pools.board.json")),
        board("memory", include_str!("../boards/memory.board.json")),
    ]
}

const ENDS: &str = ".board.json";

/// The most boards that are saved: with the most a request may send, what
/// they take of the disk.
const SAVED: usize = 200;

/// A board, as the list names it.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Listed {
    pub name: String,
    pub title: String,
    pub about: String,
    /// It is a file, which a person may change and delete.
    pub saved: bool,
    /// The build has one of this name.
    pub built_in: bool,
    /// Why its file does not read, or empty.
    pub why: String,
}

pub(crate) struct Boards {
    built_in: Vec<(String, Board)>,
    /// Where the saved ones are; none where the dashboard keeps no file.
    folder: Option<PathBuf>,
}

/// Whether `name` may be a file and an address as it is.
fn is_name(name: &str) -> bool {
    let word = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-';
    (1..=64).contains(&name.len()) && name.bytes().all(word) && !name.starts_with('-')
}

impl Boards {
    /// The build's boards read; the first that does not read, and why.
    pub fn new(built_in: &[NamedBoard], folder: Option<PathBuf>) -> Result<Boards, String> {
        let one = |b: &NamedBoard| match Board::read(b.text) {
            Ok(board) => Ok((b.name.to_string(), board)),
            Err(why) => Err(format!("the board `{}`: {why}", b.name)),
        };
        Ok(Boards {
            built_in: built_in.iter().map(one).collect::<Result<_, _>>()?,
            folder,
        })
    }

    /// The saved board `name`, if there is a file of it.
    fn saved(&self, name: &str) -> Option<Result<Board, String>> {
        let file = self.folder.as_ref()?.join(format!("{name}{ENDS}"));
        match fs::read_to_string(file) {
            Ok(text) => Some(Board::read(&text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => Some(Err(e.to_string())),
        }
    }

    /// Every board: the build's in their order, then the others by name.
    pub fn list(&self) -> Vec<Listed> {
        let files = self.folder.as_ref().and_then(|f| fs::read_dir(f).ok());
        let files = files.into_iter().flatten().flatten();
        let names = files.filter_map(|f| Some(f.file_name().to_str()?.strip_suffix(ENDS)?.into()));
        let built_in = |name: &str| self.built_in.iter().find(|(n, _)| n == name);
        let mut names: Vec<String> = names
            .filter(|n: &String| is_name(n) && built_in(n).is_none())
            .collect();
        names.sort_unstable();
        let all = self.built_in.iter().map(|(n, _)| n.clone()).chain(names);
        all.filter_map(|name| {
            let (own, saved) = (built_in(&name), self.saved(&name));
            let (is_saved, is_own) = (saved.is_some(), own.is_some());
            let (title, about, why) = match saved.or_else(|| Some(Ok(own?.1.clone())))? {
                Ok(board) => (board.title, board.about, String::new()),
                Err(why) => (name.clone(), String::new(), why),
            };
            Some(Listed {
                name,
                title,
                about,
                saved: is_saved,
                built_in: is_own,
                why,
            })
        })
        .collect()
    }

    /// The board `name`: none where there is none, or why it does not read.
    pub fn get(&self, name: &str) -> Option<Result<Board, String>> {
        if !is_name(name) {
            return None;
        }
        self.saved(name).or_else(|| {
            let own = self.built_in.iter().find(|(n, _)| n == name)?;
            Some(Ok(own.1.clone()))
        })
    }

    /// The file of the board `name`, or why there cannot be one.
    fn file(&self, name: &str) -> Result<PathBuf, String> {
        if !is_name(name) {
            return Err(format!(
                "`{name}` is not a board's name: small letters, digits and dashes, 64 at most"
            ));
        }
        let folder = self.folder.as_ref().ok_or(
            "this dashboard keeps no file (--data none): download the board instead of saving it",
        )?;
        Ok(folder.join(format!("{name}{ENDS}")))
    }

    /// Saves the board in `text`, as it is: whole, or not at all.
    pub fn save(&self, name: &str, text: &str) -> Result<(), String> {
        Board::read(text)?;
        let file = self.file(name)?;
        let said = |e: std::io::Error| format!("{}: {e}", file.display());
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder).map_err(said)?;
            if !file.exists() && fs::read_dir(folder).map_err(said)?.count() >= SAVED {
                return Err(format!(
                    "{SAVED} boards are saved, the most there may be: delete one"
                ));
            }
        }
        let beside = file.with_extension("writing");
        fs::write(&beside, text).map_err(said)?;
        fs::rename(&beside, &file).map_err(said)
    }

    /// Deletes the saved board `name`, if there is one.
    pub fn delete(&self, name: &str) -> Result<(), String> {
        let file = self.file(name)?;
        match fs::remove_file(&file) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                Err(format!("{}: {e}", file.display()))
            }
            _ => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_saved_board_stands_before_the_builds_until_it_is_deleted() {
        let folder = std::env::temp_dir().join(format!("dash-boards-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let one = &public()[1..2];
        let boards = Boards::new(one, Some(folder.clone())).expect("reads");
        let mine = r#"{"format":1,"title":"Mine","panels":[],"later":1}"#;
        boards.save("quotes", mine).expect("saved");
        boards.save("a-board", mine).expect("saved");
        let titles = |b: &Boards| -> Vec<(String, String, bool)> {
            let one = |l: Listed| (l.name, l.title, l.saved);
            b.list().into_iter().map(one).collect()
        };
        let (quotes, own) = ("quotes".to_string(), "a-board".to_string());
        assert_eq!(
            titles(&boards),
            [
                (quotes.clone(), "Mine".to_string(), true),
                (own.clone(), "Mine".to_string(), true)
            ]
        );
        assert_eq!(
            boards.get("quotes").expect("it").expect("reads").title,
            "Mine"
        );
        boards.delete("quotes").expect("deleted");
        boards.delete("quotes").expect("gone already");
        assert_ne!(
            boards
                .get("quotes")
                .expect("the build's")
                .expect("reads")
                .title,
            "Mine"
        );

        for name in ["", "../quotes", "A", "a b", "a/b"] {
            assert!(boards.save(name, mine).is_err(), "{name}");
            assert!(boards.get(name).is_none(), "{name}");
        }
        assert!(boards.save("a", "{}").is_err(), "no board");
        fs::write(folder.join("broken.board.json"), "{").expect("written");
        let broken = boards.list().into_iter().find(|l| l.name == "broken");
        assert!(!broken.expect("listed").why.is_empty());
        let none = Boards::new(one, None).expect("reads");
        assert!(none.save("a", mine).unwrap_err().contains("download"));
        let _ = fs::remove_dir_all(&folder);
    }

    #[tokio::test]
    async fn every_query_of_the_builds_boards_is_answered() {
        let store = dash_store::Store::open(Default::default()).expect("a store");
        for (name, board) in Boards::new(&public(), None).expect("read").built_in {
            let variables = board.variables.iter();
            let values = variables.map(|v| (v.name.clone(), v.value.clone()));
            let variables: std::collections::BTreeMap<_, _> = values.collect();
            let panels = board.panels.iter().map(|p| (&p.id, &p.query));
            let choices = board.variables.iter().map(|v| (&v.name, &v.query));
            for (id, sql) in panels.chain(choices).filter(|(_, sql)| !sql.is_empty()) {
                let ask = dash_model::query::Ask {
                    sql: sql.clone(),
                    range: board.range,
                    points: 300,
                    variables: variables.clone(),
                    rows: 1,
                };
                let answer = store.query(&ask).await;
                assert!(answer.is_ok(), "{name}, {id}: {:?}", answer.err());
            }
        }
    }
}
