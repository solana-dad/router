//! **A transaction's file, and input that is not one**: a file reads back
//! as it was written and under its own name only; and no bytes, no
//! transaction and no log line, however made, make a reader panic, nor
//! the trades read from what decoders wrote of it.
//!
//! The inputs that are not files are made by a small generator of this
//! file's, from fixed seeds: the same every run.

use dad_decode::buf::{sha256, EXTENSION, MAGIC, VERSION};
use dad_decode::walk::{NATIVE_MINT, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_decode::{
    base64, Address, Agent, BufError, CallAt, CallBuf, Cx, Decode, Decoded, Decoders, FeeList,
    Header, Identity, Kind, Leg, Malformed, Records, Role, Scratch, Side, Source, Span,
    TokenBalance, TxBuf, Undecoded, EVENT_TAG,
};

fn sample() -> TxBuf {
    let keys: Vec<Address> = (0..6u8)
        .map(|i| Address::new_from_array([i + 1; 32]))
        .collect();
    TxBuf {
        signature: [9; 64],
        slot: 312_000_123,
        index: 77,
        block_time: Some(-5),
        ok: true,
        fee: 5_000,
        compute_units: Some(41_000),
        keys,
        header: Header {
            signers: 1,
            readonly_signed: 0,
            readonly_unsigned: 2,
            loaded_writable: 1,
            loaded_readonly: 1,
        },
        calls: vec![
            CallBuf {
                program: 3,
                accounts: vec![0, 1, 2],
                data: vec![1, 2, 3],
                outer: 0,
                inner: None,
                height: Some(1),
            },
            CallBuf {
                program: 4,
                accounts: vec![],
                data: vec![],
                outer: 0,
                inner: Some(0),
                height: None,
            },
        ],
        logs: Some(vec!["Program log: \u{e9}".to_string(), String::new()]),
        lamports: Some((vec![1, 2, 3, 4, 5, 6], vec![6, 5, 4, 3, 2, 1])),
        tokens: Some(vec![TokenBalance {
            account: 2,
            mint: Address::new_from_array([0xEE; 32]),
            owner: Some(Address::new_from_array([0xDD; 32])),
            program: None,
            decimals: 9,
            before: None,
            after: Some(u64::MAX),
        }]),
    }
}

#[test]
fn a_file_reads_back_as_it_was_written_and_under_its_name() {
    let buf = sample();
    let bytes = buf.to_bytes().unwrap();
    assert_eq!(bytes[..8], MAGIC);
    assert_eq!(TxBuf::from_bytes(&bytes).unwrap(), buf);
    let name = TxBuf::name(&bytes);
    assert_eq!(name.len(), 64);
    assert_eq!(TxBuf::named(&name, &bytes).unwrap(), buf);
    assert_eq!(EXTENSION, "dadtx");
    // Another file's name, or one byte changed under this one's.
    let mut other = bytes.clone();
    *other.last_mut().unwrap() ^= 1;
    assert_eq!(TxBuf::named(&name, &other), Err(BufError::Name));
    // Without the optional parts too.
    let mut bare = buf.clone();
    bare.logs = None;
    bare.lamports = None;
    bare.tokens = None;
    bare.block_time = None;
    bare.compute_units = None;
    assert_eq!(TxBuf::from_bytes(&bare.to_bytes().unwrap()).unwrap(), bare);
    // A copy of its view is itself.
    assert_eq!(TxBuf::of(&buf.view().tx()), buf);
}

#[test]
fn a_file_that_is_not_one_is_refused() {
    let bytes = sample().to_bytes().unwrap();
    // Cut anywhere.
    for n in 0..bytes.len() {
        let why = TxBuf::from_bytes(&bytes[..n]).unwrap_err();
        assert!(matches!(why, BufError::Cut | BufError::Magic), "{n}: {why}");
    }
    // One byte too many.
    let mut longer = bytes.clone();
    longer.push(0);
    assert_eq!(TxBuf::from_bytes(&longer), Err(BufError::Trailing(1)));
    // Another version.
    let mut next = bytes.clone();
    next[8..10].copy_from_slice(&(VERSION + 1).to_le_bytes());
    assert_eq!(
        TxBuf::from_bytes(&next),
        Err(BufError::Version(VERSION + 1))
    );
    // A flag that is neither 0 nor 1: `ok`, after the magic, the version,
    // the signature, the slot, the index and the block time.
    let mut flag = bytes.clone();
    let at = 8 + 2 + 64 + 8 + 4 + 9;
    flag[at] = 2;
    assert_eq!(TxBuf::from_bytes(&flag), Err(BufError::Flag(at)));
    // A transaction whose parts disagree is read from no file: the bytes
    // of a token balance of a key past the keys. Its account is the first
    // byte of the last balance, 78 bytes from the end: its mint, owner,
    // program, decimals and two amounts follow it.
    let mut wrong = bytes.clone();
    let at = wrong.len() - 78;
    assert_eq!(wrong[at], 2);
    wrong[at] = 6;
    assert_eq!(
        TxBuf::from_bytes(&wrong),
        Err(BufError::Malformed(Malformed::Tokens))
    );
    // A log line that is not UTF-8.
    let mut text = bytes.clone();
    let at = text
        .windows(2)
        .position(|w| w == "\u{e9}".as_bytes())
        .unwrap();
    text[at] = 0xFF;
    assert_eq!(TxBuf::from_bytes(&text), Err(BufError::Text));
}

/// **No file is written of a transaction whose parts disagree**: it
/// would read back as another one, or not at all.
#[test]
fn a_transaction_whose_parts_disagree_is_not_written() {
    let mut wrong = sample();
    wrong.calls[1].outer = 1;
    assert_eq!(wrong.to_bytes(), Err(BufError::Malformed(Malformed::Calls)));
    // Lamports after for one key more than there are: as many pairs as
    // the shorter list would read back as another transaction.
    let mut wrong = sample();
    wrong.lamports.as_mut().unwrap().1.push(7);
    assert_eq!(
        wrong.to_bytes(),
        Err(BufError::Malformed(Malformed::Lamports))
    );
    let mut wrong = sample();
    wrong.keys.push(Address::new_from_array([0xAB; 32]));
    assert_eq!(
        wrong.to_bytes(),
        Err(BufError::Malformed(Malformed::Lamports))
    );
}

#[test]
fn the_event_tag_is_anchors() {
    let hash = sha256(b"anchor:event");
    let tag = u64::from_be_bytes(hash[..8].try_into().unwrap()).to_le_bytes();
    assert_eq!(tag, EVENT_TAG);
}

/// A generator of numbers: the same ones for the same seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        // xorshift64*
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n.max(1)
    }
    fn byte(&mut self) -> u8 {
        self.next() as u8
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.byte()).collect()
    }
    fn chance(&mut self, percent: u64) -> bool {
        self.below(100) < percent
    }
}

