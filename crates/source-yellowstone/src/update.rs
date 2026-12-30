//! **The updates the feed reads**, from a `SubscribeUpdate`'s bytes, in
//! place: six kinds (an account, a slot, a transaction, a block's meta, a
//! ping and a pong); every other kind is [`Update::Other`]. An account's
//! data is copied once, into the `Arc<[u8]>` the router keeps; nothing
//! else of a frame is copied but the few lists a transaction carries.
//!
//! What a field the protocol defines as absent means is what the
//! published types read: a number left out is 0, a message left out is
//! none. But an address, a signature or a hash that is not its length,
//! a text that is not one, and a transaction without its message, its
//! header or its meta do not read: no default stands for them.

use std::sync::Arc;

use dad_source::{AccountWrite, BalanceWrite, Gap, GapCause, IxSeen, TxSeen, WriteOrder};
use dad_venue::Address;

use crate::proto::{count, Fields, Unreadable, Value};

/// A slot's status, as the protocol numbers them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Status {
    Processed,
    Confirmed,
    Finalized,
    FirstShredReceived,
    Completed,
    CreatedBank,
    Dead,
    /// A number this protocol's version does not define.
    Unknown(i32),
}

impl Status {
    pub fn from_number(n: i32) -> Status {
        match n {
            0 => Status::Processed,
            1 => Status::Confirmed,
            2 => Status::Finalized,
            3 => Status::FirstShredReceived,
            4 => Status::Completed,
            5 => Status::CreatedBank,
            6 => Status::Dead,
            n => Status::Unknown(n),
        }
    }
}

/// An account written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AccountUpdate {
    /// Its order is not known here: it is of the session it came in.
    pub write: AccountWrite,
    /// The provider's counter of writes; 0 where it gives none.
    pub write_version: u64,
    /// The account as it was when the session began (`is_startup`), at the
    /// slot of its last write, however old: no news of the tip.
    pub startup: bool,
    /// The number of the subscription whose filter of accounts by key
    /// matched it ([`crate::request::keys_filter`]), where the update
    /// names one: the provider had applied that subscription when it
    /// made the update.
    pub keys: Option<u64>,
}

/// A slot's news.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SlotUpdate {
    pub slot: u64,
    pub parent: Option<u64>,
    pub status: Status,
}

/// A block's meta.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BlockMeta {
    pub slot: u64,
    pub blockhash: [u8; 32],
    pub height: Option<u64>,
    pub unix_timestamp: Option<i64>,
}

/// One update of the stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Update {
    Account(AccountUpdate),
    Slot(SlotUpdate),
    Transaction(TxSeen),
    Block(BlockMeta),
    /// The server asks whether the client is there.
    Ping,
    /// A Ping with an in-band notice of slots the provider lost.
    Gap(Gap),
    /// The answer to a client's ping, with its id.
    Pong(i32),
    /// A kind the feed does not read (blocks, entries, statuses of
    /// transactions, footers), or none.
    Other,
}

fn address(b: &[u8], what: &'static str) -> Result<Address, Unreadable> {
    Address::try_from(b).map_err(|_| Unreadable(what))
}

fn address_text(v: &str, what: &'static str) -> Result<Address, Unreadable> {
    Address::try_from(v).map_err(|_| Unreadable(what))
}

/// The most keys a transaction names: its instructions name a key by
/// one byte.
pub const KEYS_MOST: usize = 256;
/// The most instructions, top-level and inner, a transaction is read
/// with. The runtime runs 64 at most today; this leaves room for that to
/// grow, and no frame makes a list longer.
pub const INSTRUCTIONS_MOST: usize = 1_024;

/// **A message field given once or more**: the published types merge
/// the occurrences of a singular message field, each read on its own and
/// then merged, which is reading their bytes one after another once each
/// reads. Given once, it is that one's bytes, read in place; given again,
/// each occurrence must read on its own, and they are gathered.
#[derive(Default)]
struct Merged<'a> {
    one: Option<&'a [u8]>,
    many: Option<Vec<u8>>,
}

