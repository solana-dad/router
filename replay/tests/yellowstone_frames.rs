//! **The feed's frames against the published types.** The feed reads
//! the updates of a Yellowstone stream with its own code
//! (`dad_source_yellowstone::update`) and writes its requests the same
//! way. Here, where the published message types are linked:
//!
//! - random updates built and encoded with them read as what they decode
//!   to, read by this file's own reading of their fields, each kind and
//!   the ones refused alike;
//! - the requests the feed writes decode with them as the requests meant;
//! - every frame of the recordings in the folder `DAD_YELLOWSTONE_RECORDINGS`
//!   reads the same way, where the folder is given (recordings of the
//!   providers you use, made with `replay`'s `record`). Without it, that test says why it ran
//!   nothing.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use dad_source::{AccountWrite, BalanceWrite, IxSeen, OwnerFilter, TxSeen, Want, WriteOrder};
use dad_source_replay::{Record, Recording};
use dad_source_yellowstone::request::{fit, ping, subscribe};
use dad_source_yellowstone::update::{read, AccountUpdate, BlockMeta, SlotUpdate, Status, Update};
use dad_venue::Address;
use yellowstone_grpc_proto::geyser::subscribe_request_filter_accounts_filter::Filter;
use yellowstone_grpc_proto::geyser::subscribe_request_filter_accounts_filter_memcmp::Data;
use yellowstone_grpc_proto::geyser::subscribe_update::UpdateOneof;
use yellowstone_grpc_proto::geyser::{
    CommitmentLevel, SubscribeRequest, SubscribeRequestFilterAccounts,
    SubscribeRequestFilterAccountsFilter, SubscribeRequestFilterAccountsFilterMemcmp,
    SubscribeRequestFilterBlocksMeta, SubscribeRequestFilterSlots,
    SubscribeRequestFilterTransactions, SubscribeRequestPing, SubscribeUpdate,
    SubscribeUpdateAccount, SubscribeUpdateAccountInfo, SubscribeUpdateBlock,
    SubscribeUpdateBlockMeta, SubscribeUpdateEntry, SubscribeUpdatePing, SubscribeUpdatePong,
    SubscribeUpdateSlot, SubscribeUpdateTransaction, SubscribeUpdateTransactionInfo,
    SubscribeUpdateTransactionStatus,
};
use yellowstone_grpc_proto::prost::Message as _;
use yellowstone_grpc_proto::prost_types::Timestamp;
use yellowstone_grpc_proto::solana::storage::confirmed_block::{
    BlockHeight, CompiledInstruction, InnerInstruction, InnerInstructions, Message,
    MessageAddressTableLookup, MessageHeader, TokenBalance, Transaction, TransactionError,
    TransactionStatusMeta, UiTokenAmount, UnixTimestamp,
};

/// The folder of recordings whose every frame is read here.
const RECORDINGS: &str = "DAD_YELLOWSTONE_RECORDINGS";

/// What the feed reads of an update, by the published types' decoding:
/// the rules of its page, written again here from their fields. `None`:
/// the feed refuses it.
fn expected(u: &SubscribeUpdate) -> Option<Update> {
    Some(match u.update_oneof.as_ref() {
        Some(UpdateOneof::Account(a)) => {
            let i = a.account.as_ref()?;
            let cause = match &i.txn_signature {
                None => None,
                Some(s) if s.len() == 64 => Some(s[..8].try_into().ok()?),
                Some(_) => return None,
            };
            Update::Account(AccountUpdate {
                write: AccountWrite {
                    key: Address::try_from(i.pubkey.as_slice()).ok()?,
                    owner: Address::try_from(i.owner.as_slice()).ok()?,
                    lamports: i.lamports,
                    data: Arc::from(i.data.as_slice()),
                    slot: a.slot,
                    order: WriteOrder::UNKNOWN,
                    cause,
                },
                write_version: i.write_version,
                startup: a.is_startup,
                keys: u.filters.iter().fold(None, |keys, name| {
                    dad_source_yellowstone::request::keys_number(name.as_bytes()).or(keys)
                }),
            })
        }
        Some(UpdateOneof::Slot(s)) => Update::Slot(SlotUpdate {
            slot: s.slot,
            parent: s.parent,
            status: Status::from_number(s.status),
        }),
        Some(UpdateOneof::Transaction(t)) => Update::Transaction(transaction(t)?),
        Some(UpdateOneof::BlockMeta(b)) => Update::Block(BlockMeta {
            slot: b.slot,
            blockhash: Address::try_from(b.blockhash.as_str()).ok()?.to_bytes(),
            height: b.block_height.map(|h| h.block_height),
            unix_timestamp: b.block_time.map(|t| t.timestamp),
        }),
        Some(UpdateOneof::Ping(_)) => Update::Ping,
        Some(UpdateOneof::Pong(p)) => Update::Pong(p.id),
        _ => Update::Other,
    })
}

