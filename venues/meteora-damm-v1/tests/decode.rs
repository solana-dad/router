//! **What the decoder reads of Meteora DAMM v1's swaps**, on transactions
//! mainnet ran (`tests/data/tx/` and `conformance/transactions/`, each a
//! `TxBuf` file named by its hash, with the transaction's log lines and
//! token balances), and on those transactions changed byte by byte where
//! a proof needs bytes the chain never wrote.

use std::path::{Path, PathBuf};

use dad_decode::walk::NATIVE_MINT;
use dad_decode::{
    Address, Decode, Decoded, Decoders, FeeKind, Kind, Needs, Scratch, TxBuf, Undecoded,
};
use dad_venue::Venue;
use dad_venue_meteora_damm_v1::decode::{discriminator, swap_at, SwapEvent, DECODER};
use dad_venue_meteora_damm_v1::program::PROGRAM;
use dad_venue_meteora_damm_v1::MODULE;

/// The files of the transactions read here: what each is.
mod tx {
    /// Two swaps on two pools in one route, beside another venue's swaps
    /// (`vKNL265u…`).
    pub const ROUTE: &str = "d389244f4c02047808bf7bd6f273ecd038bd052bd4601e24adc3b518fe682c00";
    /// A swap that names a host's account (16 accounts), which takes its
    /// part of the protocol's fee (`49g61GRC…`).
    pub const HOST: &str = "c8c35965f978df54c2f89f4cdd2dde9244f1d9a49b84475d8f1bcd4d415f00cd";
    /// A swap of a stable pool of a staked SOL, which names the stake
    /// pool's accounts past its own (17), and charges no protocol's part
    /// (`3iqyn6dd…`).
    pub const STAKE: &str = "7ce094df900f1328c682b32bd325a74451cdbaf718d24baa39d3fd00048b468c";
    /// A swap at the top level (`GGGE3jsP…`).
    pub const TOP: &str = "8ee61ca5845ffd1639e636c4dde67acea2f854ba681da51caa7d8a5547c85459";
    /// A swap whose event states an output one atom more than reached
    /// the trader: the vault's rounding of its shares (`5XQxgauS…`).
    pub const ATOM_MORE: &str = "30654287e25619bb32e44c175ae23037ea18fce2bf0752ecd7e6423bdda0d099";
    /// A swap so small that the whole fee is the protocol's least atom,
    /// and the providers' part nothing; the node logged no line of the
    /// vault program's calls (`5SaW3qJn…`).
    pub const PROTOCOL_ONLY: &str =
        "92aadd29052276385be23162cb09e371a161881a1a79efa2f263e7eac87ee3a8";

    pub const ALL: [&str; 6] = [ROUTE, HOST, STAKE, TOP, ATOM_MORE, PROTOCOL_ONLY];
}

fn addr(s: &str) -> Address {
    s.parse().expect("an address")
}

