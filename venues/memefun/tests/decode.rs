//! **What the decoder reads of MemeFun's calls**, on transactions mainnet
//! ran (`tests/data/tx/`, each a `TxBuf` file named by its hash, with the
//! transaction's log lines), and on those transactions changed where a proof
//! needs bytes the chain never wrote.

use std::path::Path;

use dad_decode::walk::NATIVE_MINT;
use dad_decode::{
    Address, Decode, Decoded, Decoders, Kind, Launch, Leg, Scratch, Span, Tx, TxBuf, Undecoded,
};
use dad_venue::Venue;
use dad_venue_memefun::decode::{discriminator, Layout, DECODER};
use dad_venue_memefun::program::{self, PROGRAM};
use dad_venue_memefun::MODULE;

/// A buy, top level (`2Df3MNVt…`).
const BUY: &str = "5fcee4aeeb4f2a7cc88b0f62f47cbc8a179732549831eec99de7d8bd04b0177e";
/// A sale, top level (`3estnfgZ…`).
const SALE: &str = "54a4a5534ac4e05281d9c1f2fbda7d2a195cda13baab0923a80be498c326d66b";
/// A buy an aggregator's route makes, by `swap` (`h1coGkAb…`).
const ROUTED_BUY: &str = "33bca71945893d7afff7cd9dd52ed13995e2a3b1f02202d7769719aca7ed5396";
/// A sale an aggregator's route makes, by `swap` (`637rMves…`).
const ROUTED_SALE: &str = "e4228924e3a606928a0d1b8acbec71e32139ded20b274df15608062b370c4f37";
/// A coin created and its creator's first buy (`2ZBJbH9v…`).
const CREATE: &str = "97557cd0248a98cc340d9e6d1df521cf3c3ead2f91e3e193699af7713e275c7c";

/// Each recorded trade, whether it is a buy.
const TRADES: [(&str, bool); 4] = [
    (BUY, true),
    (ROUTED_BUY, true),
    (SALE, false),
    (ROUTED_SALE, false),
];

fn read(name: &str) -> TxBuf {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/data/tx/{name}.dadtx"));
    let bytes = std::fs::read(path).expect("a recorded transaction");
    TxBuf::named(name, &bytes).expect("a file named by its hash")
}

fn decoded<T>(buf: &TxBuf, check: impl FnOnce(&Decoded, &Tx<'_>) -> T) -> T {
    static QUOTES: [Address; 1] = [NATIVE_MINT];
    let decoders = Decoders::new([&DECODER as &dyn Decode])
        .expect("a registry")
        .with_quotes(&QUOTES);
    let view = buf.view();
    let tx = view.tx();
    let mut scratch = Scratch::default();
    check(decoders.decode(&tx, &mut scratch), &tx)
}

/// The one leg of `buf`, every call read, and whether the curve's trade
/// beside it states the reserves.
fn leg(buf: &TxBuf) -> (Leg, bool) {
    decoded(buf, |d, _| {
        assert_eq!(d.undecoded(), []);
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        let [Launch::Trade(t)] = d.launches() else {
            panic!("one trade: {:?}", d.launches());
        };
        assert_eq!((Some(t.mint), t.curve), (leg.base, leg.pool));
        (*leg, t.reserves.is_some())
    })
}

/// Why each call `buf` gives nothing of failed, nothing kept of any.
fn undecoded(buf: &TxBuf) -> Vec<Undecoded> {
    decoded(buf, |d, _| {
        assert!(d.legs().iter().all(|l| l.program != PROGRAM), "a leg kept");
        assert!(d.launches().is_empty(), "a launch kept");
        d.undecoded().iter().map(|(_, why)| *why).collect()
    })
}

fn sighash(namespace: &str, name: &str) -> [u8; 8] {
    let digest = dad_wire::pda::sha256v(&[namespace.as_bytes(), b":", name.as_bytes()]);
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest[..8]);
    out
}

/// **The decoder is the module's curve**, and every discriminator it reads
/// is the hash of its name, with its layout; a swap that does not say its
/// way is `Layout`.
#[test]
fn the_decoder_is_the_modules_curve() {
    let (identity, info) = (DECODER.identity(), MODULE.info());
    assert_eq!(
        (identity.name, identity.label, identity.aliases),
        (info.name, info.label, info.aliases)
    );
    assert_eq!(identity.programs, [info.program]);
    assert_eq!(identity.kind, Kind::Launch);
    assert!(DECODER.needs().is_empty());
    let named = |name: &str| sighash("global", name).to_vec();
    for (name, layout) in [
        ("buy", Some(Layout::Own { buy: true })),
        ("sell", Some(Layout::Own { buy: false })),
        ("create_token", Some(Layout::Create)),
        ("claim_creator_fees", None),
    ] {
        assert_eq!(Layout::of(&named(name)), Ok(layout), "{name}");
    }
    for (way, layout) in [
        (0, Ok(Some(Layout::Swap { buy: false }))),
        (1, Ok(Some(Layout::Swap { buy: true }))),
        (2, Err(Undecoded::Layout)),
    ] {
        let data = [named("swap"), vec![0; 16], vec![way]].concat();
        assert_eq!(Layout::of(&data), layout, "{way}");
    }
    assert_eq!(Layout::of(&named("swap")), Err(Undecoded::Layout));
    assert_eq!(Layout::of(&named("buy")[..7]), Ok(None));
    assert_eq!(discriminator::TRADE_EVENT, sighash("event", "TradeEvent"));
}

