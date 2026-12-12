//! **What the decoder reads of Moonit's calls**, on transactions mainnet
//! ran (`tests/data/tx/` and `conformance/transactions/`, each a `TxBuf` file named by its hash, with the
//! transaction's log lines, which hold the program's events): today's
//! decoder's seven kept Moonit transactions and a buy of the gRPC stream;
//! and on those transactions changed byte by byte where a proof needs
//! bytes the chain never wrote.

use std::path::Path;

use dad_decode::walk::NATIVE_MINT;
use dad_decode::{
    Address, CallAt, Decode, Decoded, Decoders, FeeKind, Kind, Launch, Needs, Scratch, Span, TxBuf,
    Undecoded,
};
use dad_venue::Venue;
use dad_venue_moonit::decode::{discriminator, Layout, TradeEvent, DECODER};
use dad_venue_moonit::program::{instruction, PROGRAM};
use dad_venue_moonit::MODULE;

/// The files of the transactions read here: what each is.
mod tx {
    /// A buy, top level: 9,900,000 lamports into the curve, 50,000 to each
    /// fee wallet (`3MR4187J…`).
    pub const BUY: &str = "54ef44277b6c31dc25de52b712a87f70d277c0dee7ee4c8c02b9b3cd4b911467";
    /// A sale of the same amount of the same coin (`3nUr35pG…`).
    pub const SELL: &str = "7c1809700f2246cd7d1b8ef43ccb3573605d607bdafca947cbaf74ab5e471cd7";
    /// A coin created, then its creator's buy (`3WX9A6bR…`).
    pub const CREATE_BUY: &str = "e7775bae4ef4e04a51340d26d7f5681c74e1bebfeb7c1bfc096576810ad75a4d";
    /// A buy of an arbitrage (`5eKuhNGQ…`).
    pub const ARB_BUY: &str = "07dcf0225c31c37a874dbf8f7f768c733300c5e26653373ae5260d996e4b6ab2";
    /// A buy under Jupiter's route (`2XCjquTs…`).
    pub const JUPITER_BUY: &str =
        "8fe6b4182e7f5f5ce5514d209a57e94159c46d4fbb31bedb1a3ea75a72e8fc30";
    /// A sale under a router (`Y4KMyeWD…`).
    pub const ROUTER_SELL: &str =
        "c65664e62730fea3e6ec5bb00297f681afbe8722a6d921bb82c0cbb73249b9b5";
    /// A sale routed on into USDC (`3FTy2ufN…`).
    pub const USDC_ROUTE_SELL: &str =
        "078a63ced740e5f03b3bb62d7b8585935456868a72f8143528193c60cdff8dc9";
    /// A buy under a bot's program, off the gRPC stream (`3oeQ3yEb…`).
    pub const STREAM_BUY: &str = "a5528ff7380117dc7f1ab09bde53a57de6404a727892c275f74736e0742b7fb7";
}

// Cross-venue recordings keep their full logs in the conformance corpus.
fn transaction_dirs() -> [std::path::PathBuf; 2] {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    [
        root.join("tests/data/tx"),
        root.join("../../conformance/transactions/moonit"),
    ]
}

fn read(name: &str) -> TxBuf {
    let file = format!("{name}.dadtx");
    let path = transaction_dirs()
        .into_iter()
        .map(|dir| dir.join(&file))
        .find(|path| path.is_file())
        .expect("a recorded transaction");
    let bytes = std::fs::read(path).expect("the transaction's bytes");
    TxBuf::named(name, &bytes).expect("a file named by its hash")
}

static QUOTES: [Address; 1] = [NATIVE_MINT];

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

/// Every recorded transaction, by its file's name.
fn every_file() -> Vec<String> {
    let mut names: Vec<String> = transaction_dirs()
        .into_iter()
        .flat_map(|dir| std::fs::read_dir(dir).expect("the recorded transactions"))
        .filter_map(|e| {
            let p = e.ok()?.path();
            let stem = p.file_stem()?.to_string_lossy().into_owned();
            (p.extension()? == "dadtx").then_some(stem)
        })
        .collect();
    names.sort();
    names
}

