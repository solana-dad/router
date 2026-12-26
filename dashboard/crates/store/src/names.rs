//! **The tokens' names**, as a source: each mint the other tables name is
//! looked up once on the chain, and is a row of `tokens`.
//!
//! A name is where its maker put it: in the mint itself (Token-2022), or in
//! the account the metadata program derives from it. Whoever makes a token
//! writes its name, so a name is something to read and never to trust: the
//! address is the token.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use base64::Engine as _;
use curve25519_dalek::edwards::CompressedEdwardsY;
use dash_model::board::Range;
use dash_model::event::Event;
use dash_model::query::Ask;
use datafusion::arrow::array::AsArray;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::{now, Source, Store};

/// Between two looks for mints with no name yet.
const LOOKS: Duration = Duration::from_secs(5);

/// After a node that did not answer.
const RESTS: Duration = Duration::from_secs(60);

/// The most mints asked at once: a node reads 100 accounts in a call, and
/// each mint is two.
const ASKED: usize = 50;

/// The columns of mints read by one query: a router announces as many as it
/// likes, and a query is as deep as it joins.
const JOINED: usize = 50;

const METADATA: &str = "metaqbxxUerdq28cj1RbAWkYQm3ybzjb6a8bt518x1s";
const TOKEN_2022: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";

/// **The names' source**: any node's JSON-RPC address.
pub struct Names {
    pub url: String,
}

impl Source for Names {
    fn run(self: Box<Self>, store: Store) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            let run = now().to_string();
            let mut n = 0;
            loop {
                let mints = unnamed(&store).await;
                let rests = match mints.is_empty() {
                    true => LOOKS,
                    false => match self.read(&mints).await {
                        Ok(rows) => {
                            n += 1;
                            let rows = [("tokens".to_string(), rows)].into();
                            store.put("dashboard", &run, &Event { n, at: now(), rows });
                            LOOKS
                        }
                        Err(why) => {
                            eprintln!("the tokens' names are not read: {why}");
                            RESTS
                        }
                    },
                };
                tokio::time::sleep(rests).await;
            }
        })
    }
}

/// The mints of the last hour's rows that `tokens` does not have.
async fn unnamed(store: &Store) -> Vec<String> {
    let mut named = Vec::new();
    for table in store.tables().iter().filter(|t| t.name != "tokens") {
        for c in table.columns.iter().filter(|c| c.unit == "mint") {
            named.push(format!(
                "select \"{}\" as mint from \"{}\" where at between $from and $to",
                c.name, table.name
            ));
        }
    }
    let mut mints = Vec::new();
    for named in named.chunks(JOINED) {
        let ask = Ask {
            sql: format!(
                "select distinct t.mint from ({}) t left anti join tokens on t.mint = \
                 tokens.mint where t.mint is not null",
                named.join(" union all ")
            ),
            range: Range::Last { last_ms: 3_600_000 },
            points: 1,
            variables: Default::default(),
            rows: ASKED as u32,
        };
        let Ok(answer) = store.query(&ask).await else {
            continue;
        };
        for batch in &answer.batches {
            let words = batch.column(0).as_string_opt::<i32>();
            let words = words.into_iter().flat_map(|m| m.iter().flatten());
            mints.extend(words.map(str::to_string));
        }
        if mints.len() >= ASKED {
            break;
        }
    }
    mints.sort_unstable();
    mints.dedup();
    mints.truncate(ASKED);
    mints
}

impl Names {
    /// A row for each of `mints`: with no name, where the chain has none.
    async fn read(&self, mints: &[String]) -> Result<Vec<dash_model::Map>, String> {
        let keys = |m: &String| [m.clone(), metadata(m).unwrap_or_else(|| m.clone())];
        let keys: Vec<String> = mints.iter().flat_map(keys).collect();
        let ask = json!({
            "jsonrpc": "2.0", "id": 1, "method": "getMultipleAccounts",
            "params": [keys, {"encoding": "base64"}]
        });
        // The address may hold a key: it is in no error.
        let why = |e: reqwest::Error| e.without_url().to_string();
        let answer = reqwest::Client::new()
            .post(&self.url)
            .header("content-type", "application/json")
            .timeout(Duration::from_secs(10))
            .body(ask.to_string())
            .send()
            .await
            .map_err(why)?;
        let status = answer.status();
        let text = answer.text().await.map_err(why)?;
        let answer: Value = serde_json::from_str(&text).map_err(|_| format!("it says {status}"))?;
        let accounts = answer["result"]["value"].as_array();
        let accounts = accounts
            .filter(|a| a.len() == keys.len())
            .ok_or_else(|| format!("it says {status}: {}", answer["error"]["message"]))?;
        let row = |(mint, pair): (&String, &[Value])| {
            let (own, beside) = (data(&pair[0]), data(&pair[1]));
            // Where every mint has them, of the first token program too.
            let decimals = own.as_ref().and_then(|d| d.get(44).copied());
            let in_mint = own.filter(|_| pair[0]["owner"] == TOKEN_2022);
            let named = in_mint.and_then(|d| in_a_mint(&d));
            let (name, symbol) = named
                .or_else(|| beside.and_then(|d| words(&d, 1 + 32 + 32)))
                .unwrap_or_default();
            let mut row = dash_model::Map::new();
            row.insert("mint".to_string(), mint.as_str().into());
            if let Some(decimals) = decimals {
                row.insert("decimals".to_string(), decimals.into());
            }
            for (column, word) in [("name", name), ("symbol", symbol)] {
                if !word.is_empty() {
                    row.insert(column.to_string(), word.into());
                }
            }
            row
        };
        Ok(mints.iter().zip(accounts.chunks(2)).map(row).collect())
    }
}

