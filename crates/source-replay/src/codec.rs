//! The bytes of a record: numbers little-endian, each length before what
//! it counts, each choice a byte. A reading takes exactly what was put, and
//! names the first thing that does not read; it never reads a default for
//! bytes that are not there.

use std::sync::Arc;

use dad_source::{
    Abilities, AccountWrite, BalanceWrite, BlockSeen, Event, Gap, GapCause, IxSeen, Read,
    SessionOpened, SlotSeen, SlotStatus, TxSeen, Why, WriteOrder,
};
use dad_venue::{Account, Address};

/// What did not read, and where in the record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Bad {
    pub at: usize,
    pub what: &'static str,
}

/// Bytes being put.
#[derive(Debug, Default)]
pub(crate) struct Put(pub Vec<u8>);

impl Put {
    pub fn u8(&mut self, v: u8) {
        self.0.push(v);
    }
    pub fn u16(&mut self, v: u16) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u32(&mut self, v: u32) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    pub fn u64(&mut self, v: u64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    pub fn i64(&mut self, v: i64) {
        self.0.extend_from_slice(&v.to_le_bytes());
    }
    pub fn bool(&mut self, v: bool) {
        self.u8(u8::from(v));
    }
    /// A count, which no record of this format is past: a `u32`.
    pub fn len(&mut self, n: usize) {
        self.u32(u32::try_from(n).expect("a record holds fewer than 2^32 of anything"));
    }
    pub fn bytes(&mut self, v: &[u8]) {
        self.len(v.len());
        self.0.extend_from_slice(v);
    }
    pub fn text(&mut self, v: &str) {
        self.bytes(v.as_bytes());
    }
    pub fn key(&mut self, v: &Address) {
        self.0.extend_from_slice(v.as_array());
    }
    pub fn fixed(&mut self, v: &[u8]) {
        self.0.extend_from_slice(v);
    }
    pub fn opt_u64(&mut self, v: Option<u64>) {
        match v {
            None => self.u8(0),
            Some(v) => {
                self.u8(1);
                self.u64(v);
            }
        }
    }
}

/// Bytes being read.
#[derive(Debug)]
pub(crate) struct Take<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Take<'a> {
    pub fn new(bytes: &'a [u8]) -> Take<'a> {
        Take { bytes, at: 0 }
    }

    fn bad<T>(&self, what: &'static str) -> Result<T, Bad> {
        Err(Bad { at: self.at, what })
    }

    pub fn fixed(&mut self, n: usize, what: &'static str) -> Result<&'a [u8], Bad> {
        let Some(out) = self.bytes.get(self.at..self.at.saturating_add(n)) else {
            return self.bad(what);
        };
        self.at += n;
        Ok(out)
    }
    fn array<const N: usize>(&mut self, what: &'static str) -> Result<[u8; N], Bad> {
        let mut out = [0; N];
        out.copy_from_slice(self.fixed(N, what)?);
        Ok(out)
    }
    pub fn u8(&mut self, what: &'static str) -> Result<u8, Bad> {
        Ok(self.array::<1>(what)?[0])
    }
    pub fn u16(&mut self, what: &'static str) -> Result<u16, Bad> {
        Ok(u16::from_le_bytes(self.array(what)?))
    }
    pub fn u32(&mut self, what: &'static str) -> Result<u32, Bad> {
        Ok(u32::from_le_bytes(self.array(what)?))
    }
    pub fn u64(&mut self, what: &'static str) -> Result<u64, Bad> {
        Ok(u64::from_le_bytes(self.array(what)?))
    }
    pub fn i64(&mut self, what: &'static str) -> Result<i64, Bad> {
        Ok(i64::from_le_bytes(self.array(what)?))
    }
    pub fn bool(&mut self, what: &'static str) -> Result<bool, Bad> {
        match self.u8(what)? {
            0 => Ok(false),
            1 => Ok(true),
            _ => self.bad(what),
        }
    }
    /// A count of things each at least `each` bytes long: one the bytes
    /// left cannot hold does not read, before anything is reserved for it.
    /// Refused at the count itself.
    pub fn len(&mut self, each: usize, what: &'static str) -> Result<usize, Bad> {
        let at = self.at;
        let n = self.u32(what)? as usize;
        if n.saturating_mul(each.max(1)) > self.bytes.len() - self.at {
            return Err(Bad { at, what });
        }
        Ok(n)
    }
    pub fn bytes(&mut self, what: &'static str) -> Result<&'a [u8], Bad> {
        let n = self.len(1, what)?;
        self.fixed(n, what)
    }
    pub fn text(&mut self, what: &'static str) -> Result<String, Bad> {
        let at = self.at;
        let bytes = self.bytes(what)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| Bad { at, what })
    }
    pub fn key(&mut self, what: &'static str) -> Result<Address, Bad> {
        Ok(Address::new_from_array(self.array(what)?))
    }
    pub fn opt_u64(&mut self, what: &'static str) -> Result<Option<u64>, Bad> {
        Ok(if self.bool(what)? {
            Some(self.u64(what)?)
        } else {
            None
        })
    }
    /// The end: a byte left over does not read.
    pub fn end(self) -> Result<(), Bad> {
        if self.at != self.bytes.len() {
            return self.bad("bytes after the record's end");
        }
        Ok(())
    }
}

// The abilities' flags, in their fields' order.
pub(crate) fn put_abilities(p: &mut Put, a: &Abilities) {
    let flags = [
        a.transactions,
        a.block_meta,
        a.slot_parents,
        a.dead_slots,
        a.write_order,
        a.cause,
        a.gap_notice,
        a.blocks,
        a.program_scan,
        a.market_lookup,
        a.retry_after_ms,
        a.trade_feed,
        a.block_stats,
    ];
    let bits = flags
        .iter()
        .enumerate()
        .fold(0u16, |bits, (i, on)| bits | u16::from(*on) << i);
    p.u16(bits);
    p.opt_u64(a.from_slot);
    p.u32(a.max_keys);
    p.u32(a.max_owner_filters);
    p.u32(a.max_message_bytes);
    p.len(a.retry_codes.len());
    for code in &a.retry_codes {
        p.i64(*code);
    }
}

pub(crate) fn take_abilities(t: &mut Take<'_>) -> Result<Abilities, Bad> {
    const WHAT: &str = "the abilities";
    let bits = t.u16(WHAT)?;
    if bits >> 13 != 0 {
        return Err(Bad {
            at: t.at - 2,
            what: "an ability this format does not know",
        });
    }
    let on = |i: u16| bits & (1 << i) != 0;
    let from_slot = t.opt_u64(WHAT)?;
    let max_keys = t.u32(WHAT)?;
    let max_owner_filters = t.u32(WHAT)?;
    let max_message_bytes = t.u32(WHAT)?;
    let n = t.len(8, WHAT)?;
    let mut retry_codes = Vec::with_capacity(n);
    for _ in 0..n {
        retry_codes.push(t.i64(WHAT)?);
    }
    Ok(Abilities {
        transactions: on(0),
        block_meta: on(1),
        slot_parents: on(2),
        dead_slots: on(3),
        write_order: on(4),
        cause: on(5),
        gap_notice: on(6),
        blocks: on(7),
        program_scan: on(8),
        market_lookup: on(9),
        retry_after_ms: on(10),
        trade_feed: on(11),
        block_stats: on(12),
        from_slot,
        max_keys,
        max_owner_filters,
        max_message_bytes,
        retry_codes,
    })
}

fn slot_status(s: SlotStatus) -> u8 {
    match s {
        SlotStatus::Processed => 0,
        SlotStatus::Confirmed => 1,
        SlotStatus::Finalized => 2,
        SlotStatus::Dead => 3,
    }
}

fn gap_cause(c: GapCause) -> u8 {
    match c {
        GapCause::Started => 0,
        GapCause::Detached => 1,
        GapCause::Announced => 2,
        GapCause::ParentMissing => 3,
        GapCause::Overflow => 4,
    }
}

fn why(w: Why) -> u8 {
    match w {
        Why::Stopped => 0,
        Why::Silent => 1,
        Why::Ended => 2,
        Why::Broken => 3,
        Why::Refused => 4,
        Why::Cut => 5,
    }
}

fn pick<T: Copy>(t: &Take<'_>, all: &[T], n: u8, what: &'static str) -> Result<T, Bad> {
    all.get(usize::from(n))
        .copied()
        .ok_or(Bad { at: t.at - 1, what })
}

pub(crate) fn put_event(p: &mut Put, e: &Event) {
    match e {
        Event::Opened(o) => {
            p.u8(0);
            p.u16(o.session);
            p.opt_u64(o.replays_from);
        }
        Event::Account(w) => {
            p.u8(1);
            p.key(&w.key);
            p.key(&w.owner);
            p.u64(w.lamports);
            p.bytes(&w.data);
            p.u64(w.slot);
            p.u64(w.order.0);
            match w.cause {
                None => p.u8(0),
                Some(c) => {
                    p.u8(1);
                    p.fixed(&c);
                }
            }
        }
        Event::Transaction(tx) => {
            // A transaction whose signers the source said is a kind of its
            // own, so that a recording made before reads as it was.
            match tx.signers {
                None => p.u8(2),
                Some(n) => {
                    p.u8(7);
                    p.u8(n);
                }
            }
            p.fixed(&tx.signature);
            p.u64(tx.slot);
            p.u32(tx.index);
            p.bool(tx.ok);
            p.len(tx.keys.len());
            for k in &tx.keys {
                p.key(k);
            }
            p.len(tx.writable.len());
            for w in &tx.writable {
                p.bool(*w);
            }
            p.len(tx.instructions.len());
            for ix in &tx.instructions {
                p.u8(ix.program);
                p.bytes(&ix.accounts);
                p.bytes(&ix.data);
                p.u16(ix.outer);
                match ix.inner {
                    None => p.u8(0),
                    Some(i) => {
                        p.u8(1);
                        p.u16(i);
                    }
                }
                p.opt_u64(ix.stack_height.map(u64::from));
            }
            p.len(tx.balances.len());
            for b in &tx.balances {
                p.key(&b.account);
                p.key(&b.mint);
                p.key(&b.wallet);
                p.key(&b.token_program);
                p.u64(b.amount);
                p.opt_u64(b.before);
                p.u64(b.slot);
                p.u32(b.tx_index);
            }
        }
        Event::Slot(s) => {
            p.u8(3);
            p.u64(s.slot);
            p.opt_u64(s.parent);
            p.u8(slot_status(s.status));
        }
        Event::Block(b) => {
            p.u8(4);
            p.u64(b.slot);
            p.u64(b.height);
            p.fixed(&b.blockhash);
            match b.unix_timestamp {
                None => p.u8(0),
                Some(t) => {
                    p.u8(1);
                    p.i64(t);
                }
            }
        }
        Event::Gap(g) => {
            p.u8(5);
            p.u64(g.last);
            p.u64(g.resume);
            p.u8(gap_cause(g.cause));
        }
        Event::Closed(w) => {
            p.u8(6);
            p.u8(why(*w));
        }
    }
}

pub(crate) fn take_event(t: &mut Take<'_>) -> Result<Event, Bad> {
    Ok(match t.u8("the kind of an event")? {
        0 => Event::Opened(SessionOpened {
            session: t.u16("a session")?,
            replays_from: t.opt_u64("a session")?,
        }),
        1 => {
            const W: &str = "an account's write";
            let key = t.key(W)?;
            let owner = t.key(W)?;
            let lamports = t.u64(W)?;
            let data: Arc<[u8]> = Arc::from(t.bytes(W)?);
            let slot = t.u64(W)?;
            let order = WriteOrder(t.u64(W)?);
            let cause = if t.bool(W)? { Some(t.array(W)?) } else { None };
            Event::Account(AccountWrite {
                key,
                owner,
                lamports,
                data,
                slot,
                order,
                cause,
            })
        }
        kind @ (2 | 7) => {
            const T: &str = "a transaction";
            let signers = if kind == 7 { Some(t.u8(T)?) } else { None };
            let signature = t.array(T)?;
            let slot = t.u64(T)?;
            let index = t.u32(T)?;
            let ok = t.bool(T)?;
            let n = t.len(32, T)?;
            let keys = (0..n).map(|_| t.key(T)).collect::<Result<_, _>>()?;
            let n = t.len(1, T)?;
            let writable = (0..n).map(|_| t.bool(T)).collect::<Result<_, _>>()?;
            let n = t.len(13, T)?;
            let mut instructions = Vec::with_capacity(n);
            for _ in 0..n {
                const I: &str = "an instruction";
                let program = t.u8(I)?;
                let accounts = t.bytes(I)?.to_vec();
                let data = t.bytes(I)?.to_vec();
                let outer = t.u16(I)?;
                let inner = if t.bool(I)? { Some(t.u16(I)?) } else { None };
                let stack_height = match t.opt_u64(I)? {
                    None => None,
                    Some(h) => Some(u32::try_from(h).map_err(|_| Bad { at: t.at, what: I })?),
                };
                instructions.push(IxSeen {
                    program,
                    accounts,
                    data,
                    outer,
                    inner,
                    stack_height,
                });
            }
            let n = t.len(149, T)?;
            let mut balances = Vec::with_capacity(n);
            for _ in 0..n {
                const B: &str = "a balance";
                balances.push(BalanceWrite {
                    account: t.key(B)?,
                    mint: t.key(B)?,
                    wallet: t.key(B)?,
                    token_program: t.key(B)?,
                    amount: t.u64(B)?,
                    before: t.opt_u64(B)?,
                    slot: t.u64(B)?,
                    tx_index: t.u32(B)?,
                });
            }
            Event::Transaction(TxSeen {
                signature,
                slot,
                index,
                ok,
                keys,
                writable,
                signers,
                instructions,
                balances,
            })
        }
        3 => Event::Slot(SlotSeen {
            slot: t.u64("a slot")?,
            parent: t.opt_u64("a slot")?,
            status: {
                let n = t.u8("a slot's status")?;
                pick(t, &SlotStatus::ALL, n, "a slot's status")?
            },
        }),
        4 => {
            const K: &str = "a block";
            let slot = t.u64(K)?;
            let height = t.u64(K)?;
            let blockhash = t.array(K)?;
            let unix_timestamp = if t.bool(K)? { Some(t.i64(K)?) } else { None };
            Event::Block(BlockSeen {
                slot,
                height,
                blockhash,
                unix_timestamp,
            })
        }
        5 => Event::Gap(Gap {
            last: t.u64("a gap")?,
            resume: t.u64("a gap")?,
            cause: {
                let n = t.u8("a gap's cause")?;
                pick(t, &GapCause::ALL, n, "a gap's cause")?
            },
        }),
        6 => {
            let n = t.u8("why a session ended")?;
            Event::Closed(pick(t, &Why::ALL, n, "why a session ended")?)
        }
        _ => {
            return Err(Bad {
                at: t.at - 1,
                what: "an event this format does not know",
            })
        }
    })
}

pub(crate) fn put_read(p: &mut Put, r: &Read) {
    p.key(&r.key);
    p.u64(r.slot);
    match &r.account {
        None => p.u8(0),
        Some(a) => {
            p.u8(1);
            p.key(&a.owner);
            p.u64(a.lamports);
            p.bytes(&a.data);
        }
    }
}

pub(crate) fn take_read(t: &mut Take<'_>) -> Result<Read, Bad> {
    const R: &str = "a read";
    let key = t.key(R)?;
    let slot = t.u64(R)?;
    let account = if t.bool(R)? {
        let owner = t.key(R)?;
        let lamports = t.u64(R)?;
        let data = Arc::from(t.bytes(R)?);
        Some(Account {
            data,
            owner,
            lamports,
        })
    } else {
        None
    };
    Ok(Read { key, slot, account })
}
