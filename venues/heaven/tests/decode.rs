//! **What the decoder reads of Heaven's calls**, on transactions mainnet
//! ran (`tests/data/tx/` and `conformance/transactions/`, each a `TxBuf`
//! file named by its hash, with the transaction's log lines and token
//! balances): each of the program's four trades and a standard pool's
//! creation with its creator's buy; and on those transactions changed byte by byte where a
//! proof needs bytes the chain never wrote.

use std::path::{Path, PathBuf};

use dad_decode::walk::NATIVE_MINT;
use dad_decode::{
    Address, Decode, Decoded, Decoders, FeeKind, Kind, Launch, Needs, Scratch, TxBuf, Undecoded,
};
use dad_venue::Venue;
use dad_venue_heaven::decode::{discriminator, Layout, TradeEvent, DECODER};
use dad_venue_heaven::program::{instruction, PROGRAM, TRADE_EVENT};
use dad_venue_heaven::MODULE;

/// The files of the transactions read here: what each is.
mod tx {
    /// A `buy` of a Token-2022 coin under a router, whose withheld part the
    /// program takes back into the trader's account (`2rNZUHoS…`).
    pub const BUY: &str = "71e0eb772cc2ffc88d3ac84708a395ba0997e82b5525f5379a6db52681d45296";
    /// A `sell` under a router (`5Ci8KqtL…`).
    pub const SALE: &str = "489bc843cabf29c0636e178c71a8a1fd90e43fb9998f9e74d2ad4797b5ca45d7";
    /// A Pro pool created, then its creator's `pro_buy` (`4nkFb8P3…`).
    pub const PRO_BUY: &str = "52e6142117f7e6609d376f1abbd1e9af9cdf91cda40f6c4e45239ca9d144608b";
    /// A `pro_sell`, whose SOL leaves the vault before the coin reaches
    /// it (`3798h4tG…`).
    pub const PRO_SALE: &str = "2d06fa602233bcc8418d27b54cc9d5945395dd27697a2fc8bc85386e655ca27d";
    /// A standard pool created with its creator's buy of 10,000
    /// lamports, paid from its own lamports (`5bu3uhwG…`).
    pub const CREATE: &str = "aeac1228f97f23770cbb6f3f7f6dcb0a79f4cb1dd7847ef3caa7bd4b4885fdd7";

    pub const ALL: [&str; 5] = [BUY, SALE, PRO_BUY, PRO_SALE, CREATE];
}

fn addr(s: &str) -> Address {
    s.parse().expect("an address")
}

fn transaction_dirs() -> [PathBuf; 2] {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    [
        root.join("tests/data/tx"),
        root.join("../../conformance/transactions/heaven"),
    ]
}

fn read(name: &str) -> TxBuf {
    let file = format!("{name}.dadtx");
    let path = transaction_dirs()
        .into_iter()
        .map(|dir| dir.join(&file))
        .find(|path| path.is_file())
        .expect("a recorded transaction");
    let bytes = std::fs::read(path).expect("a recorded transaction");
    TxBuf::named(name, &bytes).expect("a file named by its hash")
}

static QUOTES: [Address; 1] = [NATIVE_MINT];

/// Reads `buf` with the decoder alone, and hands what it read to `check`.
fn decoded<T>(buf: &TxBuf, check: impl FnOnce(&Decoded, &dad_decode::Tx<'_>) -> T) -> T {
    let decoders = Decoders::new([&DECODER as &dyn Decode])
        .expect("a registry")
        .with_quotes(&QUOTES);
    let view = buf.view();
    let tx = view.tx();
    let mut scratch = Scratch::default();
    let d = decoders.decode(&tx, &mut scratch);
    check(d, &tx)
}

/// A leg's two sides: the input's mint and atoms, the output's.
type Sides = (Address, u64, Address, u64);

/// What the decoder read of `buf`: its legs as `(input mint, atoms,
/// output mint, atoms)`, and why each call it gave back was not read.
fn read_back(buf: &TxBuf) -> (Vec<Sides>, Vec<Undecoded>) {
    decoded(buf, |d, _| {
        (
            d.legs()
                .iter()
                .map(|l| (l.input.mint, l.input.atoms, l.output.mint, l.output.atoms))
                .collect(),
            d.undecoded().iter().map(|(_, u)| *u).collect(),
        )
    })
}

fn sighash(namespace: &str, name: &str) -> [u8; 8] {
    let digest = dad_wire::pda::sha256v(&[namespace.as_bytes(), b":", name.as_bytes()]);
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest[..8]);
    out
}

