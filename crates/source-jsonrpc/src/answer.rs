//! What the reader asks, as the bytes of a request, and what it reads of
//! an answer, into types of its own as the answer comes: no tree of JSON
//! values, and an account's bytes decoded from the answer straight into
//! the `Arc<[u8]>` that carries them.
//!
//! A request is the same bytes for the same question but its id, which
//! each asking has of its own, and an answer is read only where it carries
//! that id: an answer to another call is never read as this one's.

use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt::Write;

use dad_source::{Abilities, Blockhash, Read, ScanFilter, Simulated};
use dad_venue::{Account, Address};
use serde::de::IgnoredAny;
use serde::Deserialize;
use serde_json::value::RawValue;

use crate::base64;

/// The standard code for a call's parameters that do not read: of
/// `getMultipleAccounts`, a key that is not one, or too many of them.
pub(crate) const INVALID_PARAMS: i64 = -32602;
/// **Whether an endpoint's error says the answer was too large**: an
/// endpoint that caps the size of an answer (solana.dad's `-32054`,
/// "response exceeds this endpoint's size cap") or of a batch says so in
/// words, under a code of its own. A block of fewer keys may get past it.
pub(crate) fn says_too_large(message: &str) -> bool {
    let words = message.to_ascii_lowercase();
    words.contains("size") || words.contains("too large") || words.contains("too big")
}

/// A node's code for a block it does not have yet: worth asking again.
pub(crate) const BLOCK_NOT_AVAILABLE: i64 = -32004;
/// A node's codes for a slot that has no block: skipped, or skipped and
/// so missing from its long-term store.
pub(crate) const SLOT_SKIPPED: [i64; 2] = [-32007, -32009];
/// A node's codes for a block it serves no more (cleaned up), not yet, or
/// of a slot that has none: each said by a node that serves blocks.
pub(crate) const NO_SUCH_BLOCK: [i64; 4] = [-32001, BLOCK_NOT_AVAILABLE, -32007, -32009];

fn request(id: u64, method: &str, params: &str) -> Vec<u8> {
    format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"{method}\",\"params\":{params}}}")
        .into_bytes()
}

fn keys_list(out: &mut String, keys: &[Address]) {
    out.push('[');
    for (i, key) in keys.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let _ = write!(out, "\"{key}\"");
    }
    out.push(']');
}

/// `getMultipleAccounts` of `keys`, at `processed`, in base64.
pub(crate) fn multiple_accounts(id: u64, keys: &[Address]) -> Vec<u8> {
    let mut params = String::with_capacity(64 + 47 * keys.len());
    params.push('[');
    keys_list(&mut params, keys);
    params.push_str(",{\"commitment\":\"processed\",\"encoding\":\"base64\"}]");
    request(id, "getMultipleAccounts", &params)
}

/// `getMultipleAccounts` of `keys`, at `processed`, in base64, `len` of
/// the bytes of each from `offset`: a part of accounts too large for one
/// answer of the endpoint.
pub(crate) fn account_parts(id: u64, keys: &[Address], offset: usize, len: usize) -> Vec<u8> {
    let mut params = String::from("[");
    keys_list(&mut params, keys);
    params.push_str(&format!(
        ",{{\"commitment\":\"processed\",\"encoding\":\"base64\",\
         \"dataSlice\":{{\"offset\":{offset},\"length\":{len}}}}}]"
    ));
    request(id, "getMultipleAccounts", &params)
}

/// `getBlock` of `slot` with each transaction's account list, at
/// `confirmed`, the lowest a block is served at. Every version of
/// transaction up to 1: a node refuses the whole block where one of its
/// transactions is of a version past the one asked (`-32015`), and the
/// account list is the same for each.
pub(crate) fn block(id: u64, slot: u64) -> Vec<u8> {
    request(
        id,
        "getBlock",
        &format!(
            "[{slot},{{\"commitment\":\"confirmed\",\"transactionDetails\":\"accounts\",\
             \"rewards\":false,\"maxSupportedTransactionVersion\":1}}]"
        ),
    )
}