#[test]
fn no_bytes_make_the_file_reader_panic() {
    let mut rng = Rng(0x1234_5678_9ABC_DEF1);
    let good = sample().to_bytes().unwrap();
    let mut read = 0;
    for round in 0..20_000 {
        let bytes = match round % 3 {
            // Anything at all, with the file's first bytes or without.
            0 => {
                let mut b = if rng.chance(50) {
                    [&MAGIC[..], &VERSION.to_le_bytes()].concat()
                } else {
                    Vec::new()
                };
                let n = rng.below(300) as usize;
                b.extend(rng.bytes(n));
                b
            }
            // A good file with bytes changed.
            1 => {
                let mut b = good.clone();
                for _ in 0..=rng.below(4) {
                    let at = rng.below(b.len() as u64) as usize;
                    b[at] = rng.byte();
                }
                b
            }
            // A good file cut, or with bytes in it.
            _ => {
                let mut b = good.clone();
                let at = rng.below(b.len() as u64) as usize;
                if rng.chance(50) {
                    b.truncate(at);
                } else {
                    let n = rng.below(8) as usize;
                    let more = rng.bytes(n);
                    b.splice(at..at, more);
                }
                b
            }
        };
        if let Ok(buf) = TxBuf::from_bytes(&bytes) {
            // What reads is a transaction whose parts agree, and its file
            // is the bytes it was read from.
            assert_eq!(buf.view().tx().check(), Ok(()));
            assert_eq!(buf.to_bytes().unwrap(), bytes);
            read += 1;
        }
    }
    // Some of the changed files are still files.
    assert!(read > 100, "{read}");
}

