//! **What the decoder reads of Boop.fun's calls**, on transactions mainnet
//! ran (`tests/data/tx/`, each a `TxBuf` file named by its hash, with the
//! transaction's log lines, which hold the program's events), and on those
//! transactions changed where a proof needs bytes the chain never wrote.

use std::path::Path;

use dad_decode::walk::NATIVE_MINT;
use dad_decode::{
    Address, Decode, Decoded, Decoders, FeeKind, Kind, Launch, Leg, Scratch, Span, Tx, TxBuf,
    Undecoded,
};
use dad_venue::Venue;
use dad_venue_boop_fun::decode::{discriminator, Layout, DECODER};
use dad_venue_boop_fun::program::{self, instruction, PROGRAM};
use dad_venue_boop_fun::MODULE;

/// The first buy of a coin, top level: its fee vault is made in the call
/// (`2oA3teak…`).
const FIRST_BUY: &str = "7d324df7feec31134b87eba2dfe2bf1e8fdc4e1465a238cb7786bdb3b4a16687";
/// A sale, top level (`3UWxkNpo…`).
const SALE: &str = "10919ef8b3d9ac95767726efd4616b82a90c90fa3757e8897dba159490c1c82c";
/// A buy an aggregator's route makes (`3ELfVSEX…`).
const ROUTED_BUY: &str = "29e2f314e18b017c8b563359f4d0c9d8436fef9208d7b61245ac0c168acf7db0";
/// A sale an aggregator's route makes (`2G8J3ah5…`).
const ROUTED_SALE: &str = "e671799033e12fe0a6926bedad4f38503e1f08789595b5501ea8d72f99d71a1c";
/// A coin created and its curve deployed (`2V9HztLS…`).
const CREATE: &str = "4d4581db9e81a7906b1f44e8d94255c46d9f8b8c1aa193295b119b7831395a8c";
/// A curve graduated (`wvGJT8jG…`).
const GRADUATE: &str = "58b07676dd92669b048146c7700cfd18e4b75e451cb391c9be1b96f767e83a48";