/// `getBlock` of `slot` with its transactions' signatures alone, at
/// `confirmed`: a hundredth of [`block`]'s answer.
pub(crate) fn block_signatures(id: u64, slot: u64) -> Vec<u8> {
    request(
        id,
        "getBlock",
        &format!(
            "[{slot},{{\"commitment\":\"confirmed\",\"transactionDetails\":\"signatures\",\
             \"rewards\":false,\"maxSupportedTransactionVersion\":1}}]"
        ),
    )
}

/// The most signatures one `getSignatureStatuses` asks, by the nodes' rule.
pub(crate) const STATUSES_A_CALL: usize = 256;

/// `getSignatureStatuses` of `signatures`, those the node holds as recent.
pub(crate) fn statuses(id: u64, signatures: &[String]) -> Vec<u8> {
    request(
        id,
        "getSignatureStatuses",
        &format!("[[\"{}\"]]", signatures.join("\",\"")),
    )
}

/// `getTransaction` of `signature` at `confirmed`, parsed: the encoding
/// that says of each account, those of its tables included, whether the
/// transaction may write it, as [`block`]'s account list does.
pub(crate) fn transaction(id: u64, signature: &str) -> Vec<u8> {
    request(
        id,
        "getTransaction",
        &format!(
            "[\"{signature}\",{{\"commitment\":\"confirmed\",\"encoding\":\"jsonParsed\",\
             \"maxSupportedTransactionVersion\":1}}]"
        ),
    )
}

/// `getBlock` of the first slot with no transaction and no reward: a few
/// hundred bytes where the node serves blocks ([`crate::JsonRpc::open`]).
pub(crate) fn block_probe(id: u64) -> Vec<u8> {
    request(
        id,
        "getBlock",
        "[0,{\"commitment\":\"confirmed\",\"transactionDetails\":\"none\",\
         \"rewards\":false,\"maxSupportedTransactionVersion\":1}]",
    )
}

/// `simulateTransaction` of `transaction` at `processed`: no signature
/// checked, its blockhash the node's.
pub(crate) fn simulation(id: u64, transaction: &[u8]) -> Vec<u8> {
    request(
        id,
        "simulateTransaction",
        &format!(
            "[\"{}\",{{\"commitment\":\"processed\",\"encoding\":\"base64\",\
             \"sigVerify\":false,\"replaceRecentBlockhash\":true}}]",
            base64::encode(transaction)
        ),
    )
}

/// `getProgramAccounts` of `f`, at `processed`, with an empty slice of
/// each account's bytes: the addresses alone come back.
pub(crate) fn program_accounts(id: u64, f: &ScanFilter) -> Vec<u8> {
    let mut params = format!(
        "[\"{}\",{{\"commitment\":\"processed\",\"encoding\":\"base64\",\
         \"dataSlice\":{{\"offset\":0,\"length\":0}}",
        f.program
    );
    if f.data_len.is_some() || !f.at.is_empty() {
        params.push_str(",\"filters\":[");
        let mut first = true;
        if let Some(len) = f.data_len {
            let _ = write!(params, "{{\"dataSize\":{len}}}");
            first = false;
        }
        for (offset, bytes) in &f.at {
            if !first {
                params.push(',');
            }
            first = false;
            let _ = write!(
                params,
                "{{\"memcmp\":{{\"offset\":{offset},\"bytes\":\"{}\",\"encoding\":\"base64\"}}}}",
                base64::encode(bytes)
            );
        }
        params.push(']');
    }
    params.push_str("}]");
    request(id, "getProgramAccounts", &params)
}

/// `getLatestBlockhash` at `processed`, as a feed's block meta gives it:
/// about a slot more of life than at `confirmed`. A hash whose block a
/// fork drops never lands; the sender's preflight at `processed` is what
/// sees it, and such hashes are rare.
pub(crate) fn latest_blockhash(id: u64) -> Vec<u8> {
    request(id, "getLatestBlockhash", "[{\"commitment\":\"processed\"}]")
}

