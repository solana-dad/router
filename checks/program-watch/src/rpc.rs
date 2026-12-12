//! **A node, through `curl`**: the two reads the watch makes, one a
//! second at most. A runner calls the watch once an hour; an HTTP client
//! among the repository's dependencies is not worth it.

use std::cell::Cell;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use dad_venue::Address;
use serde_json::{json, Value};

use crate::Chain;

/// The least time between two requests to a node: a public node answers
/// one a second.
pub const PAUSE: Duration = Duration::from_millis(1_100);

/// The most accounts one request asks of a node.
pub const ACCOUNTS_A_REQUEST: usize = 100;

/// **A node**, by its URL, which may carry a key: it is handed to `curl`
/// on its standard input, never as an argument.
pub struct Node {
    url: String,
    asked: Cell<Option<Instant>>,
}

impl Node {
    pub fn new(url: String) -> Node {
        Node {
            url,
            asked: Cell::new(None),
        }
    }

    /// One JSON-RPC call: its `result`, after [`PAUSE`] since the last.
    pub fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        if let Some(wait) = self
            .asked
            .get()
            .and_then(|asked| PAUSE.checked_sub(asked.elapsed()))
        {
            std::thread::sleep(wait);
        }
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let answer = self.ask(&body.to_string());
        self.asked.set(Some(Instant::now()));
        let answer: Value =
            serde_json::from_slice(&answer?).map_err(|e| format!("{method}: not JSON: {e}"))?;
        if let Some(error) = answer.get("error") {
            return Err(format!("{method}: {error}"));
        }
        answer
            .get("result")
            .cloned()
            .ok_or_else(|| format!("{method}: no result"))
    }

    fn ask(&self, body: &str) -> Result<Vec<u8>, String> {
        let quoted = |text: &str| text.replace('\\', "\\\\").replace('"', "\\\"");
        let mut child = Command::new("curl")
            .args([
                "--silent",
                "--show-error",
                "--max-time",
                "120",
                "--config",
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("curl: {e}"))?;
        let config = format!(
            "url = \"{}\"\nheader = \"Content-Type: application/json\"\ndata = \"{}\"\n",
            quoted(&self.url),
            quoted(body)
        );
        child
            .stdin
            .take()
            .ok_or("curl: no standard input")?
            .write_all(config.as_bytes())
            .map_err(|e| format!("curl: {e}"))?;
        let output = child.wait_with_output().map_err(|e| format!("curl: {e}"))?;
        if !output.status.success() {
            // Its words, which name no URL: curl says the host it could
            // not reach at most.
            return Err(format!(
                "curl: status {}",
                output.status.code().unwrap_or(-1)
            ));
        }
        Ok(output.stdout)
    }
}

/// **An account's bytes as a node gives them**: `null`, or `data` as
/// base64 text and its word.
fn data_of(value: &Value) -> Result<Option<Vec<u8>>, String> {
    if value.is_null() {
        return Ok(None);
    }
    let text = value["data"][0]
        .as_str()
        .ok_or("an account with no data in base64")?;
    unbase64(text)
        .map(Some)
        .ok_or_else(|| "data that is not base64".to_string())
}

impl Chain for Node {
    fn heads(&self, keys: &[Address], len: usize) -> Result<Vec<Option<Vec<u8>>>, String> {
        let mut out = Vec::with_capacity(keys.len());
        for chunk in keys.chunks(ACCOUNTS_A_REQUEST) {
            let keys: Vec<String> = chunk.iter().map(Address::to_string).collect();
            let result = self.call(
                "getMultipleAccounts",
                json!([keys, {"encoding": "base64", "dataSlice": {"offset": 0, "length": len}}]),
            )?;
            let values = result["value"]
                .as_array()
                .ok_or("getMultipleAccounts: no value")?;
            if values.len() != chunk.len() {
                return Err("getMultipleAccounts: another number of accounts".to_string());
            }
            for value in values {
                out.push(data_of(value)?);
            }
        }
        Ok(out)
    }

    fn whole(&self, key: &Address) -> Result<Option<Vec<u8>>, String> {
        whole_through(&|method, params| self.call(method, params), key)
    }
}