impl<'a> Merged<'a> {
    fn add(&mut self, b: &'a [u8]) -> Result<(), Unreadable> {
        match (&mut self.many, self.one) {
            (Some(all), _) => {
                whole(b)?;
                all.extend_from_slice(b);
            }
            (None, None) => self.one = Some(b),
            (None, Some(first)) => {
                whole(first)?;
                whole(b)?;
                let mut all = Vec::with_capacity(first.len() + b.len());
                all.extend_from_slice(first);
                all.extend_from_slice(b);
                self.many = Some(all);
            }
        }
        Ok(())
    }

    fn get(&self) -> Option<&[u8]> {
        self.many.as_deref().or(self.one)
    }
}

/// A message's fields read to its end, none kept: a part the feed does
/// not read but whose bytes must read, as the published types read them.
fn whole(buf: &[u8]) -> Result<(), Unreadable> {
    let mut fields = Fields::new(buf);
    while fields.next()?.is_some() {}
    Ok(())
}

/// **Reads one update** from the bytes of a `SubscribeUpdate`.
pub fn read(frame: &[u8]) -> Result<Update, Unreadable> {
    let mut fields = Fields::new(frame);
    // The update's kind, and its bytes: a kind given again is merged, as
    // the published types merge it; another kind replaces it.
    let mut kind = 0;
    let mut body = Merged::default();
    let mut keys = None;
    let mut labels = 0usize;
    let mut label = None;
    while let Some((n, v)) = fields.next()? {
        match n {
            // The names of the filters that matched: the one of accounts
            // by key says which subscription the provider had applied.
            1 => {
                labels += 1;
                if let Ok(name) = v.bytes() {
                    label = Some(name);
                    keys = crate::request::keys_number(name).or(keys);
                }
            }
            2..=10 | 12 | 13 => {
                let b = v.bytes()?;
                if n != kind {
                    kind = n;
                    body = Merged::default();
                }
                body.add(b)?;
            }
            // The time it was made, and fields of later versions.
            _ => {}
        }
    }
    let Some(body) = body.get() else {
        return Ok(Update::Other);
    };
    Ok(match kind {
        2 => Update::Account(AccountUpdate {
            keys,
            ..account(body)?
        }),
        3 => Update::Slot(slot(body)?),
        4 => Update::Transaction(transaction(body)?),
        6 => {
            whole(body)?;
            if labels == 1 {
                label.and_then(gap_notice).map_or(Update::Ping, Update::Gap)
            } else {
                Update::Ping
            }
        }
        7 => Update::Block(block_meta(body)?),
        9 => Update::Pong(pong(body)?),
        // Blocks, entries, statuses of transactions, footers: not read.
        _ => Update::Other,
    })
}