/// The position of `buf`'s `i`-th call.
fn at(buf: &TxBuf, i: usize) -> CallAt {
    CallAt {
        outer: buf.calls[i].outer,
        inner: buf.calls[i].inner,
    }
}

/// The trade event `call` logged.
fn event_at(d: &Decoded, tx: &dad_decode::Tx<'_>, call: CallAt) -> TradeEvent {
    let cx = d.cx(tx).expect("a read transaction");
    cx.log_data(call)
        .expect("the call's lines")
        .find_map(|p| TradeEvent::read(p.bytes).and_then(Result::ok))
        .expect("a trade event")
}

/// The lamports of `key` after the transaction less before.
fn lamports(tx: &dad_decode::Tx<'_>, key: &Address) -> i128 {
    let i = tx.keys.iter().position(|k| k == key).expect("a key");
    let l = tx.lamports.expect("the lamports");
    i128::from(l.after[i]) - i128::from(l.before[i])
}

fn sighash(namespace: &str, name: &str) -> [u8; 8] {
    let digest = dad_wire::pda::sha256v(&[namespace.as_bytes(), b":", name.as_bytes()]);
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest[..8]);
    out
}

/// **The decoder is the module's curve**: its names and program are the
/// module's `Info`'s; it launches coins.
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
}

/// **Every discriminator the decoder reads is the hash of its name**, and
/// each instruction has its layout.
#[test]
fn the_discriminators_are_the_hashes_of_their_names() {
    assert_eq!(discriminator::TOKEN_MINT, sighash("global", "token_mint"));
    assert_eq!(
        discriminator::MIGRATE_FUNDS,
        sighash("global", "migrate_funds")
    );
    assert_eq!(discriminator::TRADE_EVENT, sighash("event", "TradeEvent"));
    for (data, layout) in [
        (instruction::BUY, Layout::Trade { buy: true }),
        (instruction::SELL, Layout::Trade { buy: false }),
        (discriminator::TOKEN_MINT, Layout::Create),
        (discriminator::MIGRATE_FUNDS, Layout::Migrate),
    ] {
        assert_eq!(Layout::of(&data), Some(layout));
    }
    assert_eq!(Layout::of(&instruction::BUY[..7]), None);
}