/// `getRecentPrioritizationFees` of transactions that wrote `accounts`.
pub(crate) fn prioritization_fees(id: u64, accounts: &[Address]) -> Vec<u8> {
    let mut params = String::with_capacity(4 + 47 * accounts.len());
    params.push('[');
    keys_list(&mut params, accounts);
    params.push(']');
    request(id, "getRecentPrioritizationFees", &params)
}

/// `getBlockStats` of the newest `blocks` blocks, one row a slot.
pub(crate) fn block_stats(id: u64, blocks: u32) -> Vec<u8> {
    request(
        id,
        "getBlockStats",
        &format!("[{{\"by\":\"slot\",\"limit\":{blocks}}}]"),
    )
}

/// The standard discovery call, `rpc.discover`: the endpoint's methods.
pub(crate) fn discover(id: u64) -> Vec<u8> {
    format!("{{\"jsonrpc\":\"2.0\",\"id\":{id},\"method\":\"rpc.discover\"}}").into_bytes()
}

/// What an answer says: a result, a result of `null`, or an error.
#[derive(Debug)]
pub(crate) enum Reply<T> {
    Result(T),
    Null,
    Error { code: i64, message: String },
}

#[derive(Deserialize)]
struct Envelope<T> {
    id: Option<u64>,
    result: Option<T>,
    error: Option<ErrorObject>,
}

#[derive(Deserialize)]
struct ErrorObject {
    code: i64,
    #[serde(default)]
    message: String,
}

/// The answer in `body` to the call of `id`: an error, where it says one,
/// else its result. An answer that does not read, one of another id, and
/// a result of no id are why not; an error may have no id, as an endpoint
/// that could not read the call's says.
pub(crate) fn reply<'b, T: Deserialize<'b>>(body: &'b [u8], id: u64) -> Result<Reply<T>, String> {
    let e: Envelope<T> =
        serde_json::from_slice(body).map_err(|e| format!("an answer that does not read: {e}"))?;
    match e.id {
        Some(theirs) if theirs != id => {
            return Err(format!("an answer to call {theirs}, not {id}"))
        }
        None if e.error.is_none() => return Err("an answer with no id".to_string()),
        _ => {}
    }
    Ok(match (e.error, e.result) {
        (Some(err), _) => Reply::Error {
            code: err.code,
            message: err.message,
        },
        (None, Some(result)) => Reply::Result(result),
        (None, None) => Reply::Null,
    })
}

#[derive(Deserialize)]
struct Context {
    slot: u64,
}

/// `getMultipleAccounts`' result: one value a key, in the keys' order,
/// `null` where the account is not on chain. Each value is read on its
/// own, so that one that does not read is told apart from an answer that
/// does not.
#[derive(Deserialize)]
pub(crate) struct Multiple<'a> {
    context: Context,
    #[serde(borrow)]
    value: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
struct UiAccount<'a> {
    #[serde(borrow)]
    data: Data<'a>,
    #[serde(borrow)]
    owner: Cow<'a, str>,
    lamports: u64,
    /// The account's size, which newer nodes say: its bytes are as long.
    space: Option<u64>,
}

/// An account's bytes and their encoding.
#[derive(Deserialize)]
struct Data<'a>(#[serde(borrow)] Cow<'a, str>, #[serde(borrow)] Cow<'a, str>);

fn address(text: &str, what: &str) -> Result<Address, String> {
    text.parse()
        .map_err(|_| format!("{what} that is not an address: {text:?}"))
}

fn account(raw: &RawValue) -> Result<Option<Account>, String> {
    if raw.get() == "null" {
        return Ok(None);
    }
    let a: UiAccount<'_> = serde_json::from_str(raw.get())
        .map_err(|e| format!("a value that is not an account: {e}"))?;
    let Data(text, encoding) = a.data;
    if encoding != "base64" {
        return Err(format!("an account's bytes in {encoding:?}, not base64"));
    }
    let data = base64::decode(&text).ok_or("an account's bytes that are not base64")?;
    if let Some(space) = a.space {
        if u64::try_from(data.len()) != Ok(space) {
            return Err(format!(
                "an account of {space} bytes whose bytes are {} long",
                data.len()
            ));
        }
    }
    Ok(Some(Account {
        data,
        owner: address(&a.owner, "an owner")?,
        lamports: a.lamports,
    }))
}