/// The places of the program's calls among `buf`'s calls.
fn program_calls(buf: &TxBuf) -> Vec<usize> {
    let program = buf
        .keys
        .iter()
        .position(|k| *k == PROGRAM)
        .expect("the program among the keys") as u8;
    (0..buf.calls.len())
        .filter(|&i| buf.calls[i].program == program)
        .collect()
}

/// The place in the logs of the first trade event.
fn first_event(buf: &TxBuf) -> usize {
    buf.logs
        .as_ref()
        .expect("the logs")
        .iter()
        .position(|l| {
            l.strip_prefix("Program data: ")
                .and_then(unbase64)
                .is_some_and(|b| b.starts_with(&TRADE_EVENT))
        })
        .expect("a trade event")
}

/// `buf` with the first trade event's bytes changed by `change`.
fn with_event(buf: &TxBuf, change: impl FnOnce(&mut Vec<u8>)) -> TxBuf {
    let mut b = buf.clone();
    let at = first_event(&b);
    let logs = b.logs.as_mut().expect("the logs");
    let mut bytes = unbase64(&logs[at]["Program data: ".len()..]).expect("the bytes");
    change(&mut bytes);
    logs[at] = format!("Program data: {}", base64(&bytes));
    b
}

fn add(bytes: &mut [u8], at: usize, n: u64) {
    let x = u64::from_le_bytes(bytes[at..at + 8].try_into().expect("eight"));
    bytes[at..at + 8].copy_from_slice(&(x + n).to_le_bytes());
}

/// **The decoder is the module's pools**: its names and program are the
/// module's `Info`'s; it launches coins, and needs the token balances.
#[test]
fn the_decoder_is_the_modules_pools() {
    let (identity, info) = (DECODER.identity(), MODULE.info());
    assert_eq!(
        (identity.name, identity.label, identity.aliases),
        (info.name, info.label, info.aliases)
    );
    assert_eq!(identity.programs, [info.program]);
    assert_eq!(identity.kind, Kind::Launch);
    assert_eq!(DECODER.needs(), Needs::TOKENS);
    assert_eq!(
        discriminator::CREATE_STANDARD_LIQUIDITY_POOL,
        sighash("global", "create_standard_liquidity_pool")
    );
    for (data, layout) in [
        (instruction::BUY, Layout::Trade { buy: true }),
        (instruction::PRO_BUY, Layout::Trade { buy: true }),
        (instruction::SELL, Layout::Trade { buy: false }),
        (instruction::PRO_SELL, Layout::Trade { buy: false }),
        (
            discriminator::CREATE_STANDARD_LIQUIDITY_POOL,
            Layout::Create,
        ),
    ] {
        assert_eq!(Layout::of(&data), Some(layout));
    }
    assert_eq!(Layout::of(&instruction::BUY[..7]), None);
}

/// **Each trade's two sides are what left the trader and what reached
/// it**, read by hand from the two transfers under its call: a buy's SOL
/// into the vault, the fee in it, and the coin the vault sent; a sale's
/// coin into the vault, and the SOL the vault sent, the fee out of it. The
/// event says the same: a buy's SOL in and coin out, a sale's coin in and
/// SOL out less its fee (`SALE` 23,559,349 less 259,152 is the
/// 23,300,197 sent).
#[test]
fn each_side_is_what_left_or_reached_the_trader() {
    let sol = "So11111111111111111111111111111111111111112";
    let cases = [
        (
            tx::BUY,
            (
                sol,
                16_684_794,
                "78xmpyP3A6suGGoz62ZnsuhBtHxuHS3AooD445wKn777",
                144_395_176_826_159,
            ),
        ),
        (
            tx::SALE,
            (
                "9MffuqEbKTGY5ceDFjnwUNMnYhiCh8aWDP6xwTXED777",
                593_718_143_042_358,
                sol,
                23_300_197,
            ),
        ),
        (
            tx::PRO_BUY,
            (
                sol,
                100_000_000,
                "EmrXKvj2BCsroWxzna4rUKw4Af9tSqV8proigCi8wNYB",
                499_248_873_309,
            ),
        ),
        (
            tx::PRO_SALE,
            (
                "Eb2jHmuwcKcB21hwShGSXKdacGr3HA96Gn1JVuzeq777",
                544_301_901_871,
                sol,
                898_390,
            ),
        ),
        (
            tx::CREATE,
            (
                sol,
                10_000,
                "9DmQbJ5W2uPBdxtvKAApRmHrspTiQQAB4RDKvqD35777",
                285_714_204_081,
            ),
        ),
    ];
    for (name, (i, p, o, g)) in cases {
        assert_eq!(
            read_back(&read(name)),
            (vec![(addr(i), p, addr(o), g)], vec![]),
            "{name}"
        );
    }
    decoded(&read(tx::SALE), |d, tx| {
        let cx = d.cx(tx).expect("a read transaction");
        let e = cx
            .log_data(d.legs()[0].at)
            .expect("its lines")
            .find_map(|p| TradeEvent::read(p.bytes).and_then(Result::ok))
            .expect("its event");
        assert_eq!(
            (e.base_in, e.quote_out, e.fee),
            (593_718_143_042_358, 23_559_349, 259_152)
        );
    });
}