fn transaction(t: &SubscribeUpdateTransaction) -> Option<TxSeen> {
    let info = t.transaction.as_ref()?;
    let signature: [u8; 64] = info.signature.as_slice().try_into().ok()?;
    let index = u32::try_from(info.index).ok()?;
    let message = info.transaction.as_ref()?.message.as_ref()?;
    let meta = info.meta.as_ref()?;
    let header = message.header.as_ref()?;
    let n = message.account_keys.len();
    let signers = header.num_required_signatures as usize;
    let signed_read = header.num_readonly_signed_accounts as usize;
    let unsigned_read = header.num_readonly_unsigned_accounts as usize;
    if signers > n || signed_read > signers || unsigned_read > n - signers {
        return None;
    }
    let mut keys = Vec::new();
    for k in message
        .account_keys
        .iter()
        .chain(&meta.loaded_writable_addresses)
        .chain(&meta.loaded_readonly_addresses)
    {
        keys.push(Address::try_from(k.as_slice()).ok()?);
    }
    let mut writable: Vec<bool> = (0..n)
        .map(|i| {
            if i < signers {
                i < signers - signed_read
            } else {
                i < n - unsigned_read
            }
        })
        .collect();
    writable.extend(meta.loaded_writable_addresses.iter().map(|_| true));
    writable.extend(meta.loaded_readonly_addresses.iter().map(|_| false));
    if meta
        .inner_instructions
        .iter()
        .any(|g| g.index as usize >= message.instructions.len())
    {
        return None;
    }
    let mut instructions = Vec::new();
    for (i, ix) in message.instructions.iter().enumerate() {
        instructions.push(IxSeen {
            program: u8::try_from(ix.program_id_index).ok()?,
            accounts: ix.accounts.clone(),
            data: ix.data.clone(),
            outer: i as u16,
            inner: None,
            stack_height: None,
        });
        let mut j = 0u16;
        for g in meta
            .inner_instructions
            .iter()
            .filter(|g| g.index as usize == i)
        {
            for ix in &g.instructions {
                instructions.push(IxSeen {
                    program: u8::try_from(ix.program_id_index).ok()?,
                    accounts: ix.accounts.clone(),
                    data: ix.data.clone(),
                    outer: i as u16,
                    inner: Some(j),
                    stack_height: ix.stack_height,
                });
                j += 1;
            }
        }
    }
    let amount =
        |b: &TokenBalance| -> Option<u64> { b.ui_token_amount.as_ref()?.amount.parse().ok() };
    let mut before = Vec::new();
    for b in &meta.pre_token_balances {
        before.push((b.account_index, amount(b)?));
    }
    let mut balances = Vec::new();
    for b in &meta.post_token_balances {
        balances.push(BalanceWrite {
            account: *keys.get(b.account_index as usize)?,
            mint: Address::try_from(b.mint.as_str()).ok()?,
            wallet: Address::try_from(b.owner.as_str()).ok()?,
            token_program: Address::try_from(b.program_id.as_str()).ok()?,
            amount: amount(b)?,
            before: before
                .iter()
                .find(|(at, _)| *at == b.account_index)
                .map(|(_, a)| *a),
            slot: t.slot,
            tx_index: index,
        });
    }
    Some(TxSeen {
        signature,
        slot: t.slot,
        index,
        ok: meta.err.is_none(),
        keys,
        writable,
        signers: u8::try_from(signers).ok(),
        instructions,
        balances,
    })
}

