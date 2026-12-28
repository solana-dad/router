//! **A node's answers, for the two tools** that write this folder's
//! cases and fetch their programs. The proofs themselves read no network.
//!
//! The requests go through `curl`: a tool run by hand a few times a year
//! is not worth an HTTP client among the bench's dependencies.

use std::cell::Cell;
use std::io::Write;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use solana_address::Address;

use crate::case::{sha256, Program};

/// The most accounts a node answers for in one request.
pub const ACCOUNTS_A_REQUEST: usize = 100;

/// An account as a node has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fetched {
    pub owner: Address,
    pub lamports: u64,
    pub executable: bool,
    pub data: Vec<u8>,
}

/// The least time between two requests to a node: a public node answers
/// one a second.
pub const PAUSE: Duration = Duration::from_millis(1_100);

/// How many times a request is made again where the node answers that it
/// is asked too often.
pub const ASK_AGAIN: u32 = 8;

/// Whether `error`, the error of a node's answer, says the node is asked
/// too often: the code nodes give for it, or words about a limit of
/// requests. Any other error is the answer.
pub fn asked_too_often(error: &Value) -> bool {
    let words = error["message"].as_str().unwrap_or("").to_lowercase();
    matches!(error["code"].as_i64(), Some(429 | -32_005))
        || (words.contains("limit") && words.contains("request"))
}

/// A node, by its URL.
pub struct Rpc {
    pub url: String,
    /// When the node was last asked: it is asked again no sooner than
    /// [`PAUSE`] after.
    asked: Cell<Option<Instant>>,
    /// The commitment accounts are read at.
    commitment: &'static str,
}

impl Rpc {
    /// The node at `url`, not asked yet, read at `finalized`: what a case
    /// is recorded at.
    pub fn new(url: String) -> Rpc {
        Rpc {
            url,
            asked: Cell::new(None),
            commitment: "finalized",
        }
    }

    /// The node at `url`, read at `processed`: the newest state, what a
    /// quote and a build are worked out on.
    pub fn processed(url: String) -> Rpc {
        Rpc {
            commitment: "processed",
            ..Rpc::new(url)
        }
    }