/// **A leg is its pool's, prices the coin, and says the fee and the
/// reserves after it** as the event states them: the fee in SOL; the
/// reserves the program counts, the input's first; the pool's trade
/// beside it with the same pair. The creator's buy pays no fee.
#[test]
fn a_leg_says_its_pool_fee_and_reserves() {
    decoded(&read(tx::BUY), |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        let coin = addr("78xmpyP3A6suGGoz62ZnsuhBtHxuHS3AooD445wKn777");
        let pool = addr("E2at1duW2nznvYzh6seUD4X3e3zw2Mjq9PeeusvrtrYH");
        assert_eq!(
            (leg.program, leg.pool, leg.base),
            (PROGRAM, Some(pool), Some(coin))
        );
        assert_eq!(
            leg.trader,
            addr("6LXutJvKUw8Q5ue2gCgKHQdAN4suWW8awzFVC6XCguFx")
        );
        let fees: Vec<_> = leg.fees.iter().map(|f| (f.kind, f.mint, f.atoms)).collect();
        assert_eq!(fees, [(FeeKind::Other, NATIVE_MINT, 183_531)]);
        assert_eq!(
            leg.reserves_after,
            Some([63_251_807_643, 553_343_901_396_910_926])
        );
        let [Launch::Trade(t)] = d.launches() else {
            panic!("one trade: {:?}", d.launches());
        };
        let r = t.reserves.expect("the pool after it");
        assert_eq!((t.mint, t.curve), (coin, Some(pool)));
        assert_eq!(
            (r.virtual_base, r.virtual_quote),
            (553_343_901_396_910_926, 63_251_807_643)
        );
    });
    decoded(&read(tx::PRO_SALE), |d, _| {
        let leg = &d.legs()[0];
        assert_eq!(leg.reserves_after, Some([29_230_976_288_980, 49_998_331]));
        assert_eq!(
            leg.fees.iter().map(|f| f.atoms).collect::<Vec<_>>(),
            [50_279]
        );
    });
    decoded(&read(tx::CREATE), |d, _| {
        let leg = &d.legs()[0];
        assert!(leg.fees.is_empty());
        let creates: Vec<_> = d
            .launches()
            .iter()
            .filter_map(|l| match l {
                Launch::Create(c) => Some((c.mint, c.curve, c.creator, c.quote, c.decimals)),
                _ => None,
            })
            .collect();
        let coin = addr("9DmQbJ5W2uPBdxtvKAApRmHrspTiQQAB4RDKvqD35777");
        let creator = addr("3QnZ2b2gSNBVaftuXMBE73AYYfJ6776qdcWNQ8LAw3U4");
        assert_eq!(
            creates,
            [(coin, leg.pool, Some(creator), Some(NATIVE_MINT), Some(9))]
        );
        assert_eq!(leg.trader, creator);
    });
}

/// **Without its lines, the same leg with no fee and no reserves**: a
/// transaction without logs.
#[test]
fn a_trade_without_its_lines_is_the_same_leg() {
    for name in tx::ALL {
        let buf = read(name);
        let mut bare = buf.clone();
        bare.logs = None;
        assert_eq!(read_back(&bare), read_back(&buf), "{name}");
        decoded(&bare, |d, _| {
            assert!(
                d.legs()
                    .iter()
                    .all(|l| l.fees.is_empty() && l.reserves_after.is_none()),
                "{name}"
            );
        });
    }
}