// This adapter subscribes at processed. The first slot of the provider's
// interval is inclusive, unlike `Gap::last`. A hole of the transactions
// (`dad-tx-gap`, on a stream that asks for them) is one of the router's
// too: the balances of the vaults it follows come with them, and the
// repair reads the hole's blocks again.
fn gap_notice(label: &[u8]) -> Option<Gap> {
    let label = std::str::from_utf8(label).ok()?;
    let rest = label
        .strip_prefix("dad-gap:processed:")
        .or_else(|| label.strip_prefix("dad-tx-gap:processed:"))?;
    let (first, resume) = rest.split_once(':')?;
    if ![first, resume]
        .into_iter()
        .all(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let first = first.parse::<u64>().ok()?;
    let resume = resume.parse::<u64>().ok()?;
    (first <= resume).then_some(Gap {
        last: first.saturating_sub(1),
        resume,
        cause: GapCause::Announced,
    })
}

fn account(buf: &[u8]) -> Result<AccountUpdate, Unreadable> {
    let mut info = Merged::default();
    let (mut slot, mut startup) = (0, false);
    let mut fields = Fields::new(buf);
    while let Some((n, v)) = fields.next()? {
        match n {
            1 => info.add(v.bytes()?)?,
            2 => slot = v.u64()?,
            3 => startup = v.u64()? != 0,
            _ => {}
        }
    }
    let info = info
        .get()
        .ok_or(Unreadable("an account update without its account"))?;
    let (mut key, mut owner, mut signature) = (None, None, None);
    let (mut lamports, mut write_version) = (0, 0);
    let mut data: &[u8] = &[];
    let mut fields = Fields::new(info);
    while let Some((n, v)) = fields.next()? {
        match n {
            1 => key = Some(v.bytes()?),
            2 => lamports = v.u64()?,
            3 => owner = Some(v.bytes()?),
            6 => data = v.bytes()?,
            7 => write_version = v.u64()?,
            8 => signature = Some(v.bytes()?),
            _ => {}
        }
    }
    let cause = match signature {
        None => None,
        Some(s) if s.len() == 64 => {
            let mut first = [0; 8];
            first.copy_from_slice(&s[..8]);
            Some(first)
        }
        Some(_) => return Err(Unreadable("a write's signature that is not 64 bytes")),
    };
    Ok(AccountUpdate {
        write: AccountWrite {
            key: address(key.unwrap_or_default(), "an account's address")?,
            owner: address(owner.unwrap_or_default(), "an account's owner")?,
            lamports,
            data: Arc::from(data),
            slot,
            order: WriteOrder::UNKNOWN,
            cause,
        },
        write_version,
        startup,
        keys: None,
    })
}

fn slot(buf: &[u8]) -> Result<SlotUpdate, Unreadable> {
    let mut s = SlotUpdate {
        slot: 0,
        parent: None,
        status: Status::Processed,
    };
    let mut fields = Fields::new(buf);
    while let Some((n, v)) = fields.next()? {
        match n {
            1 => s.slot = v.u64()?,
            2 => s.parent = Some(v.u64()?),
            3 => s.status = Status::from_number(v.i32()?),
            _ => {}
        }
    }
    Ok(s)
}

fn pong(buf: &[u8]) -> Result<i32, Unreadable> {
    let mut id = 0;
    let mut fields = Fields::new(buf);
    while let Some((n, v)) = fields.next()? {
        if n == 1 {
            id = v.i32()?;
        }
    }
    Ok(id)
}

fn block_meta(buf: &[u8]) -> Result<BlockMeta, Unreadable> {
    let (mut slot, mut hash) = (0, "");
    let (mut time, mut height) = (Merged::default(), Merged::default());
    let mut fields = Fields::new(buf);
    while let Some((n, v)) = fields.next()? {
        match n {
            1 => slot = v.u64()?,
            2 => hash = v.str()?,
            4 => time.add(v.bytes()?)?,
            5 => height.add(v.bytes()?)?,
            _ => {}
        }
    }
    Ok(BlockMeta {
        slot,
        blockhash: address_text(hash, "a block's hash")?.to_bytes(),
        height: height.get().map(|b| one(b, |v| v.u64())).transpose()?,
        unix_timestamp: time.get().map(|b| one(b, |v| v.i64())).transpose()?,
    })
}

/// The field 1 of a message of one number; 0 where it is left out.
fn one<T: Default>(
    buf: &[u8],
    read: impl Fn(Value<'_>) -> Result<T, Unreadable>,
) -> Result<T, Unreadable> {
    let mut out = T::default();
    let mut fields = Fields::new(buf);
    while let Some((n, v)) = fields.next()? {
        if n == 1 {
            out = read(v)?;
        }
    }
    Ok(out)
}

fn transaction(buf: &[u8]) -> Result<TxSeen, Unreadable> {
    let mut info = Merged::default();
    let mut slot = 0;
    let mut fields = Fields::new(buf);
    while let Some((n, v)) = fields.next()? {
        match n {
            1 => info.add(v.bytes()?)?,
            2 => slot = v.u64()?,
            _ => {}
        }
    }
    let info = info
        .get()
        .ok_or(Unreadable("a transaction update without its transaction"))?;
    let (mut signature, mut index) = (None, 0);
    let (mut body, mut meta) = (Merged::default(), Merged::default());
    let mut fields = Fields::new(info);
    while let Some((n, v)) = fields.next()? {
        match n {
            1 => signature = Some(v.bytes()?),
            3 => body.add(v.bytes()?)?,
            4 => meta.add(v.bytes()?)?,
            5 => index = v.u64()?,
            _ => {}
        }
    }
    let body = body
        .get()
        .ok_or(Unreadable("a transaction without its body"))?;
    let mut message = Merged::default();
    let mut fields = Fields::new(body);
    while let Some((n, v)) = fields.next()? {
        if n == 2 {
            message.add(v.bytes()?)?;
        }
    }
    let signature: [u8; 64] = signature
        .unwrap_or_default()
        .try_into()
        .map_err(|_| Unreadable("a transaction's signature that is not 64 bytes"))?;
    let index = u32::try_from(index).map_err(|_| Unreadable("a transaction's place past 2^32"))?;
    seen(
        Tx {
            signature,
            slot,
            index,
        },
        message
            .get()
            .ok_or(Unreadable("a transaction without its message"))?,
        meta.get()
            .ok_or(Unreadable("a transaction without its meta"))?,
    )
}

/// A message's header: signatures, read-only signed, read-only unsigned.
fn header(buf: &[u8]) -> Result<[u32; 3], Unreadable> {
    let mut h = [0; 3];
    let mut fields = Fields::new(buf);
    while let Some((n, v)) = fields.next()? {
        if (1..=3).contains(&n) {
            h[n as usize - 1] = v.u32()?;
        }
    }
    Ok(h)
}

/// An instruction: its program's place, its accounts, its data, and how
/// deep it ran where given.
struct Ix<'a> {
    program: u8,
    accounts: &'a [u8],
    data: &'a [u8],
    height: Option<u32>,
}

fn instruction(buf: &[u8]) -> Result<Ix<'_>, Unreadable> {
    let (mut program, mut accounts, mut data, mut height): (u32, &[u8], &[u8], _) =
        (0, &[], &[], None);
    let mut fields = Fields::new(buf);
    while let Some((n, v)) = fields.next()? {
        match n {
            1 => program = v.u32()?,
            2 => accounts = v.bytes()?,
            3 => data = v.bytes()?,
            4 => height = Some(v.u32()?),
            _ => {}
        }
    }
    let program = u8::try_from(program).map_err(|_| Unreadable("a program's place past 255"))?;
    Ok(Ix {
        program,
        accounts,
        data,
        height,
    })
}