    /// One JSON-RPC request: its `result`. It waits first where the node
    /// was asked less than [`PAUSE`] ago, and asks again, after a longer
    /// wait and [`ASK_AGAIN`] times at most, where the node answers that
    /// it is asked too often: a public node counts the requests of
    /// everyone behind one address.
    pub fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        let mut asked_again = 0;
        loop {
            if let Some(wait) = self
                .asked
                .get()
                .and_then(|asked| PAUSE.checked_sub(asked.elapsed()))
            {
                std::thread::sleep(wait);
            }
            let answer = self.ask(method, &params);
            self.asked.set(Some(Instant::now()));
            let answer = answer?;
            let Some(error) = answer.get("error") else {
                return answer
                    .get("result")
                    .cloned()
                    .ok_or_else(|| format!("{method}: no result"));
            };
            if asked_again == ASK_AGAIN || !asked_too_often(error) {
                return Err(format!("{method}: {error}"));
            }
            asked_again += 1;
            std::thread::sleep(PAUSE * 3);
        }
    }

    /// One request through `curl`: the node's whole answer.
    fn ask(&self, method: &str, params: &Value) -> Result<Value, String> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        // The body on standard input: an argument would show in the
        // machine's process list, and a URL can carry a key.
        let mut child = Command::new("curl")
            .args([
                "--silent",
                "--show-error",
                "--max-time",
                "60",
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
            self.url.replace('\\', "\\\\").replace('"', "\\\""),
            body.to_string().replace('\\', "\\\\").replace('"', "\\\"")
        );
        child
            .stdin
            .take()
            .ok_or("curl: no standard input")?
            .write_all(config.as_bytes())
            .map_err(|e| format!("curl: {e}"))?;
        let output = child.wait_with_output().map_err(|e| format!("curl: {e}"))?;
        if !output.status.success() {
            return Err(format!(
                "{method}: curl: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        serde_json::from_slice(&output.stdout)
            .map_err(|e| format!("{method}: the answer is not JSON: {e}"))
    }

    /// **`keys` at one slot**: the slot, and each account or `None` for an
    /// address the chain does not have. One request, so one slot: at most
    /// [`ACCOUNTS_A_REQUEST`] addresses.
    pub fn accounts(&self, keys: &[Address]) -> Result<(u64, Vec<Option<Fetched>>), String> {
        accounts_at(
            &|method, params| self.call(method, params),
            keys,
            self.commitment,
        )
    }

    /// **The transaction `signature` names**, as `getTransaction` answers
    /// it in JSON, of either version; an error where the node does not
    /// have it.
    pub fn transaction(&self, signature: &str) -> Result<Value, String> {
        let answer = self.call(
            "getTransaction",
            json!([signature, {
                "encoding": "json",
                "maxSupportedTransactionVersion": 1,
                "commitment": "confirmed",
            }]),
        )?;
        if answer.is_null() {
            return Err(format!("{signature}: the node does not have it"));
        }
        Ok(answer)
    }

    /// **The newest blockhash**, which a transaction built now is valid
    /// with.
    pub fn blockhash(&self) -> Result<[u8; 32], String> {
        let answer = self.call("getLatestBlockhash", json!([{"commitment": "processed"}]))?;
        let text = answer["value"]["blockhash"]
            .as_str()
            .ok_or("getLatestBlockhash: no blockhash")?;
        let hash: Address = text
            .parse()
            .map_err(|_| "getLatestBlockhash: a blockhash that is not base58")?;
        Ok(hash.to_bytes())
    }
}

/// **`keys` at one slot, asked through `call`**: a node's
/// ([`Rpc::accounts`]), or a test's stand-in for one. More addresses than
/// one request answers for are refused before any request is made: two
/// requests are two slots.
pub fn accounts_through(
    call: &dyn Fn(&str, Value) -> Result<Value, String>,
    keys: &[Address],
) -> Result<(u64, Vec<Option<Fetched>>), String> {
    accounts_at(call, keys, "finalized")
}

/// [`accounts_through`] at `commitment`.
fn accounts_at(
    call: &dyn Fn(&str, Value) -> Result<Value, String>,
    keys: &[Address],
    commitment: &str,
) -> Result<(u64, Vec<Option<Fetched>>), String> {
    if keys.len() > ACCOUNTS_A_REQUEST {
        return Err(format!(
            "{} accounts: more than one request answers at one slot",
            keys.len()
        ));
    }
    let names: Vec<String> = keys.iter().map(Address::to_string).collect();
    let result = call(
        "getMultipleAccounts",
        json!([names, {"encoding": "base64", "commitment": commitment}]),
    )?;
    read_accounts(&result, keys.len())
}

/// What a node answered to `getMultipleAccounts` for `asked` addresses:
/// the slot, and one account or `None` for each, in their order.
pub fn read_accounts(result: &Value, asked: usize) -> Result<(u64, Vec<Option<Fetched>>), String> {
    let slot = result["context"]["slot"]
        .as_u64()
        .ok_or("getMultipleAccounts: no slot")?;
    let values = result["value"]
        .as_array()
        .ok_or("getMultipleAccounts: no value")?;
    if values.len() != asked {
        return Err("getMultipleAccounts: not one answer an address".into());
    }
    let accounts = values
        .iter()
        .map(|value| {
            if value.is_null() {
                return Ok(None);
            }
            let text = |field: &str| {
                value[field]
                    .as_str()
                    .ok_or_else(|| format!("getMultipleAccounts: no {field}"))
            };
            Ok(Some(Fetched {
                owner: text("owner")?
                    .parse()
                    .map_err(|_| "getMultipleAccounts: an owner that is no address")?,
                lamports: value["lamports"]
                    .as_u64()
                    .ok_or("getMultipleAccounts: no lamports")?,
                executable: value["executable"]
                    .as_bool()
                    .ok_or("getMultipleAccounts: no executable")?,
                data: unbase64(
                    value["data"][0]
                        .as_str()
                        .ok_or("getMultipleAccounts: no data")?,
                )
                .ok_or("getMultipleAccounts: data that is not base64")?,
            }))
        })
        .collect::<Result<_, String>>()?;
    Ok((slot, accounts))
}

/// The loader of the programs the runtime has built in.
pub const NATIVE_LOADER: Address =
    Address::from_str_const("NativeLoader1111111111111111111111111111111");

/// The loader of programs that are their own account.
pub const LOADER_V2: Address =
    Address::from_str_const("BPFLoader2111111111111111111111111111111111");

impl Rpc {
    /// **The program at `address`, as the chain has it now**: what a case
    /// names it by, and its executable. `None` for a program the runtime
    /// has built in, which has no executable to load; an error for one
    /// under a loader the bench does not load.
    pub fn program(&self, address: &Address) -> Result<Option<(Program, Vec<u8>)>, String> {
        program_through(
            &|method, params| self.call(method, params),
            address,
            self.commitment,
            None,
        )
    }
}

/// The ordinary ELF read, optionally held to the executable account and
/// canonical ProgramData address used by the finalized scan.
pub(crate) fn program_through(
    call: &dyn Fn(&str, Value) -> Result<Value, String>,
    address: &Address,
    commitment: &str,
    expected: Option<&Program>,
) -> Result<Option<(Program, Vec<u8>)>, String> {
    let one = |key: Address| -> Result<Option<Fetched>, String> {
        Ok(accounts_at(call, &[key], commitment)?
            .1
            .into_iter()
            .next()
            .flatten())
    };
    let account = one(*address)?.ok_or_else(|| format!("{address}: not on chain"))?;
    if let Some(expected) = expected {
        if account.owner != expected.loader
            || (expected.loader == UPGRADEABLE_LOADER
                && (account.data.get(..4) != Some(&2u32.to_le_bytes())
                    || data_account_of(&account) != expected.data_account(address)))
        {
            return Err(format!(
                "{address}: program account does not point to the anchored deployment"
            ));
        }
    }
    // An upgradeable program's account names its data account.
    let data = match data_account_of(&account) {
        Some(data_address) => Some(match one(data_address) {
            Ok(found) => {
                found
                    .ok_or_else(|| format!("{address}: its data account is not on chain"))?
                    .data
            }
            // A node that does not answer for so long an account in
            // one request: the account in slices.
            Err(whole) => sliced_through(call, &data_address)
                .map_err(|sliced| format!("{address}: {whole}; in slices: {sliced}"))?,
        }),
        None => None,
    };
    read_program(&account, data.as_deref()).map_err(|why| format!("{address}: {why}"))
}

/// The most bytes of an account asked for in one request, where a node
/// does not answer for the account whole.
pub const SLICE: usize = 262_144;

/// **A program's data account, read in slices**, for a node that caps
/// the length of an answer: [`SLICE`] bytes a request, asked through
/// `call`, until the length the node states for the account is read.
///
/// Each request is another slot, and a program can be deployed again
/// between two of them. The account says the slot of its deploy in its
/// first bytes ([`PROGRAM_DATA_HEADER`]), and a deploy writes the slot it
/// is made at: the header is read once more after the last slice, and
/// where it is what the first slice had, and every answer stated the same
/// length, the bytes between are one deploy's.
pub fn sliced_through(
    call: &dyn Fn(&str, Value) -> Result<Value, String>,
    key: &Address,
) -> Result<Vec<u8>, String> {
    let slice = |offset: usize, length: usize| -> Result<(usize, Vec<u8>), String> {
        let result = call(
            "getMultipleAccounts",
            json!([[key.to_string()], {
                "encoding": "base64",
                "commitment": "finalized",
                "dataSlice": {"offset": offset, "length": length},
            }]),
        )?;
        let space = result["value"][0]["space"]
            .as_u64()
            .and_then(|space| usize::try_from(space).ok())
            .ok_or("getMultipleAccounts: no space")?;
        let (_, accounts) = read_accounts(&result, 1)?;
        let account = accounts
            .into_iter()
            .next()
            .flatten()
            .ok_or("the account is not on chain")?;
        if account.data.len() != length.min(space.saturating_sub(offset)) {
            return Err("a slice of another length than was asked".into());
        }
        Ok((space, account.data))
    };
    let (space, mut data) = slice(0, SLICE)?;
    while data.len() < space {
        let (stated, more) = slice(data.len(), SLICE)?;
        if stated != space || more.is_empty() {
            return Err("the account changed length between two slices".into());
        }
        data.extend_from_slice(&more);
    }
    let (stated, header) = slice(0, PROGRAM_DATA_HEADER)?;
    if stated != space || data.get(..PROGRAM_DATA_HEADER) != Some(header.as_slice()) {
        return Err("the program was deployed again between two slices".into());
    }
    Ok(data)
}

/// The data account an upgradeable program's own account names. `None`
/// for any other account.
pub fn data_account_of(account: &Fetched) -> Option<Address> {
    if account.owner != UPGRADEABLE_LOADER {
        return None;
    }
    let bytes = <[u8; 32]>::try_from(account.data.get(4..36)?).ok()?;
    Some(Address::new_from_array(bytes))
}

/// **A program from its accounts**: its own, and its data account where
/// it is upgradeable. What a case names it by, and its executable; `None`
/// for a program the runtime has built in. A program under any other
/// loader is refused: the bench would not run it as the chain does.
pub fn read_program(
    account: &Fetched,
    data: Option<&[u8]>,
) -> Result<Option<(Program, Vec<u8>)>, String> {
    if !account.executable {
        return Err("not a program".into());
    }
    let (deployed_slot, image, executable) = if account.owner == UPGRADEABLE_LOADER {
        let data = data.ok_or("an upgradeable program without its data account")?;
        if data.len() < PROGRAM_DATA_HEADER {
            return Err("a data account with no program".into());
        }
        // After the tag: the slot of the deploy.
        let slot = u64::from_le_bytes(data[4..12].try_into().unwrap());
        (slot, data.len(), elf_of(&data[PROGRAM_DATA_HEADER..])?)
    } else if account.owner == LOADER_V2 {
        (0, account.data.len(), elf_of(&account.data)?)
    } else if account.owner == NATIVE_LOADER {
        return Ok(None);
    } else {
        return Err(format!(
            "a program under {}, a loader the bench does not load",
            account.owner
        ));
    };
    Ok(Some((
        Program {
            loader: account.owner,
            deployed_slot,
            image: u32::try_from(image).map_err(|_| format!("an image of {image} bytes"))?,
            len: executable.len(),
            sha256: sha256(executable),
        },
        executable.to_vec(),
    )))
}

/// Base64 with the standard alphabet and padding, read. `None` for text
/// that is not it.
pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(4) {
        return None;
    }
    let value = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => u32::from(c - b'A'),
            b'a'..=b'z' => u32::from(c - b'a') + 26,
            b'0'..=b'9' => u32::from(c - b'0') + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        })
    };
    let mut out = Vec::new();
    let chunks = bytes.len() / 4;
    for (i, chunk) in bytes.chunks(4).enumerate() {
        // Padding is at the end of the last group only.
        let padding = chunk.iter().rev().take_while(|c| **c == b'=').count();
        if padding > 2 || (padding > 0 && i + 1 != chunks) {
            return None;
        }
        let mut group = 0u32;
        for c in &chunk[..4 - padding] {
            group = group << 6 | value(*c)?;
        }
        group <<= 6 * padding as u32;
        let whole = group.to_be_bytes();
        out.extend_from_slice(&whole[1..4 - padding]);
        // The bits a padded group leaves over are zero.
        if whole[4 - padding..].iter().any(|b| *b != 0) {
            return None;
        }
    }
    Some(out)
}