fn encode(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from_be_bytes([0, b[0], b[1], b[2]]);
        for k in 0..4 {
            out.push(if k <= chunk.len() {
                A[(n >> (18 - 6 * k) & 63) as usize] as char
            } else {
                '='
            });
        }
    }
    out
}

#[test]
fn base64_reads_what_is_written_and_no_text_makes_it_panic() {
    let mut rng = Rng(0x0F0F_1234_A5A5_9999);
    for _ in 0..5_000 {
        let n = rng.below(70) as usize;
        let bytes = rng.bytes(n);
        let text = encode(&bytes);
        let mut out = vec![0; base64::decoded_len(text.as_bytes()).unwrap()];
        assert_eq!(base64::decode(text.as_bytes(), &mut out), Some(n));
        assert_eq!(out, bytes);
        // Text of the alphabet and a few others, any length.
        let some = b"AZaz09+/=-_ \n\xFF";
        let text: Vec<u8> = (0..rng.below(40))
            .map(|_| some[rng.below(some.len() as u64) as usize])
            .collect();
        let mut out = [0u8; 64];
        let _ = base64::decode(&text, &mut out);
    }
}

/// A decoder that asks the view of a transaction for everything it
/// can, of every call and its neighbours, and writes nothing.
struct Asks;

static ASKS: Identity = Identity {
    name: "Asks",
    label: "Asks",
    aliases: &[],
    programs: &[
        Address::new_from_array([0x31; 32]),
        Address::new_from_array([0x32; 32]),
    ],
    kind: Kind::Venue,
    never_traders: &[],
};

impl Decode for Asks {
    fn identity(&self) -> &'static Identity {
        &ASKS
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let near = [
            call,
            CallAt::top(call.outer),
            CallAt::inner(call.outer, call.inner.map_or(0, |i| i.wrapping_add(1))),
            CallAt::inner(call.outer.wrapping_add(1), 0),
        ];
        for at in near {
            let _ = (
                cx.program(at),
                cx.data(at),
                cx.account(at, 0),
                cx.account(at, 300),
            );
            let _ = cx.caller(at);
            let _ = cx.callees(at).count();
            let _ = cx.events(at).map(|(_, e)| e.len()).sum::<usize>();
            let _ = cx.logs(at).map(|l| l.count());
            let _ = cx
                .log_data(at)
                .map(|p| p.map(|p| p.bytes.len()).sum::<usize>());
            let _ = cx.transfers(at).count();
        }
        for key in [0u8, 1, 7, 255] {
            let _ = (cx.balance(key), cx.lamports(key), cx.owner(key));
        }
        let _ = (cx.tx().fee, cx.all_transfers().len());
        if out.is_empty() {
            return Err(Undecoded::Unbalanced);
        }
        Ok(())
    }
}