/// A token balance: the place of its account, its mint, wallet and
/// program, and its amount.
fn balance(buf: &[u8]) -> Result<(u32, [&str; 3], u64), Unreadable> {
    let (mut at, mut mint, mut wallet, mut program) = (0, "", "", "");
    let mut amount = Merged::default();
    let mut fields = Fields::new(buf);
    while let Some((n, v)) = fields.next()? {
        match n {
            1 => at = v.u32()?,
            2 => mint = v.str()?,
            3 => amount.add(v.bytes()?)?,
            4 => wallet = v.str()?,
            5 => program = v.str()?,
            _ => {}
        }
    }
    let amount = amount
        .get()
        .ok_or(Unreadable("a token balance without its amount"))?;
    let mut text = "";
    let mut inner = Fields::new(amount);
    while let Some((n, v)) = inner.next()? {
        if n == 3 {
            text = v.str()?;
        }
    }
    let amount = text
        .parse::<u64>()
        .map_err(|_| Unreadable("a token amount that is not a number"))?;
    Ok((at, [mint, wallet, program], amount))
}

/// What a meta holds that is read after its pass: the inner
/// instructions of each top-level one, the balances before and after,
/// and the keys loaded, which come after the message's own.
enum Beside<'a> {
    Inner(u32, &'a [u8]),
    Before(u32, u64),
    After(&'a [u8]),
    Writable(&'a [u8]),
    ReadOnly(&'a [u8]),
}

/// Addresses written as text, each read once: a transaction's balances
/// name the same wallet and program again and again.
struct Texts<'a> {
    held: [(&'a str, Address); 8],
    len: usize,
}

impl<'a> Texts<'a> {
    fn new() -> Texts<'a> {
        Texts {
            held: [("", Address::new_from_array([0; 32])); 8],
            len: 0,
        }
    }

    fn address(&mut self, text: &'a str, what: &'static str) -> Result<Address, Unreadable> {
        if let Some((_, a)) = self.held[..self.len].iter().find(|(t, _)| *t == text) {
            return Ok(*a);
        }
        let a = address_text(text, what)?;
        let at = self.len % self.held.len();
        self.held[at] = (text, a);
        self.len = (self.len + 1).min(self.held.len());
        Ok(a)
    }
}

/// What a transaction's update says of it beside its message and meta.
struct Tx {
    signature: [u8; 64],
    slot: u64,
    index: u32,
}

fn seen(tx: Tx, message: &[u8], meta: &[u8]) -> Result<TxSeen, Unreadable> {
    let [statics, outer] = count(message, [2, 4])?;
    let [writable_loaded, read_loaded, groups, before, after] = count(meta, [12, 13, 5, 7, 8])?;
    let keys_len = statics + writable_loaded + read_loaded;
    if keys_len > KEYS_MOST {
        return Err(Unreadable("a transaction of more than 256 keys"));
    }
    if outer > INSTRUCTIONS_MOST || groups > INSTRUCTIONS_MOST {
        return Err(Unreadable(
            "a transaction of more instructions than one holds",
        ));
    }
    if before > KEYS_MOST || after > KEYS_MOST {
        return Err(Unreadable(
            "more token balances than a transaction has keys",
        ));
    }

    // The meta first: what the message's instructions are read with.
    let mut ok = true;
    let mut inner_count = 0usize;
    let mut beside = Vec::with_capacity(groups + before + after + writable_loaded + read_loaded);
    let mut fields = Fields::new(meta);
    while let Some((n, v)) = fields.next()? {
        match n {
            1 => {
                whole(v.bytes()?)?;
                ok = false;
            }
            5 => {
                let group = v.bytes()?;
                let mut at = 0;
                let mut inner = Fields::new(group);
                while let Some((n, v)) = inner.next()? {
                    match n {
                        1 => at = v.u32()?,
                        2 => inner_count += 1,
                        _ => {}
                    }
                }
                if at as usize >= outer {
                    return Err(Unreadable("inner instructions of no instruction"));
                }
                beside.push(Beside::Inner(at, group));
            }
            7 => {
                let (at, _, amount) = balance(v.bytes()?)?;
                beside.push(Beside::Before(at, amount));
            }
            8 => beside.push(Beside::After(v.bytes()?)),
            12 => beside.push(Beside::Writable(v.bytes()?)),
            13 => beside.push(Beside::ReadOnly(v.bytes()?)),
            _ => {}
        }
    }
    if outer + inner_count > INSTRUCTIONS_MOST {
        return Err(Unreadable(
            "a transaction of more instructions than one holds",
        ));
    }

    // The message: its header, its keys, and each top-level instruction
    // then the inner ones it called, in the order the meta lists them.
    let mut keys = Vec::with_capacity(keys_len);
    let mut head = Merged::default();
    let mut instructions = Vec::with_capacity(outer + inner_count);
    let mut place = 0u16;
    let mut fields = Fields::new(message);
    while let Some((n, v)) = fields.next()? {
        match n {
            1 => head.add(v.bytes()?)?,
            2 => keys.push(address(v.bytes()?, "a transaction's key")?),
            4 => {
                let ix = instruction(v.bytes()?)?;
                instructions.push(IxSeen {
                    program: ix.program,
                    accounts: ix.accounts.to_vec(),
                    data: ix.data.to_vec(),
                    outer: place,
                    inner: None,
                    stack_height: None,
                });
                let mut j = 0u16;
                for b in &beside {
                    let Beside::Inner(at, group) = b else {
                        continue;
                    };
                    if *at != u32::from(place) {
                        continue;
                    }
                    let mut inner = Fields::new(group);
                    while let Some((n, v)) = inner.next()? {
                        if n != 2 {
                            continue;
                        }
                        let ix = instruction(v.bytes()?)?;
                        instructions.push(IxSeen {
                            program: ix.program,
                            accounts: ix.accounts.to_vec(),
                            data: ix.data.to_vec(),
                            outer: place,
                            inner: Some(j),
                            stack_height: ix.height,
                        });
                        j = j.wrapping_add(1);
                    }
                }
                place = place.wrapping_add(1);
            }
            _ => {}
        }
    }
    let [signers, signed_read, unsigned_read] = header(
        head.get()
            .ok_or(Unreadable("a message without its header"))?,
    )?;
    let (signers, signed_read, unsigned_read) = (
        signers as usize,
        signed_read as usize,
        unsigned_read as usize,
    );
    if signers > statics || signed_read > signers || unsigned_read > statics - signers {
        return Err(Unreadable("a header that does not fit its keys"));
    }
    // The keys loaded: the writable ones, then the read-only.
    for b in &beside {
        if let Beside::Writable(k) = b {
            keys.push(address(k, "a loaded key")?);
        }
    }
    for b in &beside {
        if let Beside::ReadOnly(k) = b {
            keys.push(address(k, "a loaded key")?);
        }
    }
    let mut writable = Vec::with_capacity(keys.len());
    for i in 0..statics {
        writable.push(if i < signers {
            i < signers - signed_read
        } else {
            i < statics - unsigned_read
        });
    }
    writable.extend(std::iter::repeat_n(true, writable_loaded));
    writable.extend(std::iter::repeat_n(false, read_loaded));

    let mut balances = Vec::with_capacity(after);
    let mut texts = Texts::new();
    for b in &beside {
        let Beside::After(b) = b else { continue };
        let (at, [mint, wallet, program], amount) = balance(b)?;
        let account = *keys
            .get(at as usize)
            .ok_or(Unreadable("a token balance of no key"))?;
        let before = beside.iter().find_map(|b| match b {
            Beside::Before(a, amount) if *a == at => Some(*amount),
            _ => None,
        });
        balances.push(BalanceWrite {
            account,
            mint: texts.address(mint, "a token balance's mint")?,
            wallet: texts.address(wallet, "a token balance's wallet")?,
            token_program: texts.address(program, "a token balance's program")?,
            amount,
            before,
            slot: tx.slot,
            tx_index: tx.index,
        });
    }
    Ok(TxSeen {
        signature: tx.signature,
        slot: tx.slot,
        index: tx.index,
        ok,
        keys,
        writable,
        signers: u8::try_from(signers).ok(),
        instructions,
        balances,
    })
}

/// The address of the account an update over the message limit writes,
/// from its first bytes: the update's fields are in their numbers' order,
/// as the published types write them, so the address comes before the
/// data. `None` where those bytes are not an account's update or do not
/// hold its address whole.
pub fn account_key(prefix: &[u8]) -> Option<Address> {
    // Each message on the way is entered though its length may run past
    // the bytes held; the address itself must be whole.
    let mut buf = prefix;
    let mut whole = false;
    for want in [2u32, 1, 1] {
        let mut at = 0;
        loop {
            let key = crate::proto::varint(buf, &mut at).ok()?;
            let (n, wire) = ((key >> 3) as u32, key & 7);
            match wire {
                0 => {
                    crate::proto::varint(buf, &mut at).ok()?;
                }
                1 => at = at.checked_add(8)?,
                5 => at = at.checked_add(4)?,
                2 => {
                    let len = usize::try_from(crate::proto::varint(buf, &mut at).ok()?).ok()?;
                    let end = at.checked_add(len)?;
                    if n == want {
                        whole = end <= buf.len();
                        buf = buf.get(at..end.min(buf.len()))?;
                        break;
                    }
                    at = end;
                }
                _ => return None,
            }
            if at >= buf.len() {
                return None;
            }
        }
    }
    if !whole {
        return None;
    }
    address(buf, "").ok()
}