/// **The event is held to what moved**, each check seen red on itself
/// taken away: another amount in or out, either way, is `Unbalanced`; a
/// trade that logged none of its event or two, or one cut short, is
/// `Layout`. Without the balances no call is handed over.
#[test]
fn an_event_that_disagrees_is_refused() {
    let unbalanced = (vec![], vec![Undecoded::Unbalanced]);
    let layout = (vec![], vec![Undecoded::Layout]);
    // base_in 48, base_out 56, quote_in 64, quote_out 72; the fee at 32.
    for (name, at) in [
        (tx::BUY, 56),
        (tx::BUY, 64),
        (tx::BUY, 48),
        (tx::BUY, 72),
        (tx::SALE, 48),
        (tx::SALE, 72),
        (tx::SALE, 32),
        (tx::SALE, 56),
        (tx::SALE, 64),
    ] {
        let b = with_event(&read(name), |bytes| add(bytes, at, 1));
        assert_eq!(read_back(&b), unbalanced, "{name} at {at}");
    }
    let buf = read(tx::BUY);
    let at = first_event(&buf);
    let mut none = buf.clone();
    none.logs.as_mut().expect("the logs").remove(at);
    assert_eq!(read_back(&none), layout);
    let mut two = buf.clone();
    let line = two.logs.as_ref().expect("the logs")[at].clone();
    two.logs.as_mut().expect("the logs").insert(at, line);
    assert_eq!(read_back(&two), layout);
    assert_eq!(read_back(&with_event(&buf, |b| b.truncate(79))), layout);
    let mut blind = buf.clone();
    blind.tokens = None;
    assert_eq!(
        read_back(&blind),
        (vec![], vec![Undecoded::Needs(Needs::TOKENS)])
    );
}

/// **A trade whose transfers are not there is refused**: one that moved
/// its input and no output, or two inputs, is `Unbalanced`.
#[test]
fn a_trade_without_its_two_transfers_is_refused() {
    let buf = read(tx::PRO_SALE);
    let trade = program_calls(&buf)
        .into_iter()
        .find(|&i| matches!(Layout::of(&buf.calls[i].data), Some(Layout::Trade { .. })))
        .expect("a trade");
    // The trader's account of SOL named as another: the SOL the vault
    // sent reaches none of the trader's.
    let mut b = buf.clone();
    let base = b.calls[trade].accounts[8];
    b.calls[trade].accounts[9] = base;
    assert_eq!(read_back(&b), (vec![], vec![Undecoded::Unbalanced]));
    // A create whose buy paid and got nothing, read without its lines.
    let mut b = read(tx::CREATE);
    b.logs = None;
    let create = program_calls(&b)
        .into_iter()
        .find(|&i| Layout::of(&b.calls[i].data) == Some(Layout::Create))
        .expect("a create");
    let payer = b.calls[create].accounts[3];
    b.calls[create].accounts[7] = payer;
    assert_eq!(read_back(&b), (vec![], vec![Undecoded::Unbalanced]));
}

/// **What the coin withheld in the trader's account is not the
/// trader's**: none of the recorded trades withholds (a standard pool
/// takes it back into the account), so the buy's account is given 259
/// atoms before that left it by no transfer, as a coin withholds them;
/// the leg's output is the vault's less them.
#[test]
fn what_the_coin_withheld_is_not_the_traders() {
    let mut b = read(tx::BUY);
    let trade = program_calls(&b)
        .into_iter()
        .find(|&i| matches!(Layout::of(&b.calls[i].data), Some(Layout::Trade { .. })))
        .expect("a trade");
    let account = b.calls[trade].accounts[8];
    let balance = b
        .tokens
        .as_mut()
        .expect("the balances")
        .iter_mut()
        .find(|t| t.account == account)
        .expect("the trader's account of the coin");
    assert_eq!((balance.before, balance.after), (None, Some(0)));
    balance.before = Some(259);
    let (legs, undecoded) = read_back(&b);
    assert_eq!(undecoded, []);
    assert_eq!(legs[0].3, 144_395_176_826_159 - 259);
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn unbase64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for &c in text.trim_end_matches('=').as_bytes() {
        let v = ALPHABET.iter().position(|&a| a == c)? as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn base64(bytes: &[u8]) -> String {
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}