/// A seeded generator of numbers: the same messages each run.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// True one time in `n`.
    fn one_in(&mut self, n: u64) -> bool {
        self.below(n) == 0
    }

    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }

    /// Up to `most - 1` bytes.
    fn some_bytes(&mut self, most: u64) -> Vec<u8> {
        let n = self.below(most) as usize;
        self.bytes(n)
    }

    /// An address's bytes: now and then one that is not 32 long.
    fn address(&mut self) -> Vec<u8> {
        if self.one_in(200) {
            let n = self.below(40) as usize;
            self.bytes(if n == 32 { 31 } else { n })
        } else {
            self.bytes(32)
        }
    }

    /// An address's text: now and then one that is no address.
    fn text(&mut self) -> String {
        if self.one_in(200) {
            "not an address".to_string()
        } else {
            Address::new_from_array(self.bytes(32).try_into().expect("32")).to_string()
        }
    }

    fn number(&mut self) -> u64 {
        match self.below(4) {
            0 => 0,
            1 => self.below(300),
            2 => self.below(1 << 32),
            _ => self.next(),
        }
    }

    fn maybe<T>(&mut self, f: impl FnOnce(&mut Rng) -> T) -> Option<T> {
        (!self.one_in(4)).then(|| f(self))
    }
}

fn token_balance(r: &mut Rng, keys: u32) -> TokenBalance {
    TokenBalance {
        account_index: if r.one_in(100) {
            keys + 1
        } else {
            r.below(u64::from(keys.max(1))) as u32
        },
        mint: r.text(),
        ui_token_amount: (!r.one_in(100)).then(|| UiTokenAmount {
            ui_amount: 1.5,
            decimals: r.below(10) as u32,
            amount: if r.one_in(100) {
                "1e9".to_string()
            } else {
                r.number().to_string()
            },
            ui_amount_string: "1.5".to_string(),
        }),
        owner: r.text(),
        program_id: r.text(),
    }
}

fn instruction(r: &mut Rng) -> CompiledInstruction {
    CompiledInstruction {
        program_id_index: if r.one_in(100) {
            256 + r.below(10) as u32
        } else {
            r.below(64) as u32
        },
        accounts: r.some_bytes(12),
        data: r.some_bytes(40),
    }
}