/// **Decoders that write what the bytes of a call say**, whatever they
/// say: a venue's legs, and an aggregator's from its events, between a
/// few mints (the native mint among them), of the call's accounts, with
/// agents now and then.
struct Writes(&'static Identity);

static WRITES_VENUE: Identity = Identity {
    name: "WritesVenue",
    label: "Writes venue",
    aliases: &[],
    programs: &[Address::new_from_array([0x33; 32])],
    kind: Kind::Venue,
    never_traders: &[Address::new_from_array([2; 32])],
};

static WRITES_ROUTE: Identity = Identity {
    name: "WritesRoute",
    label: "Writes route",
    aliases: &[],
    programs: &[Address::new_from_array([0x34; 32])],
    kind: Kind::Aggregator,
    never_traders: &[],
};

const MINTS: [Address; 4] = [
    NATIVE_MINT,
    Address::new_from_array([0; 32]),
    Address::new_from_array([1; 32]),
    Address::new_from_array([0x77; 32]),
];

/// A leg of `call` read from `bytes`, any bytes.
fn written(call: CallAt, cx: &Cx<'_>, program: Address, bytes: &[u8]) -> Option<Leg> {
    let byte = |i: usize| bytes.get(i).copied();
    let atoms = |i: usize| Some(u64::from(byte(i)?) << (byte(i + 1)? % 64));
    let mint = |i: usize| Some(MINTS[byte(i)? as usize % MINTS.len()]);
    let side = |m: usize, a: usize| -> Option<Side> {
        Some(Side {
            mint: mint(m)?,
            atoms: atoms(a)?,
            decimals: byte(a).map(|d| d % 12),
            account: cx.account(call, byte(m)? as usize % 4).copied(),
        })
    };
    Some(Leg {
        at: call,
        program,
        pool: cx.account(call, byte(0)? as usize % 5).copied(),
        trader: *cx.account(call, byte(1)? as usize % 3)?,
        input: side(2, 3)?,
        output: side(5, 6)?,
        fees: FeeList::new(),
        reserves_after: None,
        base: None,
    })
}

impl Decode for Writes {
    fn identity(&self) -> &'static Identity {
        self.0
    }

    fn decode(&self, call: CallAt, cx: &Cx<'_>, out: &mut Records) -> Result<(), Undecoded> {
        let data = cx.data(call).ok_or(Undecoded::Layout)?;
        let program = *cx.program(call).ok_or(Undecoded::Layout)?;
        if self.0.kind == Kind::Aggregator {
            for (_, e) in cx.events(call) {
                // The hop's venue: the written venue's program, or the
                // route's own.
                let venue = if e.first().is_some_and(|b| b % 2 == 0) {
                    WRITES_VENUE.programs[0]
                } else {
                    program
                };
                out.leg(written(call, cx, venue, e).ok_or(Undecoded::Layout)?);
            }
        } else if let Some(leg) = written(call, cx, program, data) {
            out.leg(leg);
        }
        if data.get(7).is_some_and(|b| b % 4 == 0) {
            if let (Some(&agent), Some(&owner)) = (cx.account(call, 0), cx.account(call, 2)) {
                out.agent(Agent {
                    at: call,
                    agent,
                    owner,
                });
            }
        }
        Ok(())
    }
}

/// **What the trades must be, whatever the transaction**: each trade
/// stands on legs of the trades, its wallet's, and no leg is in two of
/// them; its sides are two mints in atoms, the balances' where a branch
/// is unread; the main one is a trade where there is one; funding and
/// edges are transfers of the transaction.
fn holds(d: &Decoded) {
    let legs = d.trade_legs();
    let mut seen = vec![0u32; legs.len()];
    for t in d.trades() {
        assert!(t.base.atoms > 0 && t.quote.atoms > 0, "{t:?}");
        assert_ne!(t.base.mint, t.quote.mint, "{t:?}");
        let mut n = 0;
        for l in d.legs_of(t) {
            n += 1;
            assert_eq!((l.role, l.wallet), (Role::Trade, t.wallet), "{t:?}");
            let i = legs.iter().position(|x| std::ptr::eq(x, l)).unwrap();
            seen[i] += 1;
        }
        assert!(n > 0, "{t:?}");
        if let Some(u) = t.unread {
            assert!(u.base > 0 && u.quote > 0 && u.base < t.base.atoms, "{t:?}");
        }
    }
    assert!(seen.iter().all(|&n| n <= 1), "{seen:?}");
    assert_eq!(d.main().is_some(), !d.trades().is_empty());
    assert_eq!(
        d.co_trades().count() + usize::from(d.main().is_some()),
        d.trades().len()
    );
    let n = d.funding().count() + d.holder_edges().count();
    assert!(n <= 2 * d.transfers().len());
    for l in legs {
        if let Role::Hop { route } = l.role {
            assert!(route <= l.leg.at, "{l:?}");
        }
    }
}

/// A line of the logs, some as the runtime writes them and some not.
fn line(rng: &mut Rng, keys: &[Address]) -> String {
    let key = keys[rng.below(keys.len() as u64) as usize];
    match rng.below(9) {
        0 | 1 => format!("Program {key} invoke [{}]", rng.below(5)),
        2 | 3 => format!("Program {key} success"),
        4 => format!("Program {key} failed: custom program error: 0x1"),
        5 => format!("Program log: {}", rng.below(1000)),
        6 => {
            let n = rng.below(40) as usize;
            let b = rng.bytes(n);
            let mut text = encode(&b);
            if rng.chance(20) && !text.is_empty() {
                text.replace_range(0..1, "*");
            }
            format!("Program data: {text} {}", encode(&rng.bytes(3)))
        }
        7 => "Log truncated".to_string(),
        _ => format!(
            "Program {key} consumed {} of 200000 compute units",
            rng.below(9)
        ),
    }
}

