//! **What the decoder reads of Stabble CLMM's calls**: that it is Stabble CLMM's, and
//! its recorded swaps. The calls are read as the program Stabble CLMM is built
//! from lays them out, whose module proves the rest of them on its own
//! recorded transactions.

use dad_decode::{Address, Decode, Decoders, Kind, Needs, Scratch, TxBuf};
use dad_venue::Venue;
use dad_venue_stabble_clmm::decode::DECODER;
use dad_venue_stabble_clmm::program::instruction;
use dad_venue_stabble_clmm::MODULE;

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

const SWAPS: [Swap; 1] = [
    // `swap_v2`, under another program's call.
    (
        "4956ed35be57900b9f233d7128c26396ecd595171b0ce317e49a004ce1166b6f",
        instruction::SWAP_V2,
        "HGwBtGL85HtxNqxe7MNV1xbK6qf4wup6qFoZ6fgMBZz",
        "911HDraM8fKBjYrjy2SmT9hDPZJYw9XgAvp648ys2u2b",
        ("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v", 6_537_962),
        ("BXBLRssB9cU9QxHZL9dGZXzXzXergzbpky3pLkb6wK9i", 11_078_415),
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