fn random_transaction(r: &mut Rng) -> SubscribeUpdateTransaction {
    let statics = r.below(12) as u32;
    let signers = if r.one_in(100) {
        statics + 1
    } else {
        r.below(u64::from(statics) + 1) as u32
    };
    let outer: Vec<CompiledInstruction> = (0..r.below(5)).map(|_| instruction(r)).collect();
    let loaded = [r.below(3), r.below(3)];
    let keys = statics + (loaded[0] + loaded[1]) as u32;
    let groups = (0..r.below(4))
        .map(|_| InnerInstructions {
            index: if r.one_in(50) {
                outer.len() as u32
            } else {
                r.below(outer.len().max(1) as u64) as u32
            },
            instructions: (0..r.below(4))
                .map(|_| {
                    let ix = instruction(r);
                    InnerInstruction {
                        program_id_index: ix.program_id_index,
                        accounts: ix.accounts,
                        data: ix.data,
                        stack_height: r.maybe(|r| r.below(5) as u32),
                    }
                })
                .collect(),
        })
        .collect();
    let message = Message {
        header: (!r.one_in(100)).then(|| MessageHeader {
            num_required_signatures: signers,
            num_readonly_signed_accounts: r.below(u64::from(signers) + 1) as u32,
            num_readonly_unsigned_accounts: r.below(u64::from(statics - signers.min(statics)) + 1)
                as u32,
        }),
        account_keys: (0..statics).map(|_| r.address()).collect(),
        recent_blockhash: r.bytes(32),
        instructions: outer,
        versioned: r.one_in(2),
        address_table_lookups: vec![MessageAddressTableLookup {
            account_key: r.bytes(32),
            writable_indexes: vec![1],
            readonly_indexes: vec![2],
        }],
        config: None,
    };
    let meta = TransactionStatusMeta {
        err: r.one_in(3).then(|| TransactionError { err: r.bytes(4) }),
        fee: r.number(),
        pre_balances: (0..keys).map(|_| r.number()).collect(),
        post_balances: (0..keys).map(|_| r.number()).collect(),
        inner_instructions: groups,
        inner_instructions_none: false,
        log_messages: vec!["Program log: made-up".to_string()],
        log_messages_none: false,
        pre_token_balances: (0..r.below(4)).map(|_| token_balance(r, keys)).collect(),
        post_token_balances: (0..r.below(4)).map(|_| token_balance(r, keys)).collect(),
        rewards: Vec::new(),
        loaded_writable_addresses: (0..loaded[0]).map(|_| r.address()).collect(),
        loaded_readonly_addresses: (0..loaded[1]).map(|_| r.address()).collect(),
        return_data: None,
        return_data_none: true,
        compute_units_consumed: r.maybe(|r| r.below(1_400_000)),
        cost_units: None,
    };
    SubscribeUpdateTransaction {
        transaction: (!r.one_in(100)).then(|| SubscribeUpdateTransactionInfo {
            signature: if r.one_in(100) {
                r.bytes(63)
            } else {
                r.bytes(64)
            },
            is_vote: false,
            transaction: (!r.one_in(100)).then(|| Transaction {
                signatures: vec![r.bytes(64)],
                message: (!r.one_in(100)).then_some(message),
            }),
            meta: (!r.one_in(100)).then_some(meta),
            index: if r.one_in(100) {
                1 << 33
            } else {
                r.below(5_000)
            },
        }),
        slot: r.number(),
        bank_id: r.number(),
    }
}

/// One random update of any kind.
fn random_update(r: &mut Rng) -> SubscribeUpdate {
    let kind = match r.below(12) {
        0..=2 => UpdateOneof::Account(SubscribeUpdateAccount {
            account: (!r.one_in(100)).then(|| SubscribeUpdateAccountInfo {
                pubkey: r.address(),
                lamports: r.number(),
                owner: r.address(),
                executable: r.one_in(10),
                rent_epoch: r.number(),
                data: r.some_bytes(2_000),
                write_version: r.number(),
                txn_signature: r.maybe(|r| {
                    if r.one_in(50) {
                        r.bytes(20)
                    } else {
                        r.bytes(64)
                    }
                }),
            }),
            slot: r.number(),
            is_startup: false,
            bank_id: r.maybe(|r| r.number()),
        }),
        3..=4 => UpdateOneof::Slot(SubscribeUpdateSlot {
            slot: r.number(),
            parent: r.maybe(|r| r.number()),
            status: r.below(9) as i32,
            dead_error: r.one_in(5).then(|| "made-up".to_string()),
            bank_id: r.maybe(|r| r.number()),
        }),
        5..=6 => UpdateOneof::Transaction(random_transaction(r)),
        7 => UpdateOneof::BlockMeta(SubscribeUpdateBlockMeta {
            slot: r.number(),
            blockhash: r.text(),
            rewards: None,
            block_time: r.maybe(|r| UnixTimestamp {
                timestamp: r.next() as i64,
            }),
            block_height: r.maybe(|r| BlockHeight {
                block_height: r.number(),
            }),
            parent_slot: r.number(),
            parent_blockhash: r.text(),
            executed_transaction_count: r.number(),
            entries_count: r.number(),
            bank_id: r.number(),
        }),
        8 => UpdateOneof::Ping(SubscribeUpdatePing {}),
        9 => UpdateOneof::Pong(SubscribeUpdatePong {
            id: r.next() as i32,
        }),
        10 => UpdateOneof::Entry(SubscribeUpdateEntry {
            slot: r.number(),
            index: r.number(),
            num_hashes: r.number(),
            hash: r.bytes(32),
            executed_transaction_count: r.number(),
            starting_transaction_index: r.number(),
            bank_id: r.number(),
        }),
        _ => match r.below(2) {
            0 => UpdateOneof::Block(SubscribeUpdateBlock {
                slot: r.number(),
                blockhash: r.text(),
                ..Default::default()
            }),
            _ => UpdateOneof::TransactionStatus(SubscribeUpdateTransactionStatus {
                slot: r.number(),
                signature: r.bytes(64),
                ..Default::default()
            }),
        },
    };
    SubscribeUpdate {
        // Names of any filter, and of filters by key with their number.
        filters: (0..r.below(3))
            .map(|i| match r.below(3) {
                0 => format!("keys{}", r.below(40)),
                _ => format!("filter{i}"),
            })
            .collect(),
        update_oneof: (!r.one_in(200)).then_some(kind),
        created_at: r.maybe(|r| Timestamp {
            seconds: r.below(1 << 40) as i64,
            nanos: r.below(1_000_000_000) as i32,
        }),
    }
}

