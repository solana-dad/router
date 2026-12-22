//! **What reading a transaction costs, exactly**: nothing, once the
//! scratch is warm, whatever the transaction is; and what a scratch takes
//! to warm, held to its number.
//!
//! The rows are the protocol-free part's, on the made-up transactions of
//! [`dad_perf::decode`], and each module's decoder's, `decode.<module>.<kind>`
//! on its recorded transactions, each held to 0, 0, 0, 0 warm: no
//! allocation, no account read, no address derived.

#![forbid(unsafe_code)]

use std::path::Path;

use dad_decode::CallAt;
use dad_perf::decode::{self, decoders};
use dad_perf::ops::Counts;

/// The operation, its allocations and their bytes; it reads no account
/// and derives no address.
const HELD: [(&str, u64, u64); 78] = [
    ("decode.route", 0, 0),
    ("decode.route.without_heights", 0, 0),
    ("decode.transfers", 0, 0),
    ("decode.malformed", 0, 0),
    ("decode.unread_program", 0, 0),
    ("decode.split", 0, 0),
    ("decode.pumpfun.buy", 0, 0),
    ("decode.pumpfun.buy_first_layout", 0, 0),
    ("decode.pumpfun.sale_token_quoted", 0, 0),
    ("decode.pumpfun.create_and_buys", 0, 0),
    ("decode.pumpfun.buy_past_the_curve", 0, 0),
    ("decode.pumpfun.migrate", 0, 0),
    ("decode.pumpswap.buy", 0, 0),
    ("decode.pumpswap.sale_cashback", 0, 0),
    ("decode.pumpswap.hops", 0, 0),
    ("decode.pumpswap.boost", 0, 0),
    ("decode.pumpswap.deposit", 0, 0),
    ("decode.meteora_damm_v2.swap", 0, 0),
    ("decode.meteora_damm_v2.referred", 0, 0),
    ("decode.meteora_damm_v2.withholding_route", 0, 0),
    ("decode.meteora_damm_v2.zap", 0, 0),
    ("decode.meteora_damm_v2.create", 0, 0),
    ("decode.raydium-cpmm.buy", 0, 0),
    ("decode.raydium-cpmm.two_swaps", 0, 0),
    ("decode.raydium-cpmm.beside_another_event", 0, 0),
    ("decode.raydium-cpmm.withdraw", 0, 0),
    ("decode.meteora_dbc.create_and_buys", 0, 0),
    ("decode.meteora_dbc.buy_completes", 0, 0),
    ("decode.meteora_dbc.sale", 0, 0),
    ("decode.meteora_dbc.hook_buy", 0, 0),
    ("decode.meteora_dbc.migrate", 0, 0),
    ("decode.orca-whirlpool.swap", 0, 0),
    ("decode.orca-whirlpool.withholding_route", 0, 0),
    ("decode.orca-whirlpool.two_hop", 0, 0),
    ("decode.orca-whirlpool.bot_position", 0, 0),
    ("decode.moonit.buy", 0, 0),
    ("decode.moonit.sale", 0, 0),
    ("decode.moonit.create_and_buy", 0, 0),
    ("decode.raydium-v4.sale", 0, 0),
    ("decode.raydium-v4.routed", 0, 0),
    ("decode.raydium-v4.deposit", 0, 0),
    ("decode.meteora-dlmm.swap", 0, 0),
    ("decode.meteora-dlmm.host_into_output", 0, 0),
    ("decode.meteora-dlmm.withheld", 0, 0),
    ("decode.raydium-clmm.swap", 0, 0),
    ("decode.raydium-clmm.withheld", 0, 0),
    ("decode.raydium-clmm.fee_on_output", 0, 0),
    ("decode.raydium-clmm.two_swaps", 0, 0),
    ("decode.raydium-clmm.decrease", 0, 0),
    ("decode.raydium-launchlab.buy", 0, 0),
    ("decode.raydium-launchlab.create_and_complete", 0, 0),
    ("decode.raydium-launchlab.both_withheld", 0, 0),
    ("decode.meteora-damm-v1.swap", 0, 0),
    ("decode.meteora-damm-v1.host", 0, 0),
    ("decode.heaven.buy", 0, 0),
    ("decode.heaven.pro_sale", 0, 0),
    ("decode.heaven.create", 0, 0),
    ("decode.boop-fun.first_buy", 0, 0),
    ("decode.boop-fun.routed_sale", 0, 0),
    ("decode.boop-fun.create", 0, 0),
    ("decode.memefun.buy", 0, 0),
    ("decode.memefun.routed_sale", 0, 0),
    ("decode.memefun.create", 0, 0),
    ("decode.metadao.routed_swap", 0, 0),
    ("decode.trends.sale", 0, 0),
    ("decode.trends.routed_buy", 0, 0),
    ("decode.trends.create", 0, 0),
    ("decode.virtuals.buy", 0, 0),
    ("decode.virtuals.routed_sale", 0, 0),
    ("decode.rise.buy", 0, 0),
    ("decode.rise.sale", 0, 0),
    ("decode.rise.routed_buy", 0, 0),
    ("decode.rise.routed_sale", 0, 0),
    ("decode.sendfun-amm.buy", 0, 0),
    ("decode.sendfun-amm.routed_sale", 0, 0),
    ("decode.sendfun-launchpad.routed_buy", 0, 0),
    ("decode.sendfun-launchpad.routed_sale", 0, 0),
    // Each list of the scratch grows from nothing to the route's size,
    // some more than once: its calls and their places, lines, payloads
    // and their bytes, balances' places, transfers, lamports and tokens
    // by account and by owner, Token-2022's flows, the legs, the stack,
    // the text of each key the logs name, and where the heights of each
    // instruction came from; the token accounts it opened; and the
    // trades': the legs with their roles, the wallets, the legs of a
    // wallet and the route each is part of, the legs of a route, the
    // route legs matched and the hops given a pool, the trades and the
    // legs of each.
    ("decode.route.cold", 31, 13_733),
];

