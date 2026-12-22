//! **What the decoder reads of Virtuals' calls**, on transactions mainnet
//! ran (`tests/data/tx/`, each a `TxBuf` file named by its hash, with the
//! transaction's log lines), and on those transactions changed where a proof
//! needs bytes the chain never wrote.

use std::path::Path;

use dad_decode::{
    Address, Decode, Decoded, Decoders, FeeKind, Kind, Launch, Leg, Scratch, Tx, TxBuf, Undecoded,
};
use dad_venue::Venue;
use dad_venue_virtuals::decode::{way, DECODER};
use dad_venue_virtuals::program::{self, PLATFORM_VAULT, PROGRAM, VIRTUAL_MINT};
use dad_venue_virtuals::MODULE;

/// A buy, top level (`BxgCTzsJ…`).
const BUY: &str = "7515dd36b961e802d5535c10203f15653bfc9ee6bd361aed7a8f43c398bd3037";
/// A sale, top level (`5mEUiDYQ…`).
const SALE: &str = "b6b7146f819af53eb54485cb28f93824b160e59294e0d1798a1f783f4afe75b3";
/// A buy an aggregator's route makes (`64CAhZHG…`).
const ROUTED_BUY: &str = "c32cc04c216ed2de2e16e07078665844d33d7ebb3e228e48a583a6867fe6860c";
/// A sale an aggregator's route makes (`3FgZHuQ5…`).
const ROUTED_SALE: &str = "07474575d0d875def88c7e65a5a7933942b05600fbcc023ab9cdc0d554237f34";

/// Each recorded trade, whether it is a buy.
const TRADES: [(&str, bool); 4] = [
    (BUY, true),
    (SALE, false),
    (ROUTED_BUY, true),
    (ROUTED_SALE, false),
];

fn read(name: &str) -> TxBuf {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("tests/data/tx/{name}.dadtx"));
    let bytes = std::fs::read(path).expect("a recorded transaction");
    TxBuf::named(name, &bytes).expect("a file named by its hash")
}

fn decoded<T>(buf: &TxBuf, check: impl FnOnce(&Decoded, &Tx<'_>) -> T) -> T {
    static QUOTES: [Address; 1] = [VIRTUAL_MINT];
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
        assert!(t.reserves.is_none());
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
/// is the hash of its name.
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
    for (name, buy) in [
        ("buy", Some(true)),
        ("sell", Some(false)),
        ("launch", None),
        ("claim_fees", None),
    ] {
        assert_eq!(way(&sighash("global", name)), buy, "{name}");
    }
    assert_eq!(way(&sighash("global", "buy")[..7]), None);
}

/// **Each trade's two sides are what the curve's vaults moved and the fee
/// beside them**, by the balances the transaction says: a buy pays the fee
/// over what the vault took, a sale out of what it gave; its pool the coin's
/// own curve; and without its lines the leg is the same.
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
        let (quote, coins) = if buy {
            (l.input, l.output)
        } else {
            (l.output, l.input)
        };
        assert_eq!((quote.mint, coins.mint), (VIRTUAL_MINT, mint), "{name}");
        let mut fees = l.fees.iter();
        let (Some(fee), None) = (fees.next(), fees.next()) else {
            panic!("{name}: one fee: {:?}", l.fees);
        };
        assert_eq!(
            (fee.kind, fee.mint, fee.recipient),
            (FeeKind::Protocol, VIRTUAL_MINT, Some(PLATFORM_VAULT)),
            "{name}"
        );
        let cost = if buy {
            quote.atoms - fee.atoms
        } else {
            quote.atoms + fee.atoms
        };
        assert_eq!(fee.atoms, cost / 100, "{name}");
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
            let (into, out) = (i128::from(cost), -i128::from(coins.atoms));
            let sign = if buy { 1 } else { -1 };
            assert_eq!(change(8, quote.decimals), sign * into, "{name}");
            assert_eq!(change(5, coins.decimals), sign * out, "{name}");
        });
    }
}

/// **A trade whose three transfers are not there is no record of one**: one
/// that goes elsewhere, one missing, one more, each `Unbalanced`, nothing
/// kept.
#[test]
fn a_trade_whose_transfers_do_not_agree_is_unbalanced() {
    for (name, _) in TRADES {
        let buf = read(name);
        let trade = buf
            .calls
            .iter()
            .position(|c| way(&c.data).is_some() && c.accounts.len() == 10)
            .expect("the trade");
        for transfer in trade + 1..trade + 4 {
            let with = |change: &dyn Fn(&mut TxBuf)| {
                let mut b = buf.clone();
                change(&mut b);
                undecoded(&b)
            };
            let elsewhere = with(&|b| b.calls[transfer].accounts[1] = b.calls[trade].accounts[1]);
            assert_eq!(elsewhere, [Undecoded::Unbalanced], "{name}: {transfer}");
            let gone = with(&|b| b.calls[transfer].data[0] = 0xff);
            assert_eq!(gone, [Undecoded::Unbalanced], "{name}: {transfer}");
        }
    }
}