/// The feed reads `bytes` as the published types decode them.
/// The feed reads `bytes` as the published types decode them, or
/// refuses them where they refuse them: whether it read them.
fn same(bytes: &[u8]) -> Result<bool, String> {
    let ours = read(bytes).ok();
    let want = match SubscribeUpdate::decode(bytes) {
        Ok(theirs) => expected(&theirs),
        Err(_) if ours.is_none() => return Ok(false),
        Err(e) => return Err(format!("they refuse it ({e}), the feed reads {ours:?}")),
    };
    if ours != want {
        return Err(format!("ours {ours:?}\n  theirs {want:?}"));
    }
    Ok(want.is_some())
}

/// **Random messages built with the published types decode
/// identically**: 20,000 updates of every kind, a few with a field that
/// does not read, and a field of a later version after some.
#[test]
fn random_updates_read_as_the_published_types_decode_them() {
    let mut r = Rng(0x5eed_f00d_cafe_b0b1);
    let mut kinds: HashMap<&'static str, (u32, u32)> = HashMap::new();
    for i in 0..20_000 {
        let u = random_update(&mut r);
        let kind = match &u.update_oneof {
            Some(UpdateOneof::Account(_)) => "account",
            Some(UpdateOneof::Slot(_)) => "slot",
            Some(UpdateOneof::Transaction(_)) => "transaction",
            Some(UpdateOneof::BlockMeta(_)) => "block meta",
            Some(UpdateOneof::Ping(_)) => "ping",
            Some(UpdateOneof::Pong(_)) => "pong",
            _ => "other",
        };
        let mut bytes = u.encode_to_vec();
        if r.one_in(5) {
            // A field number this version does not know, of each type.
            bytes.extend([0x98, 0x06, 0x01, 0x9a, 0x06, 0x02, 0x01, 0x02]);
        }
        let read = same(&bytes).unwrap_or_else(|e| panic!("update {i}: {e}"));
        let k = kinds.entry(kind).or_default();
        if read {
            k.0 += 1;
        } else {
            k.1 += 1;
        }
    }
    eprintln!("read, refused: {kinds:?}");
    // Every kind both read and, where it can be, refused.
    for kind in [
        "account",
        "slot",
        "transaction",
        "block meta",
        "ping",
        "pong",
        "other",
    ] {
        let (read, _) = kinds[kind];
        assert!(read > 100, "{kind}: {read} read");
    }
    for kind in ["account", "transaction", "block meta"] {
        assert!(kinds[kind].1 > 0, "{kind}: none refused");
    }
}

fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