fn transaction_dirs() -> [PathBuf; 2] {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    [
        root.join("tests/data/tx"),
        root.join("../../conformance/transactions/meteora-damm-v1"),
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

/// The place in the logs of the first swap event.
fn first_event(buf: &TxBuf) -> usize {
    buf.logs
        .as_ref()
        .expect("the logs")
        .iter()
        .position(|l| {
            l.strip_prefix("Program data: ")
                .and_then(unbase64)
                .is_some_and(|b| b.starts_with(&discriminator::SWAP_EVENT))
        })
        .expect("a swap event")
}

/// `buf` with the first swap event's five numbers changed by `change`.
fn with_event(buf: &TxBuf, change: impl FnOnce(&mut [u64; 5])) -> TxBuf {
    let mut b = buf.clone();
    let at = first_event(&b);
    let logs = b.logs.as_mut().expect("the logs");
    let bytes = unbase64(&logs[at]["Program data: ".len()..]).expect("the bytes");
    let mut n = [0u64; 5];
    for (i, x) in n.iter_mut().enumerate() {
        *x = u64::from_le_bytes(bytes[8 + 8 * i..16 + 8 * i].try_into().expect("eight"));
    }
    change(&mut n);
    let mut out = bytes[..8].to_vec();
    for x in n {
        out.extend_from_slice(&x.to_le_bytes());
    }
    logs[at] = format!("Program data: {}", base64(&out));
    b
}

/// **The decoder is the module's venue**: its names and program are the
/// module's `Info`'s; no account of the program never trades, and it
/// needs the token balances (a swap names its vaults' token accounts, not
/// their mints).
#[test]
fn the_decoder_is_the_modules_venue() {
    let (identity, info) = (DECODER.identity(), MODULE.info());
    assert_eq!(
        (identity.name, identity.label, identity.aliases),
        (info.name, info.label, info.aliases)
    );
    assert_eq!(identity.programs, [info.program]);
    assert_eq!(identity.kind, Kind::Venue);
    assert!(identity.never_traders.is_empty());
    assert_eq!(DECODER.needs(), Needs::TOKENS);
    assert_eq!(discriminator::SWAP_EVENT, sighash("event", "Swap"));
}

/// **Each swap's two sides are what left the trader and what reached
/// it**, read by hand from the transfers under its call and the vault
/// program's: the input what left the trader's account of it (the
/// protocol's part, a host's, and the deposit into the vault), the output
/// what the vault sent into its other account. The pool's token A is the
/// mint it prices. The event's input is not it: `STAKE` sent 165,419,304
/// and its event states 165,419,303.
#[test]
fn each_side_is_what_left_or_reached_the_trader() {
    let cases: [(&str, &[Pin]); 6] = [
        (
            tx::ROUTE,
            &[
                (
                    "5MAYDfq5yxtudAhtfyuMBuHZjgAbaS9tbEyEQYAhDS5y",
                    969_301_723,
                    "9xbgwwXdzJYv8sLmVCFsRSNKwzCCNQWiEhWVGNhWCNGE",
                    5_715_140_309,
                ),
                (
                    "9xbgwwXdzJYv8sLmVCFsRSNKwzCCNQWiEhWVGNhWCNGE",
                    5_715_140_309,
                    "hntyVP6YFm1Hg25TN9WGLqM12b8TQmcknKrdu1oxWux",
                    28_061_717,
                ),
            ],
        ),
        (
            tx::HOST,
            &[(
                "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
                5_411_748,
                "So11111111111111111111111111111111111111112",
                72_575_669,
            )],
        ),
        (
            tx::STAKE,
            &[(
                "So11111111111111111111111111111111111111112",
                165_419_304,
                "J1toso1uCk3RLmjorhTtrVwY9HJ7X8V9yYac6Y7kGCPn",
                126_194_496,
            )],
        ),
        (
            tx::TOP,
            &[(
                "DBRiDgJAMsM95moTzJs7M9LnkGErpbv9v6CUR1DXnUu5",
                7_205_000_000,
                "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
                118_827_330,
            )],
        ),
        (
            tx::ATOM_MORE,
            &[(
                "3NZ9JMVBmGAqocybic2c7LQCJScmgsAZ6vQqTDzcqmJh",
                8_761,
                "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
                7_538_785,
            )],
        ),
        (
            tx::PROTOCOL_ONLY,
            &[(
                "3NZ9JMVBmGAqocybic2c7LQCJScmgsAZ6vQqTDzcqmJh",
                4_972,
                "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v",
                3_220_854,
            )],
        ),
    ];
    for (name, legs) in cases {
        let want: Vec<_> = legs
            .iter()
            .map(|&(i, p, o, g)| (addr(i), p, addr(o), g))
            .collect();
        assert_eq!(read_back(&read(name)), (want, vec![]), "{name}");
    }
    decoded(&read(tx::TOP), |d, tx| {
        let leg = &d.legs()[0];
        let cx = d.cx(tx).expect("a read transaction");
        assert_eq!(leg.pool.as_ref(), cx.account(leg.at, swap_at::POOL));
        assert_eq!(
            leg.trader,
            *cx.account(leg.at, swap_at::USER).expect("the user")
        );
        assert_eq!(
            leg.base,
            Some(addr("DBRiDgJAMsM95moTzJs7M9LnkGErpbv9v6CUR1DXnUu5"))
        );
        assert_eq!((leg.program, leg.reserves_after), (PROGRAM, None));
    });
}

/// **The fees are the event's**, in the input's mint: the providers' part
/// (the event's trade fee, the rest of the whole once the protocol's and
/// a host's are taken out), the protocol's to its account's owner, a
/// host's to its; a part of nothing is not listed. `HOST` charged 1 % of
/// 5,411,748: 10,824 + 2,164 + 541 = 13,529.
#[test]
fn the_fees_are_the_events() {
    let fees = |name| {
        decoded(&read(name), |d, _| {
            d.legs()[0]
                .fees
                .iter()
                .map(|f| (f.kind, f.mint, f.atoms, f.recipient.is_some()))
                .collect::<Vec<_>>()
        })
    };
    let usdc = addr("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
    assert_eq!(
        fees(tx::HOST),
        [
            (FeeKind::Lp, usdc, 10_824, false),
            (FeeKind::Protocol, usdc, 2_164, true),
            (FeeKind::Referral, usdc, 541, true),
        ]
    );
    assert_eq!(fees(tx::STAKE), [(FeeKind::Lp, NATIVE_MINT, 16_541, false)]);
    let tiny = addr("3NZ9JMVBmGAqocybic2c7LQCJScmgsAZ6vQqTDzcqmJh");
    assert_eq!(
        fees(tx::PROTOCOL_ONLY),
        [(FeeKind::Protocol, tiny, 1, true)]
    );
}

/// **Without its lines, the same leg with no fee**: a transaction without
/// logs; and a call whose lines a node cut short.
#[test]
fn a_swap_without_its_lines_is_the_same_leg_with_no_fee() {
    for name in tx::ALL {
        let buf = read(name);
        let mut bare = buf.clone();
        bare.logs = None;
        assert_eq!(read_back(&bare), read_back(&buf), "{name}");
        decoded(&bare, |d, _| {
            assert!(d.legs().iter().all(|l| l.fees.is_empty()), "{name}")
        });
    }
    let mut cut = read(tx::TOP);
    let logs = cut.logs.as_mut().expect("the logs");
    let at = logs
        .iter()
        .position(|l| l.starts_with("Program data: UWzj"))
        .expect("the event");
    logs.truncate(at);
    logs.push("Log truncated".to_string());
    assert_eq!(read_back(&cut), read_back(&read(tx::TOP)));
    decoded(&cut, |d, _| assert!(d.legs()[0].fees.is_empty()));
}

/// **The event is held to what moved**, each check seen red on itself
/// taken away: an output more than one atom over what reached the trader,
/// or under it, a protocol's or a host's part the accounts did not get,
/// is `Unbalanced`; a swap that logged no event or two, or one cut short,
/// is `Layout`. Without the balances no call is handed over.
#[test]
fn an_event_that_disagrees_is_refused() {
    let buf = read(tx::HOST);
    let unbalanced = (vec![], vec![Undecoded::Unbalanced]);
    let layout = (vec![], vec![Undecoded::Layout]);
    assert_eq!(read_back(&with_event(&buf, |n| n[1] += 1)).1, []);
    assert_eq!(read_back(&with_event(&buf, |n| n[1] += 2)), unbalanced);
    assert_eq!(read_back(&with_event(&buf, |n| n[1] -= 1)), unbalanced);
    assert_eq!(read_back(&with_event(&buf, |n| n[3] += 1)), unbalanced);
    assert_eq!(read_back(&with_event(&buf, |n| n[4] += 1)), unbalanced);
    // The input is not held: the vault's rounding moves it.
    assert_eq!(read_back(&with_event(&buf, |n| n[0] += 7)).1, []);
    let mut none = buf.clone();
    let at = first_event(&none);
    none.logs.as_mut().expect("the logs").remove(at);
    assert_eq!(read_back(&none), layout);
    let mut two = buf.clone();
    let line = two.logs.as_ref().expect("the logs")[at].clone();
    two.logs.as_mut().expect("the logs").insert(at, line);
    assert_eq!(read_back(&two), layout);
    let mut short = buf.clone();
    let logs = short.logs.as_mut().expect("the logs");
    let bytes = unbase64(&logs[at]["Program data: ".len()..]).expect("the bytes");
    logs[at] = format!("Program data: {}", base64(&bytes[..40]));
    assert_eq!(read_back(&short), layout);
    assert_eq!(SwapEvent::read(&bytes[..40]), Some(Err(Undecoded::Layout)));
    let mut blind = buf.clone();
    blind.tokens = None;
    assert_eq!(
        read_back(&blind),
        (vec![], vec![Undecoded::Needs(Needs::TOKENS)])
    );
}

/// **What moved must be one swap**: an input account that gained, or two
/// mints that are not the pool's two, is `Unbalanced`.
#[test]
fn moves_that_are_no_swap_are_refused() {
    let buf = read(tx::TOP);
    let swap = program_calls(&buf)[0];
    // The output's account named as the input's: it gained, sent nothing.
    let mut b = buf.clone();
    let out = b.calls[swap].accounts[swap_at::USER_DESTINATION];
    b.calls[swap].accounts[swap_at::USER_SOURCE] = out;
    assert_eq!(read_back(&b), (vec![], vec![Undecoded::Unbalanced]));
    // The pool's two vaults named as one: its mints are not the two the
    // swap moved.
    let mut b = buf.clone();
    let b_vault = b.calls[swap].accounts[swap_at::B_TOKEN_VAULT];
    b.calls[swap].accounts[swap_at::A_TOKEN_VAULT] = b_vault;
    assert_eq!(read_back(&b), (vec![], vec![Undecoded::Unbalanced]));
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