/// The most bytes of an account asked for in one request, where a node
/// does not answer for the account whole.
pub const PART: usize = 1 << 20;

/// **The whole of account `key`, asked through `call`.** A node that caps
/// the length of an answer (rpc.solana.dad refuses one past a few MiB, and
/// a program's data account is up to 10 MiB) is asked again in parts of
/// [`PART`] bytes (`dataSlice`), until the length it states for the
/// account is read. Each part is another slot, and a program can be
/// deployed again between two: a deploy writes its slot in the header, so
/// the header is read once more after the last part, and the bytes are
/// one deploy's only where it, and the length every answer stated, did not
/// change. Where the parts do not read either, the node's refusal of the
/// whole is said with why.
pub fn whole_through(
    call: &dyn Fn(&str, Value) -> Result<Value, String>,
    key: &Address,
) -> Result<Option<Vec<u8>>, String> {
    let refused = match call(
        "getAccountInfo",
        json!([key.to_string(), {"encoding": "base64"}]),
    ) {
        Ok(result) => return data_of(&result["value"]),
        Err(refused) => refused,
    };
    in_parts(call, key).map_err(|parts| format!("{refused}; in parts: {parts}"))
}

/// Account `key` read in parts of [`PART`] bytes, its header read again
/// after the last.
fn in_parts(
    call: &dyn Fn(&str, Value) -> Result<Value, String>,
    key: &Address,
) -> Result<Option<Vec<u8>>, String> {
    let part = |offset: usize, length: usize| -> Result<Option<(usize, Vec<u8>)>, String> {
        let result = call(
            "getMultipleAccounts",
            json!([[key.to_string()], {
                "encoding": "base64",
                "dataSlice": {"offset": offset, "length": length},
            }]),
        )?;
        let value = &result["value"][0];
        let Some(data) = data_of(value)? else {
            return Ok(None);
        };
        let space = value["space"]
            .as_u64()
            .and_then(|space| usize::try_from(space).ok())
            .ok_or("getMultipleAccounts: no space")?;
        if data.len() != length.min(space.saturating_sub(offset)) {
            return Err("a part of another length than was asked".to_string());
        }
        Ok(Some((space, data)))
    };
    let Some((space, mut data)) = part(0, PART)? else {
        return Ok(None);
    };
    while data.len() < space {
        match part(data.len(), PART)? {
            Some((stated, more)) if stated == space && !more.is_empty() => {
                data.extend_from_slice(&more)
            }
            _ => return Err("the account changed between two parts".to_string()),
        }
    }
    let header = data.len().min(dad_verify::image::PROGRAM_DATA_HEADER);
    match part(0, header)? {
        Some((stated, head)) if stated == space && head == data[..header] => Ok(Some(data)),
        _ => Err("the program was deployed again between two parts".to_string()),
    }
}