/// The message fields of the types the feed reads, by field number:
/// the type of each, and whether it is singular (given twice, it is the
/// two merged) or repeated (given twice, two of it).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ty {
    Update,
    Account,
    Info,
    Tx,
    TxInfo,
    Transaction,
    Message,
    Meta,
    Inner,
    Balance,
    BlockMeta,
    Leaf,
}

fn child(t: Ty, field: u32) -> Option<(Ty, bool)> {
    use Ty::*;
    Some(match (t, field) {
        (Update, 2) => (Account, true),
        (Update, 3 | 6 | 9) => (Leaf, true),
        (Update, 4) => (Tx, true),
        (Update, 7) => (BlockMeta, true),
        (Account, 1) => (Info, true),
        (Tx, 1) => (TxInfo, true),
        (TxInfo, 3) => (Transaction, true),
        (TxInfo, 4) => (Meta, true),
        (Transaction, 2) => (Message, true),
        (Message, 1) => (Leaf, true),
        (Message, 4) => (Leaf, false),
        (Meta, 1) => (Leaf, true),
        (Meta, 5) => (Inner, false),
        (Meta, 7 | 8) => (Balance, false),
        (Inner, 2) => (Leaf, false),
        (Balance, 3) => (Leaf, true),
        (BlockMeta, 4 | 5) => (Leaf, true),
        _ => return None,
    })
}

/// The fields of a message the published types wrote: each its number,
/// its wire type, its value (a length-delimited one's content) and its
/// whole bytes.
fn fields(buf: &[u8]) -> Vec<(u32, u64, &[u8], &[u8])> {
    let varint = |at: &mut usize| {
        let mut v = 0u64;
        for i in 0..10 {
            let b = buf[*at];
            *at += 1;
            v |= u64::from(b & 0x7f) << (7 * i);
            if b < 0x80 {
                break;
            }
        }
        v
    };
    let mut out = Vec::new();
    let mut at = 0;
    while at < buf.len() {
        let start = at;
        let key = varint(&mut at);
        let value = match key & 7 {
            0 => {
                let from = at;
                varint(&mut at);
                &buf[from..at]
            }
            1 => {
                at += 8;
                &buf[at - 8..at]
            }
            5 => {
                at += 4;
                &buf[at - 4..at]
            }
            _ => {
                let len = varint(&mut at) as usize;
                at += len;
                &buf[at - len..at]
            }
        };
        out.push(((key >> 3) as u32, key & 7, value, &buf[start..at]));
    }
    out
}

fn put(out: &mut Vec<u8>, v: u64) {
    dad_source_yellowstone::proto::put_varint(out, v);
}

fn delimited(out: &mut Vec<u8>, number: u32, content: &[u8]) {
    put(out, u64::from(number) << 3 | 2);
    put(out, content.len() as u64);
    out.extend_from_slice(content);
}

/// A field no type of the protocol defines, of a random wire type: a
/// varint, eight bytes, four bytes, bytes, or a group with fields and
/// now and then a group inside it.
fn unknown(r: &mut Rng, out: &mut Vec<u8>, depth: u32) {
    let number = 100 + r.below(20);
    match r.below(5) {
        0 => {
            put(out, number << 3);
            put(out, r.next());
        }
        1 => {
            put(out, number << 3 | 1);
            out.extend(r.bytes(8));
        }
        2 => {
            put(out, number << 3 | 5);
            out.extend(r.bytes(4));
        }
        3 => {
            let b = r.some_bytes(12);
            delimited(out, number as u32, &b);
        }
        _ => {
            put(out, number << 3 | 3);
            for _ in 0..r.below(3) {
                if depth < 2 && r.one_in(3) {
                    unknown(r, out, depth + 1);
                } else {
                    put(out, (130 + r.below(5)) << 3);
                    put(out, r.below(1_000));
                }
            }
            put(out, number << 3 | 4);
        }
    }
}

