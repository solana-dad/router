//! **What the decoder reads of Raydium LaunchLab's calls**, on
//! transactions mainnet ran (`tests/data/tx/`, each a `TxBuf` file named
//! by its hash, with the transaction's log lines and token balances), and
//! on those transactions changed byte by byte where a proof needs bytes
//! the chain never wrote.

use std::path::{Path, PathBuf};

use dad_decode::walk::NATIVE_MINT;
use dad_decode::{
    Address, Decode, Decoded, Decoders, FeeKind, Kind, Launch, Needs, Scratch, TxBuf, Undecoded,
};
use dad_venue::Venue;
use dad_venue_raydium_launchlab::decode::{discriminator, Layout, TradeEvent, DECODER};
use dad_venue_raydium_launchlab::program::{instruction, AUTHORITY, PROGRAM};
use dad_venue_raydium_launchlab::MODULE;

/// The files of the transactions read here: what each is.
mod tx {
    /// A curve made under Token-2022 (`initialize_with_token_2022`), then
    /// a buy of all it sells, its output pinned, that completes it
    /// (`bfRNzgqa…`).
    pub const CREATE_AND_COMPLETE: &str =
        "a6b44ef7efb374348dc40acdd03b454e327a76aafe7a948e06760d2f3340432f";
    /// A buy of a pinned amount of coin, in a stock token of Token-2022
    /// (`29UN2j6z…`).
    pub const BUY_EXACT_OUT: &str =
        "0bcf189edff99a5e4f3b512d6483554ea69e4006541486a453c14812f9c7fc57";
    /// A buy with SOL of a coin of the token program, top level.
    pub const BUY: &str = "88329419db3c22c667e110ce7ad0b9f82d62cf5508866c813be8552a3fd8449b";
    /// A sale of a coin of the token program for SOL, top level.
    pub const SALE: &str = "8594f8748e201e4a644468b7a9e3ede63659c2ffdc5e703e24a124fad8703fad";
    /// A sale of a coin of Token-2022 that withholds a part of each
    /// transfer, for a stock token: the curve's vault received less than
    /// the trader sent.
    pub const SALE_WITHHELD: &str =
        "a38daef6dc45788d014ea0d7ff4f907ac8e027b87b6ea8d080e151a9279c037f";
    /// A buy where both mints withhold: what the trader sent of the quote
    /// is more than reached the vault, and what reached the trader of the
    /// coin less than the vault sent (`4HkFojY5…`).
    pub const BUY_BOTH_WITHHELD: &str =
        "dfb6a0597438ab4e50f0b1207207ff62e9551a59623c2e56f975ccc2da7f231c";
    /// A curve made with `initialize_v2`, then its creator's buy.
    pub const CREATE_V2: &str = "b364d223445d9d35c401e7fda705959f093dffe9908ba5252721c229387d41e1";
}

fn addr(s: &str) -> Address {
    s.parse().expect("an address")
}