/// The reads of `keys` in `m`, each at `m`'s slot. Only `null` is an
/// absence: an answer of more or fewer values than keys, or a value that
/// does not read as an account, is an error, never an absence.
pub(crate) fn reads(keys: &[Address], m: Multiple<'_>) -> Result<Vec<Read>, String> {
    if m.value.len() != keys.len() {
        return Err(format!(
            "{} accounts in an answer for {} keys",
            m.value.len(),
            keys.len()
        ));
    }
    let slot = m.context.slot;
    keys.iter()
        .zip(m.value)
        .map(|(key, value)| {
            Ok(Read {
                key: *key,
                slot,
                account: account(value)?,
            })
        })
        .collect()
}

/// A part of one account, as [`account_part`] asks it: the slot of its
/// read, and the account with only the part's bytes; `None` where it is
/// not on chain. `space` is the whole account's length, where the node
/// says it.
#[derive(Debug)]
pub(crate) struct Part {
    pub(crate) slot: u64,
    pub(crate) account: Option<Account>,
    pub(crate) space: Option<u64>,
}

/// The parts in `m`, an answer for `asked` keys, in their order.
pub(crate) fn parts(asked: usize, m: Multiple<'_>) -> Result<Vec<Part>, String> {
    if m.value.len() != asked {
        let n = m.value.len();
        return Err(format!("{n} accounts in an answer for {asked} keys"));
    }
    let slot = m.context.slot;
    let part = |value: &RawValue| {
        if value.get() == "null" {
            return Ok(Part {
                slot,
                account: None,
                space: None,
            });
        }
        let a: UiAccount<'_> = serde_json::from_str(value.get())
            .map_err(|e| format!("a value that is not an account: {e}"))?;
        let Data(text, encoding) = a.data;
        if encoding != "base64" {
            return Err(format!("an account's bytes in {encoding:?}, not base64"));
        }
        let data = base64::decode(&text).ok_or("an account's bytes that are not base64")?;
        Ok(Part {
            slot,
            account: Some(Account {
                data,
                owner: address(&a.owner, "an owner")?,
                lamports: a.lamports,
            }),
            space: a.space,
        })
    };
    m.value.into_iter().map(part).collect()
}

/// `getBlock`'s result, each transaction with its accounts.
#[derive(Deserialize)]
pub(crate) struct Block<'a> {
    #[serde(borrow)]
    transactions: Vec<BlockTx<'a>>,
}

#[derive(Deserialize)]
struct BlockTx<'a> {
    meta: Option<Meta>,
    #[serde(borrow)]
    transaction: TxKeys<'a>,
}

#[derive(Deserialize)]
struct Meta {
    err: Option<IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TxKeys<'a> {
    #[serde(borrow)]
    account_keys: Vec<TxKey<'a>>,
}

#[derive(Deserialize)]
struct TxKey<'a> {
    #[serde(borrow)]
    pubkey: Cow<'a, str>,
    writable: bool,
}

/// The keys `b`'s transactions wrote, each once, in the order first
/// written. A failed transaction's are left out; one whose status the
/// block does not say is counted in, as reading an account again that did
/// not change costs a read, and missing one that did costs its state.
pub(crate) fn writes(b: Block<'_>) -> Result<Vec<Address>, String> {
    let mut seen = HashSet::new();
    let mut keys = Vec::new();
    for tx in b.transactions {
        if tx.meta.is_some_and(|m| m.err.is_some()) {
            continue;
        }
        for k in tx.transaction.account_keys {
            if k.writable {
                let key = address(&k.pubkey, "an account key")?;
                if seen.insert(key) {
                    keys.push(key);
                }
            }
        }
    }
    Ok(keys)
}