/// What a mutation did, to count.
#[derive(Debug, Default)]
struct Done {
    unknown: u32,
    twice: u32,
    halves: u32,
    cut: u32,
}

/// **The bytes of a message of type `t`, mutated** as the published
/// types read the same: unknown fields of every wire type between and
/// after its fields, nested too; a singular message field given in two
/// halves or twice; now and then a nested message cut short, its
/// length kept true. Its fields' boundaries, to cut it in halves.
fn mutate(t: Ty, buf: &[u8], r: &mut Rng, done: &mut Done) -> (Vec<u8>, Vec<usize>) {
    let mut out = Vec::new();
    let mut bounds = Vec::new();
    for (number, wire, value, whole) in fields(buf) {
        if r.one_in(8) {
            unknown(r, &mut out, 0);
            done.unknown += 1;
            bounds.push(out.len());
        }
        match child(t, number).filter(|_| wire == 2) {
            Some((ty, singular)) => {
                let (mut inner, at) = mutate(ty, value, r, done);
                if r.one_in(60) && !inner.is_empty() {
                    let k = 1 + r.below(inner.len().min(3) as u64) as usize;
                    inner.truncate(inner.len() - k);
                    done.cut += 1;
                    delimited(&mut out, number, &inner);
                } else if singular && r.one_in(6) && !at.is_empty() {
                    let split = at[r.below(at.len() as u64) as usize];
                    delimited(&mut out, number, &inner[..split]);
                    delimited(&mut out, number, &inner[split..]);
                    done.halves += 1;
                } else if singular && r.one_in(20) {
                    delimited(&mut out, number, &inner);
                    delimited(&mut out, number, &inner);
                    done.twice += 1;
                } else {
                    delimited(&mut out, number, &inner);
                }
            }
            None => out.extend_from_slice(whole),
        }
        bounds.push(out.len());
    }
    if r.one_in(6) {
        unknown(r, &mut out, 0);
        done.unknown += 1;
        bounds.push(out.len());
    }
    bounds.pop();
    (out, bounds)
}

/// **What the published types read the same, the feed reads the same**:
/// the random updates of the test above, mutated: unknown fields of
/// every wire type, nested, groups among them; singular message fields
/// given in halves or twice, merged; nested messages cut short. Each is
/// read as they decode it, or refused where they refuse it.
#[test]
fn mutated_updates_read_or_are_refused_as_the_published_types_do() {
    let mut r = Rng(0x0dd5_eed5_1234_5678);
    let mut done = Done::default();
    let (mut read, mut refused) = (0u32, 0u32);
    for i in 0..20_000 {
        let u = random_update(&mut r);
        let (bytes, _) = mutate(Ty::Update, &u.encode_to_vec(), &mut r, &mut done);
        if same(&bytes).unwrap_or_else(|e| panic!("update {i}: {e}")) {
            read += 1;
        } else {
            refused += 1;
        }
    }
    eprintln!("read {read}, refused {refused}; {done:?}");
    assert!(read > 10_000 && refused > 100);
    assert!(done.unknown > 1_000 && done.halves > 500 && done.twice > 100 && done.cut > 100);
}