/// Each recorded trade, whether it is a buy.
const TRADES: [(&str, bool); 4] = [
    (FIRST_BUY, true),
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

/// The one leg of `buf`, every call read.
fn leg(buf: &TxBuf) -> Leg {
    decoded(buf, |d, _| {
        assert_eq!(d.undecoded(), []);
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        assert!(matches!(d.launches(), [Launch::Trade(t)]
            if Some(t.mint) == leg.base && t.curve == leg.pool && t.reserves.is_none()));
        *leg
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
/// is the hash of its name, with its layout.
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
    for (name, layout) in [
        ("buy_token", Some(Layout::Trade { buy: true })),
        ("sell_token", Some(Layout::Trade { buy: false })),
        ("create_token", Some(Layout::Create)),
        ("create_token_fallback", Some(Layout::Create)),
        ("deploy_bonding_curve", Some(Layout::Deploy)),
        ("deploy_bonding_curve_fallback", Some(Layout::Deploy)),
        ("graduate", Some(Layout::Graduate)),
        ("split_trading_fees", None),
    ] {
        assert_eq!(Layout::of(&sighash("global", name)), layout, "{name}");
    }
    assert_eq!(Layout::of(&instruction::BUY[..7]), None);
    assert_eq!(
        discriminator::TOKEN_BOUGHT,
        sighash("event", "TokenBoughtEvent")
    );
    assert_eq!(
        discriminator::TOKEN_SOLD,
        sighash("event", "TokenSoldEvent")
    );
}

/// **Each trade's two sides are what left the trader and what reached it**:
/// its coins what the balances say its account moved, its fee what reached
/// the curve's fee vault, its lamports with the fee what the curve's SOL
/// vault moved; its pool the coin's own curve.
#[test]
fn each_side_is_what_left_or_reached_the_trader() {
    for (name, buy) in TRADES {
        let buf = read(name);
        let l = leg(&buf);
        let mint = l.base.expect("a coin");
        assert_eq!(l.pool, program::curve(&mint), "{name}");
        let (sol, coins) = if buy {
            (l.input, l.output)
        } else {
            (l.output, l.input)
        };
        assert_eq!((sol.mint, coins.mint), (NATIVE_MINT, mint), "{name}");
        assert_eq!(coins.decimals, Some(9), "{name}");
        let fees: Vec<_> = l.fees.iter().copied().collect();
        let [fee] = fees[..] else {
            panic!("{name}: one fee: {fees:?}");
        };
        assert_eq!((fee.kind, fee.mint), (FeeKind::Protocol, NATIVE_MINT));
        let [_, sol_vault, fee_vault] = program::vaults(&mint).expect("the vaults");
        assert_eq!(fee.recipient, Some(fee_vault), "{name}");
        decoded(&buf, |_, tx| {
            let place = |key: &Address| tx.keys.iter().position(|k| k == key).expect("a key");
            let l = tx.lamports.expect("the lamports");
            let moved = |key: &Address| {
                let i = place(key);
                i128::from(l.after[i]) - i128::from(l.before[i])
            };
            let curve = moved(&sol_vault);
            let (atoms, fee) = (i128::from(sol.atoms), i128::from(fee.atoms));
            assert_eq!(
                curve,
                if buy { atoms - fee } else { -(atoms + fee) },
                "{name}"
            );
            let account = place(&coins.account.expect("a token account"));
            let balance = tx
                .tokens
                .expect("the balances")
                .iter()
                .find(|b| usize::from(b.account) == account)
                .expect("the trader's balance");
            let change =
                i128::from(balance.after.unwrap_or(0)) - i128::from(balance.before.unwrap_or(0));
            let atoms = i128::from(coins.atoms);
            assert_eq!(change, if buy { atoms } else { -atoms }, "{name}");
        });
    }
    // Numbers read off the first buy: 50,000,000 lamports given, one in a
    // hundred of them the fee.
    let l = leg(&read(FIRST_BUY));
    let fee: Vec<u64> = l.fees.iter().map(|f| f.atoms).collect();
    assert_eq!((l.input.atoms, fee), (50_000_000, vec![500_000]));
}

/// **A trade without its lines is the same leg from what moved**, a buy and
/// a sale, top level and under a route; and a move the program does not
/// make is `Unbalanced`.
#[test]
fn a_trade_without_its_lines_is_the_same_leg() {
    for (name, _) in TRADES {
        let buf = read(name);
        let mut bare = buf.clone();
        bare.logs = None;
        assert_eq!(leg(&bare), leg(&buf), "{name}");
    }
    // The curve's lamports sent to its token vault.
    for name in [FIRST_BUY, SALE] {
        let mut buf = read(name);
        buf.logs = None;
        let at = leg(&buf).at;
        let program = buf.keys.iter().position(|k| *k == PROGRAM).expect("a key");
        let call = buf
            .calls
            .iter()
            .find(|c| usize::from(c.program) == program)
            .expect("the call");
        let (held, sol) = (call.accounts[3], call.accounts[4]);
        let moved = buf
            .calls
            .iter_mut()
            .find(|c| c.outer == at.outer && c.inner.is_some() && c.accounts.contains(&sol))
            .expect("the curve's lamports");
        for a in moved.accounts.iter_mut().filter(|a| **a == sol) {
            *a = held;
        }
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
/// another coin, of another trader, of the other kind of trade, cut short,
/// not there, or said twice, each `Layout`, nothing kept.
#[test]
fn an_event_that_does_not_agree_with_its_call_is_layout() {
    for name in [FIRST_BUY, SALE] {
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
        // The event's name, then the coin, three numbers and the trader.
        for (what, at) in [("kind", 0), ("coin", 8), ("trader", 8 + 56)] {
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
/// and with neither of the last two where no call deploys its curve.
#[test]
fn a_create_is_read_with_its_curve() {
    let mut buf = read(CREATE);
    let mint = Address::from_str_const("JsdAu467RcKvhiP9GhV6JYHiV4DBgwJUitrW7NDboop");
    let created = |buf: &TxBuf| {
        decoded(buf, |d, tx| {
            assert_eq!((d.undecoded(), d.legs()), (&[][..], &[][..]));
            let [Launch::Create(c)] = d.launches() else {
                panic!("one create: {:?}", d.launches());
            };
            let text = |s: Option<Span>| {
                let s = s.expect("a text");
                d.text(tx, s).expect("its bytes").to_string()
            };
            assert_eq!((c.mint, c.quote), (mint, Some(NATIVE_MINT)));
            assert_eq!(
                (text(c.name), text(c.symbol)),
                ("fold".into(), "FOLD".into())
            );
            assert_eq!(
                text(c.uri),
                format!("https://metadata.boop.fun/{mint}/metadata.json")
            );
            (c.curve, c.creator)
        })
    };
    let (curve, creator) = created(&buf);
    assert_eq!(curve, program::curve(&mint));
    assert!(creator.is_some());
    let deploy = buf
        .calls
        .iter_mut()
        .find(|c| {
            c.data
                .starts_with(&discriminator::DEPLOY_BONDING_CURVE_FALLBACK)
        })
        .expect("the curve deployed");
    deploy.data[0] ^= 1;
    assert_eq!(created(&buf), (None, None));
}

/// **A curve graduated is its coin's curve complete.**
#[test]
fn a_graduation_completes_the_curve() {
    decoded(&read(GRADUATE), |d, _| {
        assert_eq!(d.undecoded(), []);
        let [Launch::Complete(c)] = d.launches() else {
            panic!("one complete: {:?}", d.launches());
        };
        assert_eq!(c.curve, program::curve(&c.mint));
        assert_eq!(c.quote, Some(NATIVE_MINT));
    });
}