/// `getBlock`'s result with its transactions' signatures alone.
#[derive(Deserialize)]
pub(crate) struct Signatures {
    pub(crate) signatures: Vec<String>,
}

/// `getSignatureStatuses`' result.
#[derive(Deserialize)]
pub(crate) struct Statuses {
    value: Vec<Option<Status>>,
}

#[derive(Deserialize)]
struct Status {
    slot: u64,
    err: Option<IgnoredAny>,
}

/// Of each signature asked, whether its transaction failed in `slot`.
pub(crate) fn failed(s: Statuses, slot: u64) -> Vec<bool> {
    (s.value.iter())
        .map(|s| {
            s.as_ref()
                .is_some_and(|s| s.slot == slot && s.err.is_some())
        })
        .collect()
}

/// `getTransaction`'s result.
#[derive(Deserialize)]
pub(crate) struct Transaction<'a> {
    slot: u64,
    meta: Option<Meta>,
    #[serde(borrow)]
    transaction: TxMessage<'a>,
}

#[derive(Deserialize)]
struct TxMessage<'a> {
    #[serde(borrow)]
    message: TxKeys<'a>,
}

/// The keys the transaction `t` of the block of `slot` wrote, as
/// [`writes`] counts them; why not, where the node has it in another
/// block.
pub(crate) fn written(t: Transaction<'_>, slot: u64) -> Result<Vec<Address>, String> {
    if t.slot != slot {
        return Err(format!("a transaction of slot {slot} in slot {}", t.slot));
    }
    writes(Block {
        transactions: vec![BlockTx {
            meta: t.meta,
            transaction: t.transaction.message,
        }],
    })
}

/// An account of `getProgramAccounts`' result: its address is read, the
/// rest skipped.
#[derive(Deserialize)]
pub(crate) struct Keyed<'a> {
    #[serde(borrow)]
    pubkey: Cow<'a, str>,
}

pub(crate) fn scanned(found: Vec<Keyed<'_>>) -> Result<Vec<Address>, String> {
    found
        .iter()
        .map(|k| address(&k.pubkey, "an account"))
        .collect()
}

/// `getLatestBlockhash`' result.
#[derive(Deserialize)]
pub(crate) struct Latest<'a> {
    context: Context,
    #[serde(borrow)]
    value: LatestValue<'a>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LatestValue<'a> {
    #[serde(borrow)]
    blockhash: Cow<'a, str>,
    last_valid_block_height: u64,
}

pub(crate) fn blockhash(l: Latest<'_>) -> Result<Blockhash, String> {
    Ok(Blockhash {
        hash: address(&l.value.blockhash, "a blockhash")?.to_bytes(),
        last_valid_block_height: l.value.last_valid_block_height,
        slot: l.context.slot,
    })
}

/// `simulateTransaction`'s result: what failed as it is written, and the
/// logs.
#[derive(Deserialize)]
pub(crate) struct Ran<'a> {
    context: Context,
    #[serde(borrow)]
    value: RanValue<'a>,
}

#[derive(Deserialize)]
struct RanValue<'a> {
    #[serde(borrow)]
    err: Option<&'a RawValue>,
    logs: Option<Vec<String>>,
    #[serde(rename = "unitsConsumed")]
    units: Option<u64>,
}

pub(crate) fn simulated(ran: Ran<'_>) -> Simulated {
    Simulated {
        slot: ran.context.slot,
        err: ran.value.err.map(|err| err.get().to_string()),
        logs: ran.value.logs.unwrap_or_default(),
        units: ran.value.units,
    }
}

/// A fee of `getRecentPrioritizationFees`' result.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Fee {
    slot: u64,
    prioritization_fee: u64,
}

/// `getBlockStats`' result, by slot: its rows.
#[derive(Deserialize)]
pub(crate) struct BlockStats {
    slots: Vec<BlockRow>,
}

#[derive(Deserialize)]
struct BlockRow {
    prio: Option<BlockPrio>,
}