/// **The requests the feed writes** decode with the published types as
/// the requests they mean: the subscription, filters, merged or not, and
/// a ping.
#[test]
fn the_requests_decode_as_the_published_types_mean_them() {
    let want = Want {
        owners: vec![
            OwnerFilter {
                owner: key(1),
                prefix: vec![7, 7],
                len: Some(165),
                at: None,
            },
            OwnerFilter {
                owner: key(2),
                prefix: Vec::new(),
                len: None,
                at: None,
            },
        ],
        keys: vec![key(3), key(4)],
        programs: vec![key(5)],
    };
    let text = |a: &Address| a.to_string();
    let slots = HashMap::from([(
        "slots".to_string(),
        SubscribeRequestFilterSlots {
            filter_by_commitment: Some(false),
            interslot_updates: Some(true),
        },
    )]);
    // The filter by key is named with the subscription's number.
    let keys = (
        "keys7".to_string(),
        SubscribeRequestFilterAccounts {
            account: vec![text(&key(3)), text(&key(4))],
            ..Default::default()
        },
    );
    let f = fit(&want, 1_000, 8, &[]);
    let got =
        SubscribeRequest::decode(subscribe(&f, 7, 8, true, true).as_slice()).expect("it decodes");
    let meant = SubscribeRequest {
        accounts: HashMap::from([
            (
                "owner0".to_string(),
                SubscribeRequestFilterAccounts {
                    owner: vec![text(&key(1))],
                    filters: vec![
                        SubscribeRequestFilterAccountsFilter {
                            filter: Some(Filter::Memcmp(
                                SubscribeRequestFilterAccountsFilterMemcmp {
                                    offset: 0,
                                    data: Some(Data::Bytes(vec![7, 7])),
                                },
                            )),
                        },
                        SubscribeRequestFilterAccountsFilter {
                            filter: Some(Filter::Datasize(165)),
                        },
                    ],
                    ..Default::default()
                },
            ),
            (
                "owner1".to_string(),
                SubscribeRequestFilterAccounts {
                    owner: vec![text(&key(2))],
                    ..Default::default()
                },
            ),
            keys.clone(),
        ]),
        slots: slots.clone(),
        transactions: HashMap::from([(
            "programs".to_string(),
            SubscribeRequestFilterTransactions {
                vote: Some(false),
                failed: Some(false),
                account_include: vec![text(&key(5))],
                ..Default::default()
            },
        )]),
        blocks_meta: HashMap::from([("meta".to_string(), SubscribeRequestFilterBlocksMeta {})]),
        commitment: Some(CommitmentLevel::Processed as i32),
        ..Default::default()
    };
    assert_eq!(got, meant);

    // One owner filter: both owners in it, no bytes; no transactions or
    // block meta where the provider has none.
    let f = fit(&want, 1_000, 1, &[]);
    let got =
        SubscribeRequest::decode(subscribe(&f, 7, 1, false, false).as_slice()).expect("decodes");
    let meant = SubscribeRequest {
        accounts: HashMap::from([
            (
                "owners".to_string(),
                SubscribeRequestFilterAccounts {
                    owner: vec![text(&key(1)), text(&key(2))],
                    ..Default::default()
                },
            ),
            keys,
        ]),
        slots,
        commitment: Some(CommitmentLevel::Processed as i32),
        ..Default::default()
    };
    assert_eq!(got, meant);

    assert_eq!(
        SubscribeRequest::decode(ping(7).as_slice()).expect("it decodes"),
        SubscribeRequest {
            ping: Some(SubscribeRequestPing { id: 7 }),
            ..Default::default()
        }
    );
}

/// **Every frame of the recordings given** reads as the published types
/// decode it, on the recordings named in `DAD_YELLOWSTONE_RECORDINGS`; without them it runs nothing, and says
/// so.
#[test]
fn every_recorded_frame_reads_as_the_published_types_decode_it() {
    let Some(folder) = std::env::var_os(RECORDINGS) else {
        eprintln!("skipped: {RECORDINGS} is not set; no recording to read");
        return;
    };
    let folder = Path::new(&folder);
    let mut files: Vec<_> = std::fs::read_dir(folder)
        .unwrap_or_else(|e| panic!("{}: {e}", folder.display()))
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        .collect();
    files.sort();
    let mut frames = 0u64;
    let mut read = 0u64;
    for file in &files {
        let recording = Recording::open(file).unwrap_or_else(|e| panic!("{e:?}"));
        for record in recording.records() {
            if let Record::Frame(f) = record {
                frames += 1;
                if same(&f.bytes)
                    .unwrap_or_else(|e| panic!("{}, frame {frames}: {e}", file.display()))
                {
                    read += 1;
                }
            }
        }
    }
    eprintln!("{} recordings, {frames} frames, {read} read", files.len());
    assert!(frames > 0, "no frame in {}", folder.display());
}