fn data(account: &Value) -> Option<Vec<u8>> {
    let text = account["data"][0].as_str()?;
    base64::prelude::BASE64_STANDARD.decode(text).ok()
}

/// The account the metadata program keeps a mint's name in: the first
/// address its seeds give that is no public key.
fn metadata(mint: &str) -> Option<String> {
    let bytes = |s: &str| bs58::decode(s).into_vec().ok().filter(|b| b.len() == 32);
    let (program, mint) = (bytes(METADATA)?, bytes(mint)?);
    (0..=u8::MAX).rev().find_map(|bump| {
        let mut hash = Sha256::new();
        for part in [b"metadata".as_slice(), &program, &mint, &[bump], &program] {
            hash.update(part);
        }
        hash.update(b"ProgramDerivedAddress");
        let address: [u8; 32] = hash.finalize().into();
        let key = CompressedEdwardsY(address).decompress().is_some();
        (!key).then(|| bs58::encode(address).into_string())
    })
}

/// The name in a Token-2022 mint: the metadata among its extensions.
fn in_a_mint(data: &[u8]) -> Option<(String, String)> {
    let number = |at: usize| Some(u16::from_le_bytes([*data.get(at)?, *data.get(at + 1)?]));
    // A mint's own fields are padded to an account's, and a byte says it
    // is a mint.
    let mut at = 166;
    loop {
        let (kind, long) = (number(at)?, usize::from(number(at + 2)?));
        match kind {
            0 => return None,
            19 => return words(data.get(at + 4..at + 4 + long)?, 32 + 32),
            _ => at += 4 + long,
        }
    }
}

/// Two words from `at`, each after its length: the name and the symbol.
fn words(data: &[u8], at: usize) -> Option<(String, String)> {
    let word = |at: usize| {
        let long = data.get(at..at + 4)?.try_into().ok()?;
        let ends = (at + 4).checked_add(u32::from_le_bytes(long) as usize)?;
        Some((clean(data.get(at + 4..ends)?), ends))
    };
    let (name, next) = word(at)?;
    Some((name, word(next)?.0))
}

/// A word of a stranger's, made fit to be read: no letter that is not
/// seen, or that turns the text around it, and no more than 32.
fn clean(bytes: &[u8]) -> String {
    let unseen = |c: &char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}')
            || matches!(c, '\u{2060}'..='\u{206f}' | '\u{feff}')
    };
    let text = String::from_utf8_lossy(bytes);
    let seen: String = text.chars().filter(|c| !unseen(c)).take(32).collect();
    seen.trim().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_where_its_program_puts_it() {
        let usdc = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";
        let at = metadata(usdc).expect("an address");
        assert_eq!(at, "5x38Kp4hvdomTCnCrAny4UtMUt5rQBdB6px2K1Ui45Wq");
        assert_eq!(metadata("no address"), None);
    }

    #[test]
    fn a_name_reads_from_a_mint_and_from_beside_it() {
        let word = |s: &str| [&(s.len() as u32).to_le_bytes(), s.as_bytes()].concat();
        let said = [word("A name\0\0"), word("\u{202e}SYM\0")].concat();
        let beside = [vec![4; 65], said.clone()].concat();
        let read = Some(("A name".to_string(), "SYM".to_string()));
        assert_eq!(words(&beside, 65), read);

        let value = [vec![7; 64], said].concat();
        let long = (value.len() as u16).to_le_bytes();
        let other = [18, 0, 2, 0, 9, 9];
        let mint = [&[0; 165][..], &[1], &other, &[19, 0], &long, &value].concat();
        assert_eq!(in_a_mint(&mint), read);
        assert_eq!(in_a_mint(&mint[..mint.len() - 20]), None, "cut");
        assert_eq!(in_a_mint(&[0; 82]), None, "no extension");
    }
}