/// The upgradeable loader.
pub const UPGRADEABLE_LOADER: Address =
    Address::from_str_const("BPFLoaderUpgradeab1e11111111111111111111111");

/// The bytes of a program's data account before its executable: a tag, the
/// slot of the deploy, and who may upgrade it.
pub const PROGRAM_DATA_HEADER: usize = 45;

/// **An executable, without what the loader keeps after it**: the bytes up
/// to the end of the ELF's section headers. A data account is longer than
/// its program, and what follows is zero.
pub fn elf_of(code: &[u8]) -> Result<&[u8], String> {
    if code.get(..4) != Some(b"\x7fELF") || code.len() < 0x40 {
        return Err("not an ELF".into());
    }
    let u64_at = |at: usize| u64::from_le_bytes(code[at..at + 8].try_into().unwrap());
    let u16_at = |at: usize| u64::from(u16::from_le_bytes(code[at..at + 2].try_into().unwrap()));
    let end = u64_at(0x28)
        .checked_add(u16_at(0x3a) * u16_at(0x3c))
        .and_then(|end| usize::try_from(end).ok())
        .filter(|end| *end <= code.len())
        .ok_or("an ELF whose section headers run past its bytes")?;
    if code[end..].iter().any(|b| *b != 0) {
        return Err("bytes past the ELF's section headers".into());
    }
    Ok(&code[..end])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_is_read_back() {
        for (plain, encoded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(
                unbase64(encoded),
                Some(plain.as_bytes().to_vec()),
                "{encoded}"
            );
            assert_eq!(dad_tx::wire::base64(plain.as_bytes()), encoded);
        }
        assert_eq!(unbase64("+//+"), Some(vec![0xfb, 0xff, 0xfe]));
        // Every length and every byte, there and back.
        let bytes: Vec<u8> = (0..=255u8).cycle().take(1_000).collect();
        for len in 0..bytes.len() {
            let text = dad_tx::wire::base64(&bytes[..len]);
            assert_eq!(unbase64(&text).as_deref(), Some(&bytes[..len]), "{len}");
        }
        // Not base64: a length that is no multiple of four, a character
        // of another alphabet, padding in the middle, bits left over.
        for bad in [
            "Zg=", "Zg", "Z-==", "Zg==Zg==", "Zm8=Zm9v", "=Zg=", "Zh==", "Zm9=", "====", "A===",
        ] {
            assert_eq!(unbase64(bad), None, "{bad}");
        }
    }

    /// More addresses than one request answers for are refused before
    /// any request is made: two requests are two slots. As many as one
    /// request answers for are asked in one, at one commitment. The node
    /// is a stand-in: the test starts no program and opens no socket.
    #[test]
    fn one_request_is_one_slot() {
        let asked = std::cell::RefCell::new(Vec::new());
        let node = |method: &str, params: Value| -> Result<Value, String> {
            asked.borrow_mut().push((method.to_string(), params));
            Err("nobody answers".into())
        };
        let keys: Vec<Address> = (0..=100u8)
            .map(|n| Address::new_from_array([n; 32]))
            .collect();
        assert_eq!(keys.len(), ACCOUNTS_A_REQUEST + 1);
        let refused = accounts_through(&node, &keys).unwrap_err();
        assert!(
            refused.contains("more than one request answers"),
            "{refused}"
        );
        assert!(asked.borrow().is_empty(), "a request was made");
        let refused = accounts_through(&node, &keys[..ACCOUNTS_A_REQUEST]).unwrap_err();
        assert_eq!(refused, "nobody answers");
        let asked = asked.into_inner();
        assert_eq!(asked.len(), 1, "one request");
        let (method, params) = &asked[0];
        assert_eq!(method, "getMultipleAccounts");
        assert_eq!(params[0].as_array().unwrap().len(), ACCOUNTS_A_REQUEST);
        assert_eq!(params[0][7], keys[7].to_string());
        assert_eq!(
            params[1],
            json!({"encoding": "base64", "commitment": "finalized"})
        );
        // And what the node answers is read back, one answer an address.
        let answers = |_: &str, _: Value| -> Result<Value, String> {
            Ok(json!({"context": {"slot": 9}, "value": [null, null]}))
        };
        assert_eq!(
            accounts_through(&answers, &keys[..2]),
            Ok((9, vec![None, None]))
        );
        assert!(accounts_through(&answers, &keys[..3]).is_err());
    }

    /// A node that is asked too often says so by its code or in words
    /// about a limit of requests; an answer too long, a method it does
    /// not have and an account it does not know are answers.
    #[test]
    fn a_node_asked_too_often_says_so() {
        for (error, again) in [
            (
                json!({"code": -32_052, "message": "public RPC limit: 1 request per second per IP, burst 5"}),
                true,
            ),
            (json!({"code": 429, "message": "Too Many Requests"}), true),
            (json!({"code": -32_005, "message": "busy"}), true),
            (
                json!({"code": -32_054, "message": "getMultipleAccounts response exceeds this endpoint's size cap"}),
                false,
            ),
            (
                json!({"code": -32_601, "message": "Method not found"}),
                false,
            ),
            (
                json!({"code": -32_602, "message": "limit counts the markets of a query"}),
                false,
            ),
            (json!({"code": -32_000}), false),
            (json!("no"), false),
        ] {
            assert_eq!(asked_too_often(&error), again, "{error}");
        }
    }

    /// **A long account is read in slices of one deploy.** The stand-in
    /// answers a slice as a node does, with the length of the whole
    /// account beside it. Every byte comes back in its place, whatever
    /// the length is to a slice; the header is asked again last; and an
    /// account that changed between two slices (its length, or the slot
    /// of its deploy) is refused, not stitched.
    #[test]
    fn a_long_account_is_read_in_slices_of_one_deploy() {
        let key = Address::new_from_array([7; 32]);
        let account = |len: usize, deployed: u64| -> Vec<u8> {
            let mut data: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            data[4..12].copy_from_slice(&deployed.to_le_bytes());
            data
        };
        // What a node answers for a slice of `data`.
        let answer = |data: &[u8], params: &Value| -> Value {
            let at = |field: &str| params[1]["dataSlice"][field].as_u64().unwrap() as usize;
            let (offset, length) = (at("offset"), at("length"));
            let end = data.len().min(offset + length);
            let bytes = data.get(offset..end).unwrap_or(&[]);
            json!({"context": {"slot": 1}, "value": [{
                "owner": UPGRADEABLE_LOADER.to_string(), "lamports": 1, "executable": false,
                "space": data.len(), "data": [dad_tx::wire::base64(bytes), "base64"],
            }]})
        };
        for len in [
            PROGRAM_DATA_HEADER,
            1_000,
            SLICE - 1,
            SLICE,
            SLICE + 1,
            2 * SLICE,
            3 * SLICE + 17,
        ] {
            let data = account(len, 463_522_946);
            let asked = std::cell::RefCell::new(Vec::new());
            let node = |method: &str, params: Value| -> Result<Value, String> {
                assert_eq!(method, "getMultipleAccounts");
                assert_eq!(params[0], json!([key.to_string()]));
                assert_eq!(params[1]["commitment"], "finalized");
                let slice = &params[1]["dataSlice"];
                asked.borrow_mut().push((
                    slice["offset"].as_u64().unwrap() as usize,
                    slice["length"].as_u64().unwrap() as usize,
                ));
                Ok(answer(&data, &params))
            };
            assert_eq!(sliced_through(&node, &key), Ok(data.clone()), "{len}");
            // A slice after the other from the start, then the header.
            let asked = asked.into_inner();
            let slices = len.div_ceil(SLICE);
            assert_eq!(asked.len(), slices + 1, "{len}");
            for (n, (offset, length)) in asked[..slices].iter().enumerate() {
                assert_eq!((*offset, *length), (n * SLICE, SLICE), "{len}");
            }
            assert_eq!(asked[slices], (0, PROGRAM_DATA_HEADER), "{len}");
        }

        // Deployed again after the first slice: the same length, another
        // slot in its header.
        let (before, after) = (account(2 * SLICE, 100), account(2 * SLICE, 101));
        let requests = Cell::new(0);
        let redeployed = |_: &str, params: Value| -> Result<Value, String> {
            requests.set(requests.get() + 1);
            Ok(answer(
                if requests.get() == 1 { &before } else { &after },
                &params,
            ))
        };
        let refused = sliced_through(&redeployed, &key).unwrap_err();
        assert!(refused.contains("deployed again"), "{refused}");
        // Made longer, or shorter, between two slices.
        for other in [2 * SLICE + 1, 2 * SLICE - 1, SLICE] {
            let (before, after) = (account(2 * SLICE, 100), account(other, 100));
            let requests = Cell::new(0);
            let resized = |_: &str, params: Value| -> Result<Value, String> {
                requests.set(requests.get() + 1);
                Ok(answer(
                    if requests.get() == 1 { &before } else { &after },
                    &params,
                ))
            };
            let refused = sliced_through(&resized, &key).unwrap_err();
            assert!(refused.contains("changed length"), "{other}: {refused}");
        }
        // A node that answers another slice than was asked, or none, or
        // for an account the chain does not have.
        let data = account(1_000, 100);
        let short = |_: &str, params: Value| -> Result<Value, String> {
            let mut answer = answer(&data, &params);
            answer["value"][0]["data"][0] = json!(dad_tx::wire::base64(&data[..10]));
            Ok(answer)
        };
        let refused = sliced_through(&short, &key).unwrap_err();
        assert!(refused.contains("another length"), "{refused}");
        let no_space = |_: &str, params: Value| -> Result<Value, String> {
            let mut answer = answer(&data, &params);
            answer["value"][0]["space"] = json!(null);
            Ok(answer)
        };
        let refused = sliced_through(&no_space, &key).unwrap_err();
        assert!(refused.contains("no space"), "{refused}");
        let absent = |_: &str, _: Value| -> Result<Value, String> {
            Ok(json!({"context": {"slot": 1}, "value": [null]}))
        };
        assert!(sliced_through(&absent, &key).is_err());
        let silent = |_: &str, _: Value| -> Result<Value, String> { Err("nobody answers".into()) };
        assert_eq!(
            sliced_through(&silent, &key),
            Err("nobody answers".to_string())
        );
    }

    /// The least an ELF can be for [`elf_of`]: a header that says where
    /// its section headers are, and `tail` bytes after them.
    fn elf(len: usize, tail: usize) -> Vec<u8> {
        let mut elf = vec![0u8; len + tail];
        elf[..4].copy_from_slice(b"\x7fELF");
        elf[0x28..0x30].copy_from_slice(&(len as u64 - 0x40).to_le_bytes());
        elf[0x3a..0x3c].copy_from_slice(&0x40u16.to_le_bytes());
        elf[0x3c..0x3e].copy_from_slice(&1u16.to_le_bytes());
        elf[len - 1] = 9;
        elf
    }

    /// A node's answer is read account by account, in the order asked;
    /// an address the chain does not have is `None`.
    #[test]
    fn a_nodes_answer_is_read_in_the_order_asked() {
        let answer = json!({
            "context": {"slot": 469_095_972u64},
            "value": [
                {"owner": "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA", "lamports": 2_039_280,
                 "executable": false, "data": ["Zm9v", "base64"]},
                null,
                {"owner": "BPFLoader2111111111111111111111111111111111", "lamports": 1,
                 "executable": true, "data": ["", "base64"]},
            ],
        });
        let (slot, accounts) = read_accounts(&answer, 3).unwrap();
        assert_eq!(slot, 469_095_972);
        assert_eq!(
            accounts,
            [
                Some(Fetched {
                    owner: "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"
                        .parse()
                        .unwrap(),
                    lamports: 2_039_280,
                    executable: false,
                    data: b"foo".to_vec(),
                }),
                None,
                Some(Fetched {
                    owner: LOADER_V2,
                    lamports: 1,
                    executable: true,
                    data: Vec::new(),
                }),
            ]
        );
        // Not one answer an address: the answers cannot be told apart.
        for asked in [2, 4] {
            let refused = read_accounts(&answer, asked).unwrap_err();
            assert!(refused.contains("not one answer an address"), "{refused}");
        }
        // An answer with a part missing or of another kind is refused,
        // part by part.
        for (path, bad, why) in [
            ("/context/slot", json!("469095972"), "no slot"),
            ("/value", json!({}), "no value"),
            ("/value/0/owner", json!("not an address"), "no address"),
            ("/value/0/owner", json!(7), "no owner"),
            ("/value/0/lamports", json!("1"), "no lamports"),
            ("/value/0/executable", json!(null), "no executable"),
            ("/value/0/data", json!("Zm9v"), "no data"),
            ("/value/0/data/0", json!("Zm9"), "not base64"),
        ] {
            let mut broken = answer.clone();
            *broken.pointer_mut(path).unwrap() = bad;
            let refused = read_accounts(&broken, 3).unwrap_err();
            assert!(refused.contains(why), "{path}: {refused}");
        }
    }

    /// A program is its executable, the slot it was deployed at and the
    /// length of the account its code is in: read from its data account
    /// where it is upgradeable, from its own otherwise.
    #[test]
    fn a_program_is_read_from_the_account_its_code_is_in() {
        let code = elf(0x100, 0);
        let fetched = |owner: Address, executable: bool, data: Vec<u8>| Fetched {
            owner,
            lamports: 1,
            executable,
            data,
        };
        // Loader v2: the program's own account, and what follows the ELF
        // in it is not the executable's.
        let own = fetched(LOADER_V2, true, elf(0x100, 24));
        assert_eq!(data_account_of(&own), None);
        let (program, executable) = read_program(&own, None).unwrap().unwrap();
        assert_eq!(executable, code);
        assert_eq!(
            program,
            Program {
                loader: LOADER_V2,
                deployed_slot: 0,
                image: 0x100 + 24,
                len: 0x100,
                sha256: sha256(&code),
            }
        );
        // Upgradeable: a proxy that names the data account, which holds a
        // tag, the slot of the deploy, who may upgrade it, and the code.
        let data_address = Address::new_from_array([7; 32]);
        let proxy = fetched(
            UPGRADEABLE_LOADER,
            true,
            [&[2, 0, 0, 0][..], data_address.as_ref()].concat(),
        );
        assert_eq!(data_account_of(&proxy), Some(data_address));
        let mut data = vec![3, 0, 0, 0];
        data.extend_from_slice(&459_932_378u64.to_le_bytes());
        // 45 bytes before the code.
        data.resize(45, 1);
        data.extend_from_slice(&elf(0x100, 1_000));
        let (program, executable) = read_program(&proxy, Some(&data)).unwrap().unwrap();
        assert_eq!(executable, code);
        assert_eq!(
            program,
            Program {
                loader: UPGRADEABLE_LOADER,
                deployed_slot: 459_932_378,
                image: 45 + 0x100 + 1_000,
                len: 0x100,
                sha256: sha256(&code),
            }
        );
        // Without its data account, or with one too short to hold a
        // program, there is no program to read.
        assert!(read_program(&proxy, None)
            .unwrap_err()
            .contains("without its data account"));
        assert_eq!(
            read_program(&proxy, Some(&data[..44])),
            Err("a data account with no program".into())
        );
        // One that is its header and nothing else holds no ELF.
        assert_eq!(
            read_program(&proxy, Some(&data[..45])),
            Err("not an ELF".into())
        );
        // A proxy too short to name a data account names none.
        let stub = fetched(UPGRADEABLE_LOADER, true, vec![2, 0, 0, 0, 1]);
        assert_eq!(data_account_of(&stub), None);
        // The runtime's own programs have no executable; an account that
        // is not one is no program.
        assert_eq!(
            read_program(&fetched(NATIVE_LOADER, true, Vec::new()), None),
            Ok(None)
        );
        // A loader the bench does not load is said, not passed over.
        let fourth = Address::from_str_const("LoaderV411111111111111111111111111111111111");
        let refused = read_program(&fetched(fourth, true, code.clone()), None).unwrap_err();
        assert!(
            refused.contains("a loader the bench does not load"),
            "{refused}"
        );
        let plain = fetched(LOADER_V2, false, code);
        assert_eq!(read_program(&plain, None), Err("not a program".into()));
    }

    /// An ELF ends with its section headers; what a data account has past
    /// them is zero, or the bytes are not that program's.
    #[test]
    fn an_executable_ends_with_its_section_headers() {
        let mut elf = vec![0u8; 0x200];
        elf[..4].copy_from_slice(b"\x7fELF");
        // Section headers at 0x100: three of 0x40 bytes.
        elf[0x28..0x30].copy_from_slice(&0x100u64.to_le_bytes());
        elf[0x3a..0x3c].copy_from_slice(&0x40u16.to_le_bytes());
        elf[0x3c..0x3e].copy_from_slice(&3u16.to_le_bytes());
        elf[0x1bf] = 7;
        assert_eq!(elf_of(&elf).map(<[u8]>::len), Ok(0x1c0));
        elf[0x1c0] = 1;
        assert!(elf_of(&elf).unwrap_err().contains("past the ELF"));
        elf[0x1c0] = 0;
        assert!(elf_of(&elf[..0x1bf]).unwrap_err().contains("run past"));
        assert!(elf_of(&elf[..0x1c0]).is_ok());
        assert_eq!(elf_of(b"not one"), Err("not an ELF".into()));
        // The least there is: a header and no section.
        let mut least = vec![0u8; 0x40];
        least[..4].copy_from_slice(b"\x7fELF");
        least[0x28..0x30].copy_from_slice(&0x40u64.to_le_bytes());
        assert_eq!(elf_of(&least).map(<[u8]>::len), Ok(0x40));
        assert_eq!(elf_of(&least[..0x3f]), Err("not an ELF".into()));
        elf[0] = 0;
        assert_eq!(elf_of(&elf), Err("not an ELF".into()));
    }
}