/// **Each trade's two sides are what left the curve's vaults and what
/// reached them**, by the balances the transaction says; its pool the
/// coin's own curve; and without its lines the leg is the same, the
/// reserves alone not there.
#[test]
fn each_side_is_what_the_vaults_moved() {
    for (name, buy) in TRADES {
        let buf = read(name);
        let (l, reserves) = leg(&buf);
        assert!(reserves, "{name}");
        let mut bare = buf.clone();
        bare.logs = None;
        assert_eq!(leg(&bare), (l, false), "{name}");
        let mint = l.base.expect("a coin");
        assert_eq!(l.pool, program::curve(&mint), "{name}");
        let (sol, coins) = if buy {
            (l.input, l.output)
        } else {
            (l.output, l.input)
        };
        assert_eq!((sol.mint, coins.mint), (NATIVE_MINT, mint), "{name}");
        assert_eq!((sol.decimals, coins.decimals), (Some(9), Some(6)), "{name}");
        assert_eq!(l.fees.iter().count(), 0, "{name}");
        decoded(&buf, |_, tx| {
            let call = tx
                .calls
                .iter()
                .find(|c| c.at() == l.at)
                .expect("the trade's call");
            // The curve's own vaults, the second and third of its accounts.
            let change = |i: usize| {
                let b = tx
                    .tokens
                    .expect("the balances")
                    .iter()
                    .find(|b| b.account == call.accounts[i])
                    .expect("the vault's balance");
                i128::from(b.after.unwrap_or(0)) - i128::from(b.before.unwrap_or(0))
            };
            let sign = if buy { 1 } else { -1 };
            assert_eq!(change(2), sign * i128::from(sol.atoms), "{name}");
            assert_eq!(change(1), -sign * i128::from(coins.atoms), "{name}");
        });
    }
    // Numbers read off the sale: what the wallet was paid, 118 basis points
    // under the 1,325,738,711 lamports its event says.
    let (l, _) = leg(&read(SALE));
    let gross = 1_325_738_711u64;
    let fees = (gross * 118).div_ceil(10_000);
    assert_eq!(
        (l.input.atoms, l.output.atoms),
        (23_356_814_899_832, gross - fees)
    );
}

/// **A move the program does not make is `Unbalanced`**: the output sent
/// into the vault the input goes to.
#[test]
fn another_move_is_unbalanced() {
    for name in [BUY, SALE] {
        let mut buf = read(name);
        buf.logs = None;
        let at = leg(&buf).0.at;
        let moves: Vec<usize> = (0..buf.calls.len())
            .filter(|i| buf.calls[*i].outer == at.outer && buf.calls[*i].inner.is_some())
            .collect();
        let [into, out] = moves[..] else {
            panic!("{name}: two moves: {moves:?}");
        };
        buf.calls[out].accounts[2] = buf.calls[into].accounts[2];
        assert_eq!(undecoded(&buf), [Undecoded::Unbalanced], "{name}");
    }
}

/// A `Program data:` field in base64, one character of it moved by one.
fn changed(line: &str, byte: usize) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let head = "Program data: ".len();
    // The byte's own bits hold at least one whole character's place.
    let at = head + (byte * 4).div_ceil(3);
    let mut l = line.as_bytes().to_vec();
    let v = ABC.iter().position(|c| *c == l[at]).expect("base64");
    l[at] = ABC[(v + 1) % 64];
    String::from_utf8(l).expect("ASCII")
}

/// **An event that does not agree with its call is no record of it**: of
/// another coin, of another name, cut short, not there, or said twice, each
/// `Layout`, nothing kept.
#[test]
fn an_event_that_does_not_agree_with_its_call_is_layout() {
    for name in [BUY, SALE] {
        let buf = read(name);
        let i = buf
            .logs
            .as_ref()
            .expect("the logs")
            .iter()
            .position(|l| l.starts_with("Program data: "))
            .expect("the event's line");
        let with = |change: &dyn Fn(&mut Vec<String>)| {
            let mut b = buf.clone();
            change(b.logs.as_mut().expect("the logs"));
            undecoded(&b)
        };
        // The event's name, then the coin.
        for (what, at) in [("name", 0), ("coin", 8)] {
            let got = with(&|l| l[i] = changed(&l[i], at));
            assert_eq!(got, [Undecoded::Layout], "{name}: {what}");
        }
        let cut = with(&|l| {
            let at = "Program data: ".len() + 80;
            l[i].truncate(at);
        });
        assert_eq!(cut, [Undecoded::Layout], "{name}: cut");
        let twice = with(&|l| l.insert(i, l[i].clone()));
        assert_eq!(twice, [Undecoded::Layout], "{name}: twice");
        let none = with(&|l| {
            l.remove(i);
        });
        assert_eq!(none, [Undecoded::Layout], "{name}: none");
    }
}

/// **A coin created is read with its texts, its curve and its creator**,
/// and its creator's buy beside it.
#[test]
fn a_create_is_read_with_its_curve() {
    let mint = Address::from_str_const("5idqhDku4r4QR6R1vpivZpcR3hem6QJUvyMBmts2gdog");
    decoded(&read(CREATE), |d, tx| {
        assert_eq!((d.undecoded(), d.legs().len()), (&[][..], 1));
        let [Launch::Create(c), Launch::Trade(t)] = d.launches() else {
            panic!("a create and a trade: {:?}", d.launches());
        };
        let text = |s: Option<Span>| {
            let s = s.expect("a text");
            d.text(tx, s).expect("its bytes").to_string()
        };
        assert_eq!((c.mint, t.mint, c.quote), (mint, mint, Some(NATIVE_MINT)));
        assert_eq!((text(c.name), text(c.symbol)), ("dog".into(), "dog".into()));
        assert!(text(c.uri).starts_with("https://gateway.pinata.cloud/ipfs/"));
        assert_eq!(c.curve, program::curve(&mint));
        assert_eq!(c.creator, Some(d.legs()[0].trader));
    });
}
