//! **What the decoder reads of Byreal's calls**: that it is Byreal's, and
//! its recorded swaps. The calls are read as the program Byreal is built
//! from lays them out, whose module proves the rest of them on its own
//! recorded transactions.

use dad_decode::{Address, Decode, Decoders, Kind, Needs, Scratch, TxBuf};
use dad_venue::Venue;
use dad_venue_byreal::decode::DECODER;
use dad_venue_byreal::program::instruction;
use dad_venue_byreal::MODULE;

/// **The decoder is the module's venue**: its names and program are the
/// module's `Info`'s; no account of the program's trades for every pool.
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
}

/// A recorded swap: its file, its instruction, the pool and the trader it
/// names, and what the pool's two vaults gained and lost, as the
/// transaction's own token balances say.
type Swap = (
    &'static str,
    [u8; 8],
    &'static str,
    &'static str,
    (&'static str, u64),
    (&'static str, u64),
);

const SWAPS: [Swap; 3] = [
    // `swap`, at the top level.
    (
        "9901a9a9842c8700f8eb7940e9354061e220ee8ebc178b004fd38920291c71c7",
        instruction::SWAP,
        "A5vkCw1VXPNXq5VFbffPm6Bo4kVKAP1UUoRrEn3gyVey",
        "5HmfQs7eve8GSECKH7s6KS4PyLWDQZRp1hbnnvP9w822",
        ("cbbtcf3aa214zXHbiAZQwf4122FBYbraNdFqgw4iMij", 21_000),
        ("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", 9_844_758),
    ),
    // `swap_v2`, under another program's call.
    (
        "fb43bbb6c56d8f30a8203b4463854d21e3be695179e5c9ec086dc773c717113d",
        instruction::SWAP_V2,
        "27x6aSxcAm6SoazoxmmTtFg6fWMQuNmdKJmHagq1DUZy",
        "D5YqVMoSxnqeZAKAUUE1Dm3bmjtdxQ5DCF356ozqN9cM",
        ("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", 99_190),
        ("XsoCS1TfEyfFhfvj8EtZ528L3CaKBDBRqRapnBbDF2W", 13_295),
    ),
    // `swap_v3_dyn`, at the top level.
    (
        "556f13c89048e22e0650d6d07fb9fd4990cb8c040b0f8d1b43724289c90b4dcd",
        instruction::SWAP_V3_DYN,
        "F78pCVjotVxmMECeubikwFrH3myUjw4zyW59h7dTLQDv",
        "MfDuWeqSHEqTFVYZ7LoexgAK9dxk7cy4DFJWjWMGVWa",
        ("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", 51_878_418),
        ("SNDKbwMUQvZhnLnxLduradgLHG5KrPuKwpnrkkGRhfH", 70_739),
    ),
];

/// **A swap reads as its pool's vaults moved**, on transactions mainnet ran
/// (`tests/data/tx/`, each a `TxBuf` file named by its hash, its log lines
/// with it): the program's event ends at its tick and states no fee, so the
/// leg says none. Without the lines it reads the same. (Red: each was
/// `layout` where the lines were there.)
#[test]
fn a_swap_reads_with_its_lines_and_without_them() {
    let addr = |s: &str| s.parse::<Address>().expect("an address");
    for (file, call, pool, trader, paid, got) in SWAPS {
        let path = format!("{}/tests/data/tx/{file}.dadtx", env!("CARGO_MANIFEST_DIR"));
        let bytes = std::fs::read(path).expect("a recorded transaction");
        let with = TxBuf::named(file, &bytes).expect("a file named by its hash");
        // The event's line, 205 bytes in base64.
        let event = |l: &String| l.starts_with("Program data: QMbN6CYIce") && l.len() == 14 + 276;
        assert!(with.logs.iter().flatten().any(event), "{file}: its event");
        let without = TxBuf {
            logs: None,
            ..with.clone()
        };
        for buf in [with, without] {
            let view = buf.view();
            let decoders = Decoders::new([&DECODER as &dyn Decode]).expect("a registry");
            let mut scratch = Scratch::default();
            let d = decoders.decode(&view.tx(), &mut scratch);
            assert_eq!(d.undecoded(), [], "{file}");
            let [leg] = d.legs() else {
                panic!("{file}: {:?}", d.legs());
            };
            let ix = (buf.calls.iter())
                .find(|c| (c.outer, c.inner) == (leg.at.outer, leg.at.inner))
                .expect("its call");
            assert!(ix.data.starts_with(&call), "{file}");
            assert_eq!(
                (leg.pool, leg.trader),
                (Some(addr(pool)), addr(trader)),
                "{file}"
            );
            assert_eq!(
                (leg.input.mint, leg.input.atoms),
                (addr(paid.0), paid.1),
                "{file}"
            );
            assert_eq!(
                (leg.output.mint, leg.output.atoms),
                (addr(got.0), got.1),
                "{file}"
            );
            assert!(leg.fees.is_empty(), "{file}");
        }
    }
}