#[derive(Deserialize)]
struct BlockPrio {
    p90: Option<u64>,
}

/// Each block's 90th percentile of what its non-vote transactions paid a
/// compute unit, where its row says one.
pub(crate) fn block_prices(b: BlockStats) -> Vec<u64> {
    b.slots
        .into_iter()
        .filter_map(|row| row.prio?.p90)
        .collect()
}

/// The fees, by slot from the oldest.
pub(crate) fn fees(mut f: Vec<Fee>) -> Vec<u64> {
    f.sort_by_key(|f| f.slot);
    f.into_iter().map(|f| f.prioritization_fee).collect()
}

/// `rpc.discover`'s result, an OpenRPC document: its methods' names.
#[derive(Deserialize)]
pub(crate) struct Discovered<'a> {
    #[serde(borrow)]
    methods: Vec<Method<'a>>,
}

#[derive(Deserialize)]
struct Method<'a> {
    #[serde(borrow)]
    name: Option<Cow<'a, str>>,
}

/// What a reader can do beyond the baseline, by the methods `d` names:
/// a scan where it names `getProgramAccounts`, blocks where `getBlock`,
/// pool hints where `getMarket` is listed, and blocks' priority prices
/// where `getBlockStats` is.
pub(crate) fn abilities(d: Discovered<'_>) -> Abilities {
    let names = |method: &str| d.methods.iter().any(|m| m.name.as_deref() == Some(method));
    Abilities {
        program_scan: names("getProgramAccounts"),
        blocks: names("getBlock"),
        market_lookup: names("getMarket"),
        block_stats: names("getBlockStats"),
        ..Abilities::baseline()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    fn multiple(json: &str) -> Result<Reply<Multiple<'_>>, String> {
        reply(json.as_bytes(), 1)
    }

    fn read(keys: &[Address], json: &str) -> Result<Vec<Read>, String> {
        match multiple(json)? {
            Reply::Result(m) => reads(keys, m),
            _ => Err("not a result".to_string()),
        }
    }

    /// A simulation's slot, what failed as it is written, its logs and its
    /// units; and one that ran.
    #[test]
    fn a_simulation_is_read_with_what_failed() {
        let ran = |value: &str| {
            let json = format!(
                r#"{{"jsonrpc":"2.0","id":1,"result":{{"context":{{"slot":7}},"value":{value}}}}}"#
            );
            match reply::<Ran<'_>>(json.as_bytes(), 1).expect("it reads") {
                Reply::Result(ran) => simulated(ran),
                _ => panic!("not a result"),
            }
        };
        let failed = ran(
            r#"{"err":{"InstructionError":[2,{"Custom":6000}]},"logs":["Program log: \"no\""],
                "unitsConsumed":4100,"accounts":null,"returnData":null}"#,
        );
        assert_eq!(failed.slot, 7);
        assert_eq!(
            failed.err.as_deref(),
            Some(r#"{"InstructionError":[2,{"Custom":6000}]}"#)
        );
        assert_eq!(failed.logs, [r#"Program log: "no""#]);
        assert_eq!(failed.units, Some(4_100));
        let ran = ran(r#"{"err":null,"logs":null}"#);
        assert_eq!((ran.err, ran.logs.len(), ran.units), (None, 0, None));
    }

    fn one(lamports: u64, data: &str, space: Option<u64>) -> String {
        let space = space.map_or(String::new(), |s| format!(",\"space\":{s}"));
        format!(
            "{{\"data\":[\"{data}\",\"base64\"],\"executable\":false,\"lamports\":{lamports},\
             \"owner\":\"{}\",\"rentEpoch\":18446744073709551615{space}}}",
            key(9)
        )
    }

    fn answer(slot: u64, values: &[String]) -> String {
        format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"context\":{{\"apiVersion\":\"made-up\",\
             \"slot\":{slot}}},\"value\":[{}]}}}}",
            values.join(",")
        )
    }

    #[test]
    fn null_is_absent_and_an_account_is_present_at_the_calls_slot() {
        let keys = [key(1), key(2)];
        let got = read(
            &keys,
            &answer(77, &[one(5, "AQID", Some(3)), "null".to_string()]),
        )
        .expect("read");
        assert_eq!(
            got,
            vec![
                Read {
                    key: key(1),
                    slot: 77,
                    account: Some(Account {
                        data: vec![1, 2, 3].into(),
                        owner: key(9),
                        lamports: 5,
                    }),
                },
                Read {
                    key: key(2),
                    slot: 77,
                    account: None,
                },
            ]
        );
        // An escaped slash is the same string.
        let escaped = answer(1, &[one(0, "\\/w==", None)]);
        let got = read(&keys[..1], &escaped).expect("read");
        assert_eq!(
            got[0].account.as_ref().map(|a| &a.data[..]),
            Some(&[0xff][..])
        );
    }

    #[test]
    fn a_short_or_broken_answer_is_never_an_absence() {
        let keys = [key(1), key(2)];
        let cases = [
            answer(1, &["null".to_string()]),
            answer(1, &[]),
            answer(
                1,
                &["null".to_string(), "null".to_string(), "null".to_string()],
            ),
            answer(1, &["null".to_string(), "{}".to_string()]),
            answer(1, &["null".to_string(), "false".to_string()]),
            answer(1, &["null".to_string(), one(1, "AQI", None)]),
            answer(1, &["null".to_string(), one(1, "AQID", Some(4))]),
            answer(
                1,
                &[
                    "null".to_string(),
                    one(1, "AQID", None).replace("base64", "base58"),
                ],
            ),
            answer(1, &["null".to_string(), one(1, "AQID", None)])
                .replace(&key(9).to_string(), "not-an-address"),
            answer(1, &["null".to_string(), "null".to_string()]).replace("\"value\"", "\"values\""),
            answer(1, &["null".to_string(), "null".to_string()])
                .replace("\"slot\":1", "\"slot\":-1"),
            answer(1, &["null".to_string(), "null".to_string()]).replace("]}}", "]"),
        ];
        for case in cases {
            assert!(read(&keys, &case).is_err(), "{case}");
        }
    }

    #[test]
    fn an_answer_is_its_error_its_result_or_null_and_to_this_call() {
        let error =
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"error\":{\"code\":-32005,\"message\":\"behind\"}}";
        assert!(matches!(
            multiple(error),
            Ok(Reply::Error { code: -32005, ref message }) if message == "behind"
        ));
        let null = "{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":null}";
        assert!(matches!(multiple(null), Ok(Reply::Null)));
        let other = answer(1, &[]).replace("\"id\":1", "\"id\":2");
        assert!(multiple(&other).is_err());
        let none = answer(1, &[]).replace(",\"id\":1", "");
        assert!(multiple(&none).is_err(), "a result of no id");
        let unread =
            "{\"jsonrpc\":\"2.0\",\"id\":null,\"error\":{\"code\":-32700,\"message\":\"parse\"}}";
        assert!(matches!(
            multiple(unread),
            Ok(Reply::Error { code: -32700, .. })
        ));
        assert!(multiple("").is_err());
    }

    #[test]
    fn a_block_wrote_the_writable_keys_of_its_transactions_that_did_not_fail() {
        let tx = |err: &str, keys: &[(Address, bool)]| {
            let keys: Vec<String> = keys
                .iter()
                .map(|(k, w)| {
                    format!("{{\"pubkey\":\"{k}\",\"signer\":false,\"source\":\"transaction\",\"writable\":{w}}}")
                })
                .collect();
            format!(
                "{{\"meta\":{err},\"transaction\":{{\"accountKeys\":[{}],\"signatures\":[\"x\"]}},\"version\":0}}",
                keys.join(",")
            )
        };
        let body = format!(
            "{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"blockHeight\":5,\"transactions\":[{},{},{}]}}}}",
            tx("{\"err\":null,\"fee\":5000}", &[(key(1), true), (key(2), false), (key(3), true)]),
            tx("{\"err\":{\"InstructionError\":[0,\"Custom\"]},\"fee\":5000}", &[(key(4), true)]),
            tx("null", &[(key(3), true), (key(5), true)]),
        );
        let Ok(Reply::Result(b)) = reply::<Block<'_>>(body.as_bytes(), 1) else {
            panic!("a block");
        };
        assert_eq!(writes(b), Ok(vec![key(1), key(3), key(5)]));
    }

    #[test]
    fn a_scan_asks_its_comparisons_and_an_empty_slice() {
        let f = ScanFilter {
            program: key(7),
            data_len: Some(165),
            at: vec![(0, vec![1, 2, 3]), (32, vec![0xff])],
        };
        let body = String::from_utf8(program_accounts(1, &f)).expect("text");
        assert_eq!(
            body,
            format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"getProgramAccounts\",\"params\":[\"{}\",\
                 {{\"commitment\":\"processed\",\"encoding\":\"base64\",\"dataSlice\":{{\"offset\":0,\"length\":0}},\
                 \"filters\":[{{\"dataSize\":165}},{{\"memcmp\":{{\"offset\":0,\"bytes\":\"AQID\",\"encoding\":\"base64\"}}}},\
                 {{\"memcmp\":{{\"offset\":32,\"bytes\":\"/w==\",\"encoding\":\"base64\"}}}}]}}]}}",
                key(7)
            )
        );
        let bare = ScanFilter {
            program: key(7),
            data_len: None,
            at: Vec::new(),
        };
        assert!(!String::from_utf8(program_accounts(1, &bare))
            .expect("text")
            .contains("filters"));
    }

    #[test]
    fn discovery_names_the_methods_beyond_the_baseline() {
        let doc = |methods: &str| {
            format!(
                "{{\"jsonrpc\":\"2.0\",\"id\":1,\"result\":{{\"openrpc\":\"1.2.6\",\"info\":{{}},\"methods\":[{methods}]}}}}"
            )
        };
        let read = |body: &str| match reply::<Discovered<'_>>(body.as_bytes(), 1) {
            Ok(Reply::Result(d)) => abilities(d),
            _ => panic!("not a result"),
        };
        let all = read(&doc(
            "{\"name\":\"getMultipleAccounts\"},{\"name\":\"getProgramAccounts\"},{\"$ref\":\"x\"},{\"name\":\"getBlock\"}",
        ));
        assert!(all.program_scan && all.blocks);
        assert!(read(&doc("{\"name\":\"getMarket\"}")).market_lookup);
        assert!(read(&doc("{\"name\":\"getBlockStats\"}")).block_stats);
        assert_eq!(
            Abilities {
                program_scan: false,
                blocks: false,
                ..all
            },
            Abilities::baseline()
        );
        assert_eq!(
            read(&doc("{\"name\":\"getMultipleAccounts\"}")),
            Abilities::baseline()
        );
    }

    /// `getBlockStats` read as each row's `prio.p90`: a row with no `prio`,
    /// or a `p90` of `null`, says no price; the other fields are not read.
    #[test]
    fn a_blocks_prices_are_their_p90s() {
        let body = r#"{"jsonrpc":"2.0","id":1,"result":{"by":"slot","finalSlot":9,"slots":[
            {"slot":7,"txs":{"total":3},"prio":{"p50":1,"p90":596491,"paying":2,"payingP50":80150}},
            {"slot":8,"prio":{"p50":0,"p90":null}},
            {"slot":9},
            {"slot":10,"prio":{"p90":1000000}}],"minutes":null,"holes":[]}}"#;
        let Ok(Reply::Result(stats)) = reply::<BlockStats>(body.as_bytes(), 1) else {
            panic!("not a result");
        };
        assert_eq!(block_prices(stats), [596_491, 1_000_000]);
        assert_eq!(
            String::from_utf8(block_stats(4, 150)).unwrap(),
            r#"{"jsonrpc":"2.0","id":4,"method":"getBlockStats","params":[{"by":"slot","limit":150}]}"#
        );
    }
}
