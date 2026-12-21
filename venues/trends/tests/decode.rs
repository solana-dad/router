//! **What the decoder reads of Trends's calls**, on transactions mainnet
//! ran (`tests/data/tx/`, each a `TxBuf` file named by its hash, with the
//! transaction's log lines), and on those transactions changed where a proof
//! needs bytes the chain never wrote.

use std::path::Path;

use dad_decode::walk::NATIVE_MINT;
use dad_decode::{
    Address, Decode, Decoded, Decoders, FeeKind, Kind, Launch, Leg, Scratch, Span, Tx, TxBuf,
    Undecoded,
};
use dad_venue::Venue;
use dad_venue_trends::decode::{discriminator, Layout, DECODER};
use dad_venue_trends::program::{self, PROGRAM};
use dad_venue_trends::MODULE;

/// A buy an aggregator's route makes, the trader's own account paid the
/// share of the program's fee (`4ZzuTGah…`).
const ROUTED_BUY: &str = "b14e17c05b82260bf71357a850005953b48377ea949a116938875c9ec6c91227";
/// A sale, top level, no account named for the share (`2BTXxdyL…`).
const SALE: &str = "f4702f914ce340edec9d8344b83e4ef0966b58b34c393224433381599ef070d8";
/// A sale an aggregator's route makes, as the buy (`263VcUNe…`).
const ROUTED_SALE: &str = "4f4f24b46c4a46390e8c18d6126b26e367922541ce46e2160c5e046832e39e23";
/// A coin created and its creator's first buy (`vdM1H2cm…`).
const CREATE: &str = "12cc6ca2bc0e3a965d2ab570031fdc6900202c005ff5a60105d60782336821c1";

/// Each recorded trade, whether it is a buy.
const TRADES: [(&str, bool); 3] = [(ROUTED_BUY, true), (SALE, false), (ROUTED_SALE, false)];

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

/// The one leg of `buf`, every call read, the curve's trade beside it.
fn leg(buf: &TxBuf) -> Leg {
    decoded(buf, |d, _| {
        assert_eq!(d.undecoded(), []);
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        let [Launch::Trade(t)] = d.launches() else {
            panic!("one trade: {:?}", d.launches());
        };
        assert_eq!((Some(t.mint), t.curve), (leg.base, leg.pool));
        assert!(t.reserves.is_some());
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
        ("swap", Some(Layout::Swap)),
        ("initialize_pool", Some(Layout::Create)),
        ("migrate", None),
    ] {
        assert_eq!(Layout::of(&sighash("global", name)), layout, "{name}");
    }
    assert_eq!(Layout::of(&sighash("global", "swap")[..7]), None);
    assert_eq!(discriminator::SWAP_EVENT, sighash("event", "SwapEvent"));
}

/// **Each trade's two sides are what left the trader's account and what
/// the vaults moved**, by the balances the transaction says; its pool the
/// coin's own curve; its fees two hundredths of the lamports traded, the
/// share named apart; and without its lines the leg is the same.
#[test]
fn each_side_is_what_the_vaults_moved() {
    for (name, buy) in TRADES {
        let buf = read(name);
        let l = leg(&buf);
        let mut bare = buf.clone();
        bare.logs = None;
        assert_eq!(leg(&bare), l, "{name}");
        let mint = l.base.expect("a coin");
        assert_eq!(l.pool, program::curve(&mint), "{name}");
        let (sol, coins) = if buy {
            (l.input, l.output)
        } else {
            (l.output, l.input)
        };
        assert_eq!((sol.mint, coins.mint), (NATIVE_MINT, mint), "{name}");
        let fee = |kind: FeeKind| -> u64 {
            l.fees
                .iter()
                .filter(|f| f.kind == kind)
                .map(|f| f.atoms)
                .sum()
        };
        let [creator, protocol, share] =
            [FeeKind::Creator, FeeKind::Protocol, FeeKind::Referral].map(fee);
        assert_eq!(creator, protocol + share, "{name}");
        assert_eq!(share > 0, name != SALE, "{name}");
        let traded = if buy {
            sol.atoms
        } else {
            sol.atoms + 2 * creator
        };
        assert_eq!(creator, traded / 100, "{name}");
        decoded(&buf, |_, tx| {
            let call = tx
                .calls
                .iter()
                .find(|c| c.at() == l.at)
                .expect("the trade's call");
            let change = |i: usize, decimals: Option<u8>| {
                let b = tx
                    .tokens
                    .expect("the balances")
                    .iter()
                    .find(|b| b.account == call.accounts[i])
                    .expect("the vault's balance");
                assert_eq!(Some(b.decimals), decimals, "{name}");
                i128::from(b.after.unwrap_or(0)) - i128::from(b.before.unwrap_or(0))
            };
            // The share is paid out of the curve's SOL vault.
            let (atoms, share) = (i128::from(sol.atoms), i128::from(share));
            let lamports = if buy { atoms - share } else { -atoms - share };
            assert_eq!(change(8, sol.decimals), lamports, "{name}");
            let given = i128::from(coins.atoms);
            let given = if buy { -given } else { given };
            assert_eq!(change(7, coins.decimals), given, "{name}");
        });
    }
}

/// **An event that does not agree with its call is no record of it**: of
/// another name, curve, coin or trader, of no way, cut short, not there,
/// or said twice, each `Layout`, nothing kept.
#[test]
fn an_event_that_does_not_agree_with_its_call_is_layout() {
    for name in [ROUTED_BUY, SALE] {
        let buf = read(name);
        let i = buf
            .calls
            .iter()
            .position(|c| c.data.get(8..16) == Some(&discriminator::SWAP_EVENT[..]))
            .expect("the event's call");
        let with = |change: &dyn Fn(&mut TxBuf)| {
            let mut b = buf.clone();
            change(&mut b);
            undecoded(&b)
        };
        // Past the tag of an event: its name, the curve, the coin and the
        // trader.
        for at in [8, 16, 48, 80] {
            let got = with(&|b| b.calls[i].data[at] ^= 1);
            assert_eq!(got, [Undecoded::Layout], "{name}: {at}");
        }
        let way = with(&|b| b.calls[i].data[112] = 2);
        assert_eq!(way, [Undecoded::Layout], "{name}: way");
        let cut = with(&|b| b.calls[i].data.truncate(100));
        assert_eq!(cut, [Undecoded::Layout], "{name}: cut");
        let twice = with(&|b| {
            let mut again = b.calls[i].clone();
            again.inner = again.inner.map(|n| n + 1);
            for c in b.calls.iter_mut().filter(|c| c.outer == again.outer) {
                if c.inner >= again.inner {
                    c.inner = c.inner.map(|n| n + 1);
                }
            }
            b.calls.insert(i + 1, again);
        });
        assert_eq!(twice, [Undecoded::Layout], "{name}: twice");
        let none = with(&|b| b.calls[i].data[0] ^= 1);
        assert_eq!(none, [Undecoded::Layout], "{name}: none");
    }
}

/// **A coin created is read with its texts, its curve and its creator**,
/// and its creator's buy beside it.
#[test]
fn a_create_is_read_with_its_curve() {
    let mint = Address::from_str_const("8aFVRNmZu75tJQviX9Kv68nWjsy6aH4We7jn4ptsTRND");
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
        assert_eq!(
            (text(c.name), text(c.symbol)),
            ("iJensen · FinSea".into(), "iJensen".into())
        );
        assert!(text(c.uri).starts_with("https://ipfs.io/ipfs/Qmc1GvD"));
        assert_eq!(c.curve, program::curve(&mint));
        assert_eq!(c.creator, Some(d.legs()[0].trader));
    });
}