/// **Each trade's two sides are what left the trader and what reached
/// it**, and its event's other numbers are what moved: on every recorded
/// trade the coins are what the token program moved between the trader's
/// account and the curve's under the call; the fee wallets got the two
/// fees and the curve the event's lamports; a buy's SOL is those three
/// together, a sale's the curve's less the fees. `3MR4187J…` sends
/// 10,000,000, 9,900,000 of them into the curve (today's own number); its
/// sale `3nUr35pG…` gets 9,801,000 of the curve's 9,900,000. Seen red on a
/// buy booked as the curve's lamports, and on a sale booked so.
#[test]
fn each_side_is_what_left_or_reached_the_trader() {
    let files = [
        tx::BUY,
        tx::SELL,
        tx::CREATE_BUY,
        tx::ARB_BUY,
        tx::JUPITER_BUY,
        tx::ROUTER_SELL,
        tx::USDC_ROUTE_SELL,
        tx::STREAM_BUY,
    ];
    for name in files {
        decoded(&read(name), |d, tx| {
            assert_eq!(d.undecoded(), [], "{name}: every call read");
            let [leg] = d.legs() else {
                panic!("{name}: one leg: {:?}", d.legs());
            };
            let e = event_at(d, tx, leg.at);
            let cx = d.cx(tx).expect("a read transaction");
            let account = |i: usize| *cx.account(leg.at, i).expect("an account");
            let (sol, coins) = if e.buy {
                (leg.input, leg.output)
            } else {
                (leg.output, leg.input)
            };
            // The coins, between the trader's account and the curve's.
            let (from, to) = if e.buy { (3, 1) } else { (1, 3) };
            let moved: u64 = d
                .transfers()
                .iter()
                .filter(|t| t.by == Some(leg.at) && t.mint == Some(coins.mint))
                .filter(|t| {
                    t.source.and_then(|k| tx.key(k)) == Some(&account(from))
                        && t.destination.and_then(|k| tx.key(k)) == Some(&account(to))
                })
                .map(|t| t.atoms)
                .sum();
            assert_eq!(moved, coins.atoms, "{name}: coins");
            assert_eq!(coins.mint, account(6), "{name}: the coin");
            assert_eq!(
                (lamports(tx, &account(4)), lamports(tx, &account(5))),
                (i128::from(e.dex_fee), i128::from(e.helio_fee)),
                "{name}: the fee wallets"
            );
            let fees = e.dex_fee + e.helio_fee;
            if e.buy {
                assert_eq!(sol.atoms, e.collateral_amount + fees, "{name}: paid");
            } else {
                assert_eq!(
                    -lamports(tx, &account(2)),
                    i128::from(e.collateral_amount),
                    "{name}: the curve paid"
                );
                assert_eq!(sol.atoms, e.collateral_amount - fees, "{name}: got");
            }
            assert_eq!(sol.mint, NATIVE_MINT);
            assert_eq!((leg.base, leg.pool), (Some(coins.mint), Some(account(2))));
            assert_eq!(leg.reserves_after, None);
            let [Launch::Trade(t)] = d.launches()[d.launches().len() - 1..] else {
                panic!("{name}: the curve's trade last");
            };
            assert_eq!((t.mint, t.curve), (coins.mint, leg.pool), "{name}");
        });
    }
    let sol_of = |name: &str| -> u64 {
        decoded(&read(name), |d, _| {
            let l = &d.legs()[0];
            if l.input.mint == NATIVE_MINT {
                l.input.atoms
            } else {
                l.output.atoms
            }
        })
    };
    assert_eq!((sol_of(tx::BUY), sol_of(tx::SELL)), (10_000_000, 9_801_000));
}

/// **A trade's fees are the dex wallet's and the helio wallet's, in SOL,
/// each to its wallet**: the platform's (account 4) and the protocol's
/// (account 5), as the event states them.
#[test]
fn a_trades_fees_are_its_two_wallets() {
    decoded(&read(tx::ROUTER_SELL), |d, tx| {
        let [leg] = d.legs() else {
            panic!("one leg");
        };
        let cx = d.cx(tx).expect("a read transaction");
        let fees: Vec<(FeeKind, Address, u64, Option<Address>)> = leg
            .fees
            .iter()
            .map(|f| (f.kind, f.mint, f.atoms, f.recipient))
            .collect();
        assert_eq!(
            fees,
            [
                (
                    FeeKind::Platform,
                    NATIVE_MINT,
                    254_916,
                    cx.account(leg.at, 4).copied()
                ),
                (
                    FeeKind::Protocol,
                    NATIVE_MINT,
                    254_917,
                    cx.account(leg.at, 5).copied()
                ),
            ]
        );
    });
}

/// **A coin created is its instruction's**: the creator, the curve and
/// the coin at accounts 0, 2 and 3, its name, symbol and URI read back
/// from the data, nine places and a supply of 10^18 atoms, quoted in SOL;
/// read without the logs too. Seen red on the texts read one field off.
#[test]
fn a_coin_created_is_its_instructions() {
    for logs in [true, false] {
        let mut buf = read(tx::CREATE_BUY);
        if !logs {
            buf.logs = None;
        }
        decoded(&buf, |d, tx| {
            let Some(Launch::Create(c)) = d.launches().first() else {
                panic!("a create first: {:?}", d.launches());
            };
            let cx = d.cx(tx).expect("a read transaction");
            assert_eq!(Some(&c.creator.expect("a creator")), cx.account(c.at, 0));
            assert_eq!(c.curve.as_ref(), cx.account(c.at, 2));
            assert_eq!(Some(&c.mint), cx.account(c.at, 3));
            let text = |s: Option<Span>| d.text(tx, s.expect("a text")).map(str::to_string);
            assert_eq!(
                (text(c.name), text(c.symbol), text(c.uri)),
                (
                    Some("Full Moon".into()),
                    Some("Moon".into()),
                    Some("https://moonitcdn.io/1785618295276-d0d6ip.json".into())
                )
            );
            assert_eq!(
                (c.decimals, c.supply, c.quote),
                (Some(9), Some(1_000_000_000_000_000_000), Some(NATIVE_MINT))
            );
        });
    }
}