/// Lines that follow the calls, as the runtime would log them, with
/// lines of any kind among them and after them: the walk goes as deep as
/// the calls, and past them.
fn followed(rng: &mut Rng, keys: &[Address], calls: &[CallBuf]) -> Vec<String> {
    let name = |c: &CallBuf| keys.get(c.program as usize).copied().unwrap_or_default();
    let mut lines = Vec::new();
    for c in calls {
        let depth = c.height.unwrap_or(if c.inner.is_some() { 2 } else { 1 });
        lines.push(format!("Program {} invoke [{depth}]", name(c)));
        for _ in 0..rng.below(3) {
            lines.push(if rng.chance(85) {
                format!("Program data: {}", encode(&rng.bytes(5)))
            } else {
                line(rng, keys)
            });
        }
        if rng.chance(50) {
            lines.push(format!("Program {} success", name(c)));
        }
    }
    for _ in 0..rng.below(6) {
        let c = &calls[rng.below(calls.len() as u64) as usize % calls.len().max(1)..];
        match c.first() {
            Some(c) if rng.chance(50) => {
                lines.push(format!("Program {} invoke [{}]", name(c), rng.below(5)))
            }
            _ => lines.push(line(rng, keys)),
        }
    }
    lines
}

/// **No transaction, however made, makes the walk or a decoder panic**:
/// its calls of any height, data of any kind (the chain's own programs'
/// moves among them, cut or whole), events, log lines in any order,
/// balances of any accounts. One whose parts disagree is malformed.
#[test]
fn no_transaction_makes_the_walk_or_a_decoder_panic() {
    static VENUE: Writes = Writes(&WRITES_VENUE);
    static ROUTE: Writes = Writes(&WRITES_ROUTE);
    static QUOTES: [Address; 2] = [NATIVE_MINT, Address::new_from_array([0x77; 32])];
    let decoders = Decoders::new([&Asks as &dyn Decode, &VENUE, &ROUTE])
        .unwrap()
        .with_quotes(&QUOTES);
    let mut scratch = Scratch::default();
    let mut rng = Rng(0xDEC0_DE00_0000_0001);
    let programs = [
        SYSTEM_PROGRAM,
        TOKEN_PROGRAM,
        TOKEN_2022_PROGRAM,
        Address::new_from_array([0x31; 32]),
        Address::new_from_array([0x32; 32]),
        Address::new_from_array([0x33; 32]),
        Address::new_from_array([0x34; 32]),
        Address::new_from_array([0x35; 32]),
    ];
    let mut traded = 0;
    let (mut read, mut malformed) = (0, 0);
    for _ in 0..4_000 {
        let n_keys = 1 + rng.below(12) as usize;
        let keys: Vec<Address> = (0..n_keys)
            .map(|i| {
                if rng.chance(50) {
                    programs[rng.below(programs.len() as u64) as usize]
                } else {
                    Address::new_from_array([i as u8; 32])
                }
            })
            .collect();
        let mut calls = Vec::new();
        let outers = rng.below(4) as u16;
        for outer in 0..outers {
            let inners = rng.below(6) as u16;
            for inner in std::iter::once(None).chain((0..inners).map(Some)) {
                let mut data = match rng.below(6) {
                    0 => vec![3],
                    1 => vec![12],
                    2 => vec![2, 0, 0, 0],
                    3 => vec![26, 1],
                    4 => EVENT_TAG.to_vec(),
                    _ => vec![9],
                };
                let n = rng.below(24) as usize;
                data.extend(rng.bytes(n));
                // A place past the keys, now and then.
                let place = |rng: &mut Rng| {
                    let past = u64::from(rng.chance(3));
                    rng.below(n_keys as u64 + past) as u8
                };
                let program = place(&mut rng);
                let accounts = (0..rng.below(6)).map(|_| place(&mut rng)).collect();
                calls.push(CallBuf {
                    program,
                    accounts,
                    data,
                    outer: if rng.chance(2) { outer + 1 } else { outer },
                    inner,
                    height: if rng.chance(70) {
                        Some(rng.below(6) as u8)
                    } else {
                        None
                    },
                });
            }
        }
        let logs = rng.chance(80).then(|| {
            if rng.chance(50) {
                followed(&mut rng, &keys, &calls)
            } else {
                (0..rng.below(30)).map(|_| line(&mut rng, &keys)).collect()
            }
        });
        let amounts = |rng: &mut Rng| (0..n_keys).map(|_| rng.below(4)).collect::<Vec<u64>>();
        let lamports = rng
            .chance(70)
            .then(|| (amounts(&mut rng), amounts(&mut rng)));
        let tokens = rng.chance(70).then(|| {
            (0..rng.below(4))
                .map(|_| TokenBalance {
                    account: rng.below(n_keys as u64) as u8,
                    mint: Address::new_from_array([rng.byte() % 3; 32]),
                    owner: rng
                        .chance(80)
                        .then(|| Address::new_from_array([rng.byte() % 3; 32])),
                    program: None,
                    decimals: rng.byte(),
                    before: rng.chance(80).then(|| rng.below(5)),
                    after: rng.chance(80).then(|| rng.below(5)),
                })
                .collect()
        });
        let buf = TxBuf {
            signature: [0; 64],
            slot: 0,
            index: 0,
            block_time: None,
            ok: rng.chance(90),
            fee: 0,
            compute_units: None,
            keys,
            header: Header {
                signers: 1,
                ..Header::default()
            },
            calls,
            logs,
            lamports,
            tokens,
        };
        let view = buf.view();
        let tx = view.tx();
        let d = decoders.decode(&tx, &mut scratch);
        if d.malformed().is_some() {
            malformed += 1;
            continue;
        }
        read += 1;
        holds(d);
        traded += usize::from(!d.trades().is_empty());
        for t in d.transfers() {
            let _ = d.caller(t.at);
        }
        for p in 0..4 {
            let span = Span::Log {
                payload: p,
                start: rng.below(9) as u32,
                end: rng.below(9) as u32,
            };
            let _ = d.text(&tx, span);
        }
        // The file of what was read reads back.
        assert_eq!(
            TxBuf::from_bytes(&buf.to_bytes().unwrap()).as_ref(),
            Ok(&buf)
        );
    }
    assert!(
        read > 1_000 && malformed > 100 && traded > 100,
        "{read} read, {malformed} malformed, {traded} with trades"
    );
}