/// Base64 with the standard alphabet and its padding, read; `None` for
/// text that is not it.
pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    let digit = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3);
    let groups = bytes.len() / 4;
    for (i, group) in bytes.chunks(4).enumerate() {
        let pad = group.iter().rev().take_while(|c| **c == b'=').count();
        if pad > 2 || (pad > 0 && i + 1 != groups) {
            return None;
        }
        let mut word = 0u32;
        for c in &group[..4 - pad] {
            word = word << 6 | digit(*c)?;
        }
        word <<= 6 * pad as u32;
        let three = word.to_be_bytes();
        // What the padding stands for must be zero bits.
        if three[4 - pad..].iter().any(|b| *b != 0) {
            return None;
        }
        out.extend_from_slice(&three[1..4 - pad]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Base64 is read back, each padding, and what is not base64 is not.
    #[test]
    fn base64_is_read_and_what_is_not_is_refused() {
        for (plain, text) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(unbase64(text), Some(plain.as_bytes().to_vec()), "{text}");
        }
        assert_eq!(unbase64("+//+"), Some(vec![0xfb, 0xff, 0xfe]));
        for bad in ["Zg=", "Zg==Zg==", "Z===", "Zh==", "Zm9*", "Zm8"] {
            assert_eq!(unbase64(bad), None, "{bad}");
        }
    }

    /// **A made-up node that caps an answer at `cap` bytes**, as
    /// rpc.solana.dad does: `getAccountInfo` past it is refused (-32054),
    /// `getMultipleAccounts` answers the slice asked of `account`. The
    /// header is written again (another deploy) after `deploy_after`
    /// answers, where given.
    fn capped(
        account: Vec<u8>,
        cap: usize,
        deploy_after: Option<usize>,
    ) -> impl Fn(&str, Value) -> Result<Value, String> {
        let account = std::cell::RefCell::new(account);
        let answers = Cell::new(0usize);
        move |method: &str, params: Value| {
            answers.set(answers.get() + 1);
            if deploy_after == Some(answers.get()) {
                account.borrow_mut()[4] ^= 1;
            }
            let account = account.borrow();
            let base64 = |bytes: &[u8]| {
                const ALPHABET: &[u8] =
                    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
                let mut out = String::new();
                for group in bytes.chunks(3) {
                    let mut three = [0u8; 3];
                    three[..group.len()].copy_from_slice(group);
                    let word = u32::from_be_bytes([0, three[0], three[1], three[2]]);
                    for i in 0..4 {
                        if i <= group.len() {
                            out.push(ALPHABET[(word >> (18 - 6 * i) & 63) as usize] as char);
                        } else {
                            out.push('=');
                        }
                    }
                }
                out
            };
            match method {
                "getAccountInfo" if account.len() > cap => Err(format!(
                    "{method}: {}",
                    json!({"code": -32_054, "message": "getAccountInfo response exceeds this endpoint's size cap"})
                )),
                "getAccountInfo" => Ok(json!({"value": {"data": [base64(&account), "base64"]}})),
                "getMultipleAccounts" => {
                    let slice = &params[1]["dataSlice"];
                    let offset = slice["offset"].as_u64().unwrap() as usize;
                    let length = slice["length"].as_u64().unwrap() as usize;
                    if length > cap {
                        return Err(format!("{method}: past the cap"));
                    }
                    let from = offset.min(account.len());
                    let to = (offset + length).min(account.len());
                    Ok(json!({"value": [{
                        "data": [base64(&account[from..to]), "base64"],
                        "space": account.len(),
                    }]}))
                }
                _ => Err(format!("{method}: not asked of this node")),
            }
        }
    }

    /// **A program's data past the node's cap is read in parts**, whole
    /// and to the byte, as two venues' 10 MiB data accounts are on a
    /// node that refuses them in one answer, where the watch read neither
    /// and ended with status 2. One read again
    /// between two parts is refused.
    #[test]
    fn a_program_past_the_nodes_cap_is_read_in_parts() {
        let key = Address::new_from_array([7; 32]);
        let account: Vec<u8> = (0..10 * PART + 4_321)
            .map(|i| (i * 31 % 251) as u8)
            .collect();
        let node = capped(account.clone(), 3 * PART, None);
        assert_eq!(whole_through(&node, &key), Ok(Some(account.clone())));
        // Under the cap it is the one answer.
        let small = account[..5_000].to_vec();
        assert_eq!(
            whole_through(&capped(small.clone(), 3 * PART, None), &key),
            Ok(Some(small))
        );
        // Deployed again while the parts are read: no bytes are taken.
        let moved = capped(account, 3 * PART, Some(5));
        let refused = whole_through(&moved, &key).unwrap_err();
        assert!(refused.contains("-32054"), "{refused}");
        assert!(refused.contains("in parts"), "{refused}");
    }

    /// A node's account is its bytes, or nothing for `null`.
    #[test]
    fn a_nodes_account_is_its_bytes_or_nothing() {
        assert_eq!(data_of(&Value::Null), Ok(None));
        let account = json!({"data": ["Zm9v", "base64"], "lamports": 1});
        assert_eq!(data_of(&account), Ok(Some(b"foo".to_vec())));
        assert!(data_of(&json!({"data": "x"})).is_err());
    }
}