/// **A migration is its accounts'**: the curve at 2 and the coin at 5, no
/// pool named. On the buy's call made a `migrate_funds` (the chain's
/// transactions hold none of it): the curve and the helio wallet, which sit
/// where a migration's curve and coin sit.
#[test]
fn a_migration_is_its_accounts() {
    let mut buf = read(tx::BUY);
    let [i] = program_calls(&buf)[..] else {
        panic!("one call");
    };
    buf.calls[i].data[..8].copy_from_slice(&discriminator::MIGRATE_FUNDS);
    decoded(&buf, |d, tx| {
        let cx = d.cx(tx).expect("a read transaction");
        let [Launch::Migrate(m)] = d.launches() else {
            panic!("one migration: {:?}", d.launches());
        };
        assert_eq!(m.curve.as_ref(), cx.account(m.at, 2));
        assert_eq!(Some(&m.mint), cx.account(m.at, 5));
        assert_eq!((m.pool, m.to, m.quote), (None, None, Some(NATIVE_MINT)));
        assert_eq!(d.legs(), []);
    });
}

/// The undecoded calls of `buf`, nothing kept.
fn undecoded(buf: &TxBuf) -> Vec<Undecoded> {
    decoded(buf, |d, _| {
        assert!(d.records().is_empty(), "nothing kept of a refused call");
        d.undecoded().iter().map(|(_, why)| *why).collect()
    })
}

/// **A buy whose lines are not all there is read from what moved under
/// its call, a sale needs them**: on every recorded transaction without
/// its logs, each buy gives the leg and the curve's trade it gives with
/// them, its two fees too (the lamports the trader sent each fee wallet:
/// 50,000 and 50,000 of the top-level buy's 10,000,000), and each sale
/// is `Needs` of the logs, nothing kept of it. A buy with one more move
/// of the coin under its call is `Unbalanced`. Seen red on the decoder
/// that refused a buy without its lines.
#[test]
fn a_buy_without_its_lines_is_read_from_what_moved() {
    let (mut buys, mut sales) = (0, 0);
    for name in every_file() {
        let buf = read(&name);
        let with = decoded(&buf, |d, _| (d.legs().to_vec(), d.launches().to_vec()));
        let mut bare = buf.clone();
        bare.logs = None;
        let (legs, launches, refused) = decoded(&bare, |d, _| {
            (
                d.legs().to_vec(),
                d.launches().to_vec(),
                d.undecoded().to_vec(),
            )
        });
        for i in program_calls(&buf) {
            let call = at(&buf, i);
            let of = |l: &[dad_decode::Leg]| -> Vec<dad_decode::Leg> {
                l.iter().filter(|l| l.at == call).copied().collect()
            };
            match Layout::of(&buf.calls[i].data) {
                Some(Layout::Trade { buy: true }) => {
                    assert_eq!(of(&legs), of(&with.0), "{name}");
                    assert!(!of(&legs).is_empty(), "{name}");
                    buys += 1;
                }
                Some(Layout::Trade { buy: false }) => {
                    assert!(of(&legs).is_empty(), "{name}");
                    assert!(
                        refused.contains(&(call, Undecoded::Needs(Needs::LOGS))),
                        "{name}"
                    );
                    sales += 1;
                }
                _ => {}
            }
        }
        // The curve's trades of the buys, the same with and without.
        let buys_of = |l: &[Launch]| -> Vec<Launch> {
            l.iter()
                .filter(|l| {
                    matches!(l, Launch::Trade(t) if program_calls(&buf).into_iter().any(|i| {
                        at(&buf, i) == t.at
                            && Layout::of(&buf.calls[i].data) == Some(Layout::Trade { buy: true })
                    }))
                })
                .copied()
                .collect()
        };
        assert_eq!(buys_of(&launches), buys_of(&with.1), "{name}");
        assert_eq!(
            launches
                .iter()
                .filter(|l| matches!(l, Launch::Trade(_)))
                .count(),
            buys_of(&launches).len(),
            "{name}"
        );
    }
    assert_eq!((buys, sales), (5, 3));
    let mut buf = read(tx::BUY);
    buf.logs = None;
    decoded(&buf, |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        let fees: Vec<u64> = leg.fees.iter().map(|f| f.atoms).collect();
        assert_eq!((leg.input.atoms, fees), (10_000_000, vec![50_000, 50_000]));
    });
    // The dex fee's lamports sent to the curve's account of the coin.
    let [buy] = program_calls(&buf)[..] else {
        panic!("one call");
    };
    let held = buf.calls[buy].accounts[3];
    let fee = buf
        .calls
        .iter()
        .rposition(|c| {
            buf.keys[usize::from(c.program)] == dad_decode::walk::SYSTEM_PROGRAM
                && c.outer == buf.calls[buy].outer
                && c.inner.is_some()
        })
        .expect("a fee's transfer");
    buf.calls[fee].accounts[1] = held;
    assert_eq!(undecoded(&buf), [Undecoded::Unbalanced]);
}