/// A transaction of the shapes swaps have, with any amounts, owners,
/// balances and heights: routes over the written venue, swaps of a
/// program no decoder reads, direct calls of the venue.
fn shaped(rng: &mut Rng) -> TxBuf {
    let k = |b: u8| Address::new_from_array([b; 32]);
    // 0 the payer, 1 SPL Token, 2 the venue, 3 the route, 4 a program
    // no decoder reads, 5..8 mints, 8..14 token accounts, 14 an account
    // that never trades, 15 another owner, 16 the System program.
    let mut keys = vec![
        k(0x40),
        TOKEN_PROGRAM,
        k(0x33),
        k(0x34),
        k(0x35),
        MINTS[0],
        MINTS[2],
        MINTS[3],
    ];
    keys.extend((8..14).map(|i| k(0x50 + i)));
    keys.extend([k(2), k(0x41), SYSTEM_PROGRAM]);
    let owners = [0u8, 14, 15];
    // Small, or near the most a balance holds.
    let amount = |rng: &mut Rng| match rng.below(10) {
        0 => u64::MAX - rng.below(1 << 20),
        _ => rng.below(1 << 20),
    };
    let tokens: Vec<TokenBalance> = (8..14)
        .map(|account| TokenBalance {
            account,
            mint: keys[5 + rng.below(3) as usize],
            owner: Some(keys[owners[rng.below(3) as usize] as usize]),
            program: Some(TOKEN_PROGRAM),
            decimals: rng.below(10) as u8,
            before: rng.chance(90).then(|| amount(rng)),
            after: rng.chance(90).then(|| amount(rng)),
        })
        .collect();
    let mut calls: Vec<CallBuf> = Vec::new();
    let heights = rng.chance(70);
    let push = |calls: &mut Vec<CallBuf>,
                outer: u16,
                height: u8,
                program: u8,
                accounts: Vec<u8>,
                data: Vec<u8>| {
        let inner = (height > 1).then(|| {
            calls
                .iter()
                .filter(|c| c.outer == outer && c.inner.is_some())
                .count() as u16
        });
        calls.push(CallBuf {
            program,
            accounts,
            data,
            outer,
            inner,
            height: (heights || height == 1).then_some(height),
        });
    };
    let moves = |rng: &mut Rng| {
        let mut d = vec![12];
        d.extend_from_slice(&(rng.below(1 << 20) << rng.below(44)).to_le_bytes());
        d.push(rng.below(10) as u8);
        let a = |rng: &mut Rng| 8 + rng.below(6) as u8;
        let accounts = vec![
            a(rng),
            5 + rng.below(3) as u8,
            a(rng),
            owners[rng.below(3) as usize],
        ];
        (accounts, d)
    };
    for outer in 0..1 + rng.below(3) as u16 {
        match rng.below(3) {
            0 => {
                push(&mut calls, outer, 1, 4, vec![0, 8, 9], vec![1]);
                for _ in 0..rng.below(5) {
                    let (a, d) = moves(rng);
                    push(&mut calls, outer, 2, 1, a, d);
                }
                if rng.chance(30) {
                    let mut d = 2u32.to_le_bytes().to_vec();
                    d.extend_from_slice(&rng.below(1 << 30).to_le_bytes());
                    push(&mut calls, outer, 2, 16, vec![0, 8 + rng.below(6) as u8], d);
                }
            }
            1 => {
                push(&mut calls, outer, 1, 3, vec![0, 8, 9], vec![2]);
                for _ in 0..1 + rng.below(3) {
                    let n = 8 + rng.below(8) as usize;
                    push(&mut calls, outer, 2, 2, vec![0, 14, 15, 8], rng.bytes(n));
                    for _ in 0..rng.below(3) {
                        let (a, d) = moves(rng);
                        push(&mut calls, outer, 3, 1, a, d);
                    }
                    let mut e = EVENT_TAG.to_vec();
                    let n = rng.below(12) as usize;
                    e.extend(rng.bytes(n));
                    push(&mut calls, outer, 2, 3, vec![3], e);
                }
            }
            _ => {
                let n = 4 + rng.below(8) as usize;
                push(&mut calls, outer, 1, 2, vec![0, 14, 15, 8], rng.bytes(n));
                for _ in 0..rng.below(3) {
                    let (a, d) = moves(rng);
                    push(&mut calls, outer, 2, 1, a, d);
                }
            }
        }
    }
    let amounts = |rng: &mut Rng| (0..keys.len()).map(|_| amount(rng)).collect::<Vec<u64>>();
    let lamports = Some((amounts(rng), amounts(rng)));
    TxBuf {
        signature: [0; 64],
        slot: 0,
        index: 0,
        block_time: None,
        ok: true,
        fee: rng.below(1 << 20),
        compute_units: None,
        keys,
        header: Header {
            signers: 1,
            ..Header::default()
        },
        calls,
        logs: None,
        lamports,
        tokens: Some(tokens),
    }
}