fn transaction_dirs() -> [PathBuf; 2] {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    [
        root.join("tests/data/tx"),
        root.join("../../conformance/transactions/raydium-launchlab"),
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

/// The same, written as the addresses' text.
type Pin<'a> = (&'a str, u64, &'a str, u64);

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

/// The place among `buf`'s calls of the event the swap or create at `i`
/// logged by calling itself.
fn event_call(buf: &TxBuf, i: usize, disc: [u8; 8]) -> usize {
    (i + 1..buf.calls.len())
        .find(|&j| {
            buf.calls[j].program == buf.calls[i].program
                && buf.calls[j].data.get(8..16) == Some(&disc[..])
        })
        .expect("the call's event")
}

/// `buf` with the bytes of the first trade event changed by `change`
/// (its payload past the tag and the discriminator).
fn with_trade_event(buf: &TxBuf, change: impl FnOnce(&mut [u8])) -> TxBuf {
    let mut b = buf.clone();
    let swap = program_calls(&b)
        .into_iter()
        .find(|&i| matches!(Layout::of(&b.calls[i].data), Some(Layout::Swap { .. })))
        .expect("a swap");
    let at = event_call(&b, swap, discriminator::TRADE_EVENT);
    change(&mut b.calls[at].data[16..]);
    b
}

/// **The decoder is the module's curve**: its names and program are the
/// module's `Info`'s; it launches coins, the curves' vault authority never
/// trades, and it needs the token balances.
#[test]
fn the_decoder_is_the_modules_curve() {
    let (identity, info) = (DECODER.identity(), MODULE.info());
    assert_eq!(
        (identity.name, identity.label, identity.aliases),
        (info.name, info.label, info.aliases)
    );
    assert_eq!(identity.programs, [info.program]);
    assert_eq!(identity.kind, Kind::Launch);
    assert_eq!(identity.never_traders, [AUTHORITY]);
    assert_eq!(DECODER.needs(), Needs::TOKENS);
}

/// **Every discriminator the decoder reads is the hash of its name**, and
/// each instruction has its layout.
#[test]
fn the_discriminators_are_the_hashes_of_their_names() {
    for (d, ns, name) in [
        (discriminator::INITIALIZE, "global", "initialize"),
        (discriminator::INITIALIZE_V2, "global", "initialize_v2"),
        (
            discriminator::INITIALIZE_WITH_TOKEN_2022,
            "global",
            "initialize_with_token_2022",
        ),
        (discriminator::TRADE_EVENT, "event", "TradeEvent"),
        (discriminator::POOL_CREATE_EVENT, "event", "PoolCreateEvent"),
    ] {
        assert_eq!(d, sighash(ns, name), "{name}");
    }
    for (data, buy, exact_in) in [
        (instruction::BUY_EXACT_IN, true, true),
        (instruction::BUY_EXACT_OUT, true, false),
        (instruction::SELL_EXACT_IN, false, true),
        (instruction::SELL_EXACT_OUT, false, false),
    ] {
        assert_eq!(Layout::of(&data), Some(Layout::Swap { buy, exact_in }));
    }
    assert_eq!(
        Layout::of(&discriminator::INITIALIZE_V2),
        Some(Layout::Create)
    );
    assert_eq!(Layout::of(&instruction::BUY_EXACT_IN[..7]), None);
}

/// **Each swap's two sides are what left the trader and what reached
/// it**, read by hand from the transfers under its call: the input what
/// the trader's account sent into the curve's vault, the event's input
/// or, where its mint withholds, more; the output what the vault sent,
/// less what a Token-2022 coin withheld in the trader's account. Seen red
/// on the input booked as the event's (`SALE_WITHHELD` 92,859,022 sent,
/// 91,930,431 arrived) and on the output booked as the vault's.
#[test]
fn each_side_is_what_left_or_reached_the_trader() {
    let cases: [(&str, Pin); 7] = [
        (
            tx::BUY,
            (
                "So11111111111111111111111111111111111111112",
                99_990_000,
                "DHfkiCdYwsDGfGRBAd9qq6KR27cWbV6FuMH56rAoNbzw",
                2_495_282_483_118,
            ),
        ),
        (
            tx::SALE,
            (
                "H1zLBG7vjuF9XxQkwiCoHWnkyXgUGC5AhTYSihvA8i3h",
                12_808_929_914_500,
                "So11111111111111111111111111111111111111112",
                435_263_408,
            ),
        ),
        (
            tx::SALE_WITHHELD,
            (
                "A7znQdEKHmp4gdqY99KdGjUZtBw6xF9NAi7TzfMg6Dqu",
                92_859_022,
                "XsoCS1TfEyfFhfvj8EtZ528L3CaKBDBRqRapnBbDF2W",
                35,
            ),
        ),
        (
            tx::BUY_BOTH_WITHHELD,
            (
                "PreweJYECqtQwBtpxHL171nL2K6umo692gTm7Q3rpgF",
                21_170_694,
                "7KnK5BSbmNYyS3xEHJxAuQhCUNwMj6766pjooVpS3WfA",
                13_938_293_695_181,
            ),
        ),
        (
            tx::BUY_EXACT_OUT,
            (
                "Xsc9qvGR1efVDFGLrVsmkzv3qi45LTBjeUKSPmx9qEh",
                9_961_506,
                "CtWMoUkfLxokF8k6Uds2eqLCj4KmxhkLdxtvmRo85XgW",
                3_155_396_096_107,
            ),
        ),
        (
            tx::CREATE_AND_COMPLETE,
            (
                "So11111111111111111111111111111111111111112",
                101_522_842_640,
                "77BA979Gn9yN911CW5Kn5RPpNbVk1z6wtVQkQQt56uHM",
                750_000_000_000_000,
            ),
        ),
        (
            tx::CREATE_V2,
            (
                "So11111111111111111111111111111111111111112",
                1_000_000_000,
                "H1zLBG7vjuF9XxQkwiCoHWnkyXgUGC5AhTYSihvA8i3h",
                33_858_563_466_222,
            ),
        ),
    ];
    for (name, (input, paid, output, got)) in cases {
        let (legs, undecoded) = read_back(&read(name));
        assert_eq!(undecoded, [], "{name}");
        assert_eq!(legs, [(addr(input), paid, addr(output), got)], "{name}");
    }
    // The event of the sale says what reached the vault.
    decoded(&read(tx::SALE_WITHHELD), |d, tx| {
        let cx = d.cx(tx).expect("a read transaction");
        let e = cx
            .events(d.legs()[0].at)
            .find_map(|(_, data)| TradeEvent::read(&data[8..]))
            .expect("its event");
        assert_eq!(e.amount_in, 91_930_431);
    });
}

/// **A leg is the curve's, prices the coin, and says its fees and the
/// curve after it**, as the event states them: the protocol's, the
/// platform's and the creator's parts of the fee, in the quote, a part of
/// nothing not listed; after the swap, what is left to sell and what was
/// raised; the curve's pair it prices on beside it. The completing buy
/// leaves nothing to sell and says so, and a complete beside its trade.
#[test]
fn a_leg_says_its_curve_fees_and_reserves() {
    decoded(&read(tx::CREATE_AND_COMPLETE), |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        let coin = addr("77BA979Gn9yN911CW5Kn5RPpNbVk1z6wtVQkQQt56uHM");
        let curve = addr("8DRmKy3wj9tGKX3Y2w75Y9dYAnmSwF3FMWgXWdfgarQB");
        assert_eq!(
            (leg.pool, leg.base, leg.program),
            (Some(curve), Some(coin), PROGRAM)
        );
        assert_eq!(
            leg.trader,
            addr("BobHx9aYNqXWWufGkoB4Lpak5juVwdfhsVpjvHCz2XBh")
        );
        let fees: Vec<_> = leg.fees.iter().map(|f| (f.kind, f.mint, f.atoms)).collect();
        assert_eq!(
            fees,
            [
                (FeeKind::Protocol, NATIVE_MINT, 253_807_107),
                (FeeKind::Platform, NATIVE_MINT, 761_421_320),
                (FeeKind::Creator, NATIVE_MINT, 507_614_213),
            ]
        );
        assert_eq!(leg.reserves_after, Some([100_000_000_000, 0]));
        let kinds: Vec<_> = d
            .launches()
            .iter()
            .map(|l| match l {
                Launch::Create(c) => ("create", c.mint),
                Launch::Trade(t) => {
                    let r = t.reserves.expect("the curve after it");
                    assert_eq!(
                        (r.virtual_base, r.virtual_quote, r.real_base, r.real_quote),
                        (
                            375_000_000_000_000,
                            150_000_000_000,
                            Some(0),
                            Some(100_000_000_000)
                        )
                    );
                    ("trade", t.mint)
                }
                Launch::Complete(c) => {
                    assert_eq!((c.curve, c.quote), (Some(curve), Some(NATIVE_MINT)));
                    ("complete", c.mint)
                }
                Launch::Migrate(m) => ("migrate", m.mint),
            })
            .collect();
        assert_eq!(
            kinds,
            [("create", coin), ("trade", coin), ("complete", coin)]
        );
    });
    // A swap that leaves the curve selling is no complete.
    decoded(&read(tx::BUY), |d, _| {
        assert!(d
            .launches()
            .iter()
            .all(|l| !matches!(l, Launch::Complete(_))));
        let fees: Vec<_> = d.legs()[0].fees.iter().map(|f| f.kind).collect();
        assert_eq!(fees, [FeeKind::Protocol, FeeKind::Platform]);
    });
}

/// **A curve made is read from its event**: its coin, curve, creator and
/// quote, the texts, places and supply the creator gave it, the texts
/// read back from the event's bytes.
#[test]
fn a_curve_made_is_read_from_its_event() {
    for (name, mint, creator, texts) in [
        (
            tx::CREATE_AND_COMPLETE,
            "77BA979Gn9yN911CW5Kn5RPpNbVk1z6wtVQkQQt56uHM",
            "FsNDQqkHjZ1R1VubyBmX7DnwK7JkhnxeGmCjpWCBwMkN",
            (9, 4, 92),
        ),
        (
            tx::CREATE_V2,
            "H1zLBG7vjuF9XxQkwiCoHWnkyXgUGC5AhTYSihvA8i3h",
            "EUD4Ef29HkEuNufvMV9PvgW1igFxm3W1yAVHLwFSn3GU",
            (9, 5, 80),
        ),
    ] {
        decoded(&read(name), |d, tx| {
            let creates: Vec<_> = d
                .launches()
                .iter()
                .filter_map(|l| match l {
                    Launch::Create(c) => Some(*c),
                    _ => None,
                })
                .collect();
            let [c] = creates[..] else {
                panic!("{name}: one create: {creates:?}");
            };
            assert_eq!(
                (c.mint, c.creator),
                (addr(mint), Some(addr(creator))),
                "{name}"
            );
            assert_eq!(
                (c.quote, c.decimals, c.supply),
                (Some(NATIVE_MINT), Some(6), Some(1_000_000_000_000_000))
            );
            let text = |s| d.text(tx, s).expect("a text").to_string();
            let (n, s, u) = (
                text(c.name.expect("a name")),
                text(c.symbol.expect("a symbol")),
                text(c.uri.expect("an address")),
            );
            assert_eq!((n.len(), s.len(), u.len()), texts, "{name}: {n} {s} {u}");
            assert!(u.starts_with("http"), "{name}: {u}");
        });
    }
}

/// **The events are calls of the program**: a transaction without logs
/// reads the same legs and launches. Without the token balances no call
/// is handed over.
#[test]
fn the_events_need_no_logs_and_the_face_needs_the_balances() {
    for name in [tx::CREATE_AND_COMPLETE, tx::BUY_BOTH_WITHHELD, tx::SALE] {
        let buf = read(name);
        let mut bare = buf.clone();
        bare.logs = None;
        assert_eq!(read_back(&bare), read_back(&buf), "{name}");
        let mut blind = buf.clone();
        blind.tokens = None;
        let (legs, undecoded) = read_back(&blind);
        assert!(legs.is_empty(), "{name}");
        assert!(
            undecoded
                .iter()
                .all(|u| *u == Undecoded::Needs(Needs::TOKENS)),
            "{name}"
        );
        assert!(!undecoded.is_empty(), "{name}");
    }
}

/// **An event is held to its instruction and to what moved**, each check
/// seen red on itself taken away: another curve, another way or another
/// pin is `Layout`; an output the vault did not send, or an input more
/// than the trader's account sent, is `Unbalanced`; a status past 0 is a
/// complete, and 0 none.
#[test]
fn an_event_that_disagrees_is_refused() {
    let buf = read(tx::BUY);
    // The curve: the first 32 bytes.
    let other_curve = with_trade_event(&buf, |p| p[0] ^= 1);
    assert_eq!(read_back(&other_curve), (vec![], vec![Undecoded::Layout]));
    // The way: 0 a buy, 1 a sale, 2 nothing.
    for (way, why) in [(1, Undecoded::Layout), (2, Undecoded::Layout)] {
        let b = with_trade_event(&buf, |p| p[136] = way);
        assert_eq!(read_back(&b), (vec![], vec![why]), "way {way}");
    }
    // The pin: 0 the output's, which this buy did not pin.
    let pinned = with_trade_event(&buf, |p| p[138] = 0);
    assert_eq!(read_back(&pinned), (vec![], vec![Undecoded::Layout]));
    // The output (at 32 + 8 · 8) and the input (32 + 7 · 8).
    let more_out = with_trade_event(&buf, |p| p[96] = p[96].wrapping_add(1));
    assert_eq!(read_back(&more_out), (vec![], vec![Undecoded::Unbalanced]));
    let more_in = with_trade_event(&buf, |p| p[88] = p[88].wrapping_add(1));
    assert_eq!(read_back(&more_in), (vec![], vec![Undecoded::Unbalanced]));
    // A curve that says it has sold more than it sells does not read.
    let oversold = with_trade_event(&buf, |p| p[32..40].copy_from_slice(&0u64.to_le_bytes()));
    assert_eq!(read_back(&oversold), (vec![], vec![Undecoded::Layout]));
    // Cut before its status.
    let mut short = buf.clone();
    let at = event_call(&short, program_calls(&short)[0], discriminator::TRADE_EVENT);
    short.calls[at].data.truncate(16 + 137);
    assert_eq!(read_back(&short), (vec![], vec![Undecoded::Layout]));
    // The status of the completing buy, put back to 0: no complete.
    let still = with_trade_event(&read(tx::CREATE_AND_COMPLETE), |p| p[137] = 0);
    decoded(&still, |d, _| {
        assert_eq!(d.undecoded(), []);
        assert!(d
            .launches()
            .iter()
            .all(|l| !matches!(l, Launch::Complete(_))));
    });
}

/// **A create's event is held to its instruction**: another creator or
/// another curve is `Layout`, and nothing of the call is kept.
#[test]
fn a_create_that_disagrees_is_refused() {
    let buf = read(tx::CREATE_V2);
    let create = program_calls(&buf)
        .into_iter()
        .find(|&i| Layout::of(&buf.calls[i].data) == Some(Layout::Create))
        .expect("a create");
    let at = event_call(&buf, create, discriminator::POOL_CREATE_EVENT);
    for byte in [16, 16 + 32] {
        let mut b = buf.clone();
        b.calls[at].data[byte] ^= 1;
        decoded(&b, |d, _| {
            assert_eq!(
                d.undecoded().iter().map(|(_, u)| *u).collect::<Vec<_>>(),
                [Undecoded::Layout]
            );
            assert!(d.launches().iter().all(|l| !matches!(l, Launch::Create(_))));
        });
    }
}