/// Base64 as the runtime writes a `Program data:` field.
fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for k in 0..4 {
            if k <= chunk.len() {
                out.push(ABC[((n >> (18 - 6 * k)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A `Program data:` field read back.
fn decode64(s: &str) -> Option<Vec<u8>> {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let (mut bits, mut n, mut out) = (0u32, 0, Vec::new());
    for c in s.bytes().take_while(|&c| c != b'=') {
        bits = (bits << 6) | ABC.iter().position(|&a| a == c)? as u32;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    Some(out)
}

/// `buf` with its trade event's line changed by `change`, or said twice.
fn with_event(buf: &TxBuf, change: impl Fn(&mut Vec<u8>), twice: bool) -> TxBuf {
    let mut b = buf.clone();
    let lines = b.logs.as_mut().expect("the logs");
    let i = lines
        .iter()
        .position(|l| {
            l.strip_prefix("Program data: ")
                .and_then(decode64)
                .is_some_and(|p| p.starts_with(&discriminator::TRADE_EVENT))
        })
        .expect("the event's line");
    let mut p = decode64(&lines[i]["Program data: ".len()..]).expect("base64");
    change(&mut p);
    lines[i] = format!("Program data: {}", base64(&p));
    if twice {
        let again = lines[i].clone();
        lines.insert(i, again);
    }
    b
}

/// **An event that does not agree with its call is no record of it**:
/// another curve, another trader, the other way, a quote of another mint,
/// cut short before its way, or said twice, each `Layout`, nothing kept.
/// Seen red on each check removed.
#[test]
fn an_event_that_does_not_agree_with_its_call_is_layout() {
    let buf = read(tx::BUY);
    // After its eight bytes: five numbers, the curve, the quote's mint, the
    // trader, the way.
    let (curve, quote, trader, way) = (8 + 40, 8 + 72, 8 + 104, 8 + 136);
    for (what, at) in [("curve", curve), ("quote", quote), ("trader", trader)] {
        let changed = with_event(&buf, |p| p[at] ^= 1, false);
        assert_eq!(undecoded(&changed), [Undecoded::Layout], "{what}");
    }
    let other_way = with_event(&buf, |p| p[way] = 1, false);
    assert_eq!(undecoded(&other_way), [Undecoded::Layout], "way");
    let no_way = with_event(&buf, |p| p[way] = 2, false);
    assert_eq!(undecoded(&no_way), [Undecoded::Layout], "a way of 2");
    let cut = with_event(&buf, |p| p.truncate(way), false);
    assert_eq!(undecoded(&cut), [Undecoded::Layout], "cut");
    let twice = with_event(&buf, |_| {}, true);
    assert_eq!(undecoded(&twice), [Undecoded::Layout], "twice");
}