/// **No transaction of a swap's shape makes the trades panic**, whatever
/// its amounts, owners, balances and heights, and what they read holds
/// ([`holds`]): legs from transfers, hops, balances near the most they
/// hold.
#[test]
fn no_swap_makes_the_trades_panic() {
    static VENUE: Writes = Writes(&WRITES_VENUE);
    static ROUTE: Writes = Writes(&WRITES_ROUTE);
    static QUOTES: [Address; 2] = [NATIVE_MINT, Address::new_from_array([0x77; 32])];
    let decoders = Decoders::new([&VENUE as &dyn Decode, &ROUTE])
        .unwrap()
        .with_quotes(&QUOTES);
    let mut scratch = Scratch::default();
    let mut rng = Rng(0xDEC0_DE00_0000_0002);
    let (mut trades, mut hops, mut generic) = (0, 0, 0);
    for _ in 0..4_000 {
        let buf = shaped(&mut rng);
        let view = buf.view();
        let tx = view.tx();
        let d = decoders.decode(&tx, &mut scratch);
        assert_eq!(d.malformed(), None);
        holds(d);
        let legs = d.trade_legs();
        trades += usize::from(!d.trades().is_empty());
        hops += usize::from(legs.iter().any(|l| matches!(l.role, Role::Hop { .. })));
        generic += usize::from(legs.iter().any(|l| l.source == Source::Transfers));
    }
    assert!(
        trades > 1_000 && hops > 100 && generic > 100,
        "{trades} with trades, {hops} with hops, {generic} with legs from transfers"
    );
}