#[test]
fn reading_a_transaction_allocates_nothing_once_warm() {
    let mut ops = decode::all().unwrap();
    let names: Vec<&str> = ops.iter().map(|op| op.name.as_str()).collect();
    let held: Vec<&str> = HELD.iter().map(|(name, ..)| *name).collect();
    assert_eq!(names, held);
    let mut wrong = Vec::new();
    for (op, (name, allocations, bytes)) in ops.iter_mut().zip(HELD) {
        let counts = op.counts();
        let want = Counts {
            allocations,
            bytes,
            reads: 0,
            derivations: 0,
        };
        if counts != want {
            wrong.push(format!("{name}: {counts:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// **What is counted is a reading that reads**: the made-up decoders
/// find each leg of the route, with heights and without, so a count of
/// 0 is not the count of a reading that stopped early.
#[test]
fn the_route_is_read_whole() {
    let legs = decode::route_reads().unwrap();
    let route = CallAt::top(2);
    let first = CallAt::inner(2, 0);
    let second = CallAt::inner(2, 4);
    let reserves = Some([u64::from_le_bytes([7; 8]), u64::from_le_bytes([8; 8])]);
    // In the order the calls ran: the route's own first.
    let once = [
        (route, 1_000_000, 2_000, None),
        (route, 500_000, 990, None),
        (first, 1_000_000, 2_000, reserves),
        (second, 500_000, 990, reserves),
    ];
    assert_eq!(legs, [once, once].concat());
}

/// **What is counted is trades that are read**: the route's hops under
/// its own legs, one trade of the wallet, once; the swap of a program no
/// decoder reads, from its moves, the right way round, beside one wallet
/// funded; the split sale, booked whole with its branch unread.
#[test]
fn the_trades_are_read_whole() {
    let trades = decode::trades_reads().unwrap();
    let wallet = trades[0].0;
    assert_eq!(
        trades,
        [
            (wallet, 1_500_000, 2_990, false, 0),
            (wallet, 1_500_000, 2_990, false, 1),
            (wallet, 1_000_000, 10_000, true, 0),
        ]
    );
}

/// **What is counted of a module's decoder is a reading that reads**: the
/// legs and launch records of each recorded transaction, every call read.
#[test]
fn the_recorded_transactions_are_read_whole() {
    assert_eq!(
        decode::recorded_reads().unwrap(),
        [
            ("decode.pumpfun.buy", 1, 1),
            ("decode.pumpfun.buy_first_layout", 1, 1),
            ("decode.pumpfun.sale_token_quoted", 1, 1),
            ("decode.pumpfun.create_and_buys", 3, 4),
            ("decode.pumpfun.buy_past_the_curve", 2, 3),
            ("decode.pumpfun.migrate", 0, 1),
            ("decode.pumpswap.buy", 1, 0),
            ("decode.pumpswap.sale_cashback", 1, 0),
            ("decode.pumpswap.hops", 2, 0),
            ("decode.pumpswap.boost", 1, 0),
            ("decode.pumpswap.deposit", 0, 0),
            ("decode.meteora_damm_v2.swap", 1, 0),
            ("decode.meteora_damm_v2.referred", 1, 0),
            ("decode.meteora_damm_v2.withholding_route", 4, 0),
            ("decode.meteora_damm_v2.zap", 1, 0),
            ("decode.meteora_damm_v2.create", 0, 0),
            ("decode.raydium-cpmm.buy", 1, 0),
            ("decode.raydium-cpmm.two_swaps", 2, 0),
            ("decode.raydium-cpmm.beside_another_event", 1, 0),
            ("decode.raydium-cpmm.withdraw", 0, 0),
            ("decode.meteora_dbc.create_and_buys", 2, 3),
            ("decode.meteora_dbc.buy_completes", 1, 3),
            ("decode.meteora_dbc.sale", 1, 1),
            ("decode.meteora_dbc.hook_buy", 1, 1),
            ("decode.meteora_dbc.migrate", 0, 1),
            ("decode.orca-whirlpool.swap", 1, 0),
            ("decode.orca-whirlpool.withholding_route", 5, 0),
            ("decode.orca-whirlpool.two_hop", 2, 0),
            ("decode.orca-whirlpool.bot_position", 0, 0),
            ("decode.moonit.buy", 1, 1),
            ("decode.moonit.sale", 1, 1),
            ("decode.moonit.create_and_buy", 1, 2),
            ("decode.raydium-v4.sale", 1, 0),
            ("decode.raydium-v4.routed", 1, 0),
            ("decode.raydium-v4.deposit", 0, 0),
            ("decode.meteora-dlmm.swap", 1, 0),
            ("decode.meteora-dlmm.host_into_output", 1, 0),
            ("decode.meteora-dlmm.withheld", 1, 0),
            ("decode.raydium-clmm.swap", 1, 0),
            ("decode.raydium-clmm.withheld", 1, 0),
            ("decode.raydium-clmm.fee_on_output", 1, 0),
            ("decode.raydium-clmm.two_swaps", 2, 0),
            ("decode.raydium-clmm.decrease", 0, 0),
            ("decode.raydium-launchlab.buy", 1, 1),
            ("decode.raydium-launchlab.create_and_complete", 1, 3),
            ("decode.raydium-launchlab.both_withheld", 2, 1),
            ("decode.meteora-damm-v1.swap", 1, 0),
            ("decode.meteora-damm-v1.host", 1, 0),
            ("decode.heaven.buy", 1, 1),
            ("decode.heaven.pro_sale", 1, 1),
            ("decode.heaven.create", 1, 2),
            ("decode.boop-fun.first_buy", 1, 1),
            ("decode.boop-fun.routed_sale", 1, 1),
            ("decode.boop-fun.create", 0, 1),
            ("decode.memefun.buy", 1, 1),
            ("decode.memefun.routed_sale", 1, 1),
            ("decode.memefun.create", 1, 2),
            ("decode.metadao.routed_swap", 2, 0),
            ("decode.trends.sale", 1, 1),
            ("decode.trends.routed_buy", 1, 1),
            ("decode.trends.create", 1, 2),
            ("decode.virtuals.buy", 1, 1),
            ("decode.virtuals.routed_sale", 2, 1),
            ("decode.rise.buy", 1, 0),
            ("decode.rise.sale", 1, 0),
            ("decode.rise.routed_buy", 1, 0),
            ("decode.rise.routed_sale", 1, 0),
            ("decode.sendfun-amm.buy", 1, 0),
            ("decode.sendfun-amm.routed_sale", 1, 0),
            ("decode.sendfun-launchpad.routed_buy", 1, 0),
            ("decode.sendfun-launchpad.routed_sale", 1, 0),
        ]
    );
}

/// **Every module's decoder is listed**, under its folder: the folders
/// of `venues/` exporting a `DECODER` are the listed ones, which the
/// tool `names` prints for the gate. A shared decoder implementation
/// without a deploy of its own does not count.
#[test]
fn every_decoder_of_the_workspace_is_listed() {
    let venues = Path::new(env!("CARGO_MANIFEST_DIR")).join("../venues");
    let mut folders: Vec<String> = std::fs::read_dir(&venues)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            ["src/lib.rs", "src/decode.rs"].iter().any(|file| {
                std::fs::read_to_string(path.join(file))
                    .is_ok_and(|src| src.contains("pub static DECODER:"))
            })
        })
        .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
        .collect();
    folders.sort();
    let mut listed: Vec<String> = decoders().iter().map(|d| d.folder.to_string()).collect();
    listed.sort();
    assert_eq!(
        listed, folders,
        "the decoders listed in perf/src/decode.rs, and the folders of venues/ with a decoder"
    );
}
