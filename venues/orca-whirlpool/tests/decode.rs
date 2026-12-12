//! **What the decoder reads of Orca Whirlpool's calls**, on transactions
//! mainnet ran (`tests/data/tx/` and `conformance/transactions/`, each a `TxBuf` file named by its hash,
//! with the transaction's log lines, which hold the program's events), and
//! on those transactions changed byte by byte where a proof needs bytes the
//! chain never wrote.

use std::path::Path;

use dad_decode::walk::NATIVE_MINT;
use dad_decode::{
    Address, CallAt, Change, Decode, Decoded, Decoders, FeeKind, FeeList, Kind, Leg, Needs,
    Scratch, TxBuf, Undecoded,
};
use dad_venue::Venue;
use dad_venue_orca_whirlpool::decode::{discriminator, Event, Layout, Traded, DECODER};
use dad_venue_orca_whirlpool::program::{instruction, PROGRAM, TRADED_EVENT};
use dad_venue_orca_whirlpool::MODULE;

/// The files of the transactions read here: what each is.
mod tx {
    /// `swap` (the token program's alone), top level: a coin sold for SOL.
    pub const SWAP: &str = "20cc7e4b014926b0aaef23859ef9ea6f141e57edfad8c17db4075654139e7ce2";
    /// `swap_v2` inside a route: a buy of a Token-2022 coin whose mint
    /// withholds 1,266,840 of the 42,227,989 the vault sent.
    pub const T22_OUT: &str = "b7b49f704942184d7874f2cd7fd57c70cf90299a7d3e0e08ee75d4f4e6b6a410";
    /// `swap_v2` inside a route: a sale of a Token-2022 coin whose mint
    /// withholds 74,155,292 of the 1,483,105,835 the trader paid.
    pub const T22_IN: &str = "83427ad31635abb88e348172aca15f74214a3c03324e5c662558bce9b97dd5bf";
    /// `two_hop_swap`, top level, both pools A to B: NEON to SOL to USDT.
    pub const TWO_HOP: &str = "61cb3f9b9ae18aa7668fb0dd4e42966bcf69dc5b88c397fdfd92449a2557a9be";
    /// A `swap`, then `two_hop_swap` whose first pool goes B to A, then
    /// liquidity put in by token amounts (`increase_liquidity_by_token_amounts_v2`).
    pub const TWO_HOP_B_TO_A: &str =
        "ee87d3d78bca6862b3b96f91dad60782b66918d2d1ef9bc5997bcdb70e08d14a";
    /// `two_hop_swap_v2` (SOL to a coin to USDC, the first pool's vault
    /// paying the second's), then two `swap`s.
    pub const TWO_HOP_V2: &str = "af5b8ea9648237eb3b7c763e2e77758b488f4d6e3a823abc14921f04ee08efc0";
    /// A position moved by a bot: liquidity taken out twice, its fees
    /// collected, a `swap_v2` that moved nothing but the price, the range
    /// reset, liquidity put back.
    pub const ZERO: &str = "2f5c7843a1211801cb97795a0c5d861dcfb2c8899fb31236a71de38aa8732faf";
    /// `swap_v2` under Jupiter's route, after another venue's hop.
    pub const IN_ROUTE: &str = "82f45e9ae8ecea8ad4192b7e1a5a2438244a990f17b5a95dd33a2be87a39a41e";
    /// `reposition_liquidity_v2`: a position's tokens moved both ways.
    pub const REPOSITION: &str = "cc6a1fa9bd8083907554e4381c7a3cfc260f9635a165ef9973a13dc384ae5850";
    /// Liquidity put in and taken out, of each instruction.
    pub const INCREASE: &str = "824793a3a41e43b0c7b20dfb85e36e6aa1202535567efe81891555475350a8a8";
    pub const DECREASE: &str = "7e2b6b8a8efe0d34909834048a97537a8a2954ea974d1bd0fc640ee4cfefe07f";
    pub const INCREASE_V2: &str =
        "a81de37151bb77cc60991656e4752fad5fb83bbc55b57cb64f82263d745f1a68";
    pub const DECREASE_V2: &str =
        "de9a70bed77a4d0d6feb43737fda135a2011c9305803b405dfb017872caa4e31";
    pub const BY_AMOUNTS: &str = "396a9d2d2a3a5d7c509b4d9c19fd3ee7c1fc99b71b18f742a8df0dedca736fc0";
    /// Today's decoder's kept transactions (its `tests/orca_whirlpool_pool.rs`):
    /// a sale of poNS for SOL split between a `swap` and two
    /// `two_hop_swap`s, through USDC and through 6GmA (`2GA2vHnS…`); a
    /// `two_hop_swap_v2` PUMP to USDT to SOL, then more PUMP put in by token
    /// amounts (`Lg2Pz5YD…`); one `swap_v2` of USDC for BRNT (`5CXbv1Pb…`);
    /// a route of USDC into TSLAx and on into a curve (`2UZye9kn…`).
    pub const TWO_HOP_SPLIT: &str =
        "546abd7b2a53d9dcd7623dfd77460fdae97d7e6813e17855ab8f411a5a9c76e2";
    pub const TWO_HOP_V2_THEN_DEPOSIT: &str =
        "fef74d4d40457280acdc3f2142f85a779f3ff93ebbaa48562fa9d0c48eb2e49f";
    pub const SWAP_V2_ALONE: &str =
        "f92eece1be32f4402a1651fc27604a0bacaf65883243eecf000756f626353f5d";
    /// `swap_v2` in a route on into a launch curve: a buy of a Token-2022
    /// coin whose mint withholds part of what the vault sent, the one move
    /// into the trader's account of it.
    pub const T22_OUT_ONCE: &str =
        "dfb6a0597438ab4e50f0b1207207ff62e9551a59623c2e56f975ccc2da7f231c";
    pub const ROUTE_INTO_A_CURVE: &str =
        "5d4560ceb0608aa9dbf488f0ecd5046ce44345667d015d9e42621a6cf5a579ec";
}

fn addr(s: &str) -> Address {
    s.parse().expect("an address")
}

// Cross-venue recordings keep their full logs in the conformance corpus.
fn transaction_dirs() -> [std::path::PathBuf; 2] {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    [
        root.join("tests/data/tx"),
        root.join("../../conformance/transactions/orca-whirlpool"),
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

fn decoders() -> Decoders {
    Decoders::new([&DECODER as &dyn Decode])
        .expect("a registry")
        .with_quotes(&QUOTES)
}

/// Reads `buf` with the decoder alone, and hands what it read to `check`.
fn decoded<T>(buf: &TxBuf, check: impl FnOnce(&Decoded, &dad_decode::Tx<'_>) -> T) -> T {
    let view = buf.view();
    let tx = view.tx();
    let mut scratch = Scratch::default();
    let d = decoders().decode(&tx, &mut scratch);
    check(d, &tx)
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

/// The `Traded` events `call` logged, as the decoder reads them.
fn traded_at(d: &Decoded, tx: &dad_decode::Tx<'_>, call: CallAt) -> Vec<Traded> {
    let cx = d.cx(tx).expect("a read transaction");
    cx.log_data(call)
        .expect("the call's lines")
        .filter_map(|p| match Event::read(p.bytes) {
            Some(Ok(Event::Traded(e))) => Some(e),
            _ => None,
        })
        .collect()
}

/// The places of the program's calls among `buf`'s calls, in the order
/// they ran.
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

/// The position of `buf`'s `i`-th call.
fn at(buf: &TxBuf, i: usize) -> CallAt {
    CallAt {
        outer: buf.calls[i].outer,
        inner: buf.calls[i].inner,
    }
}

/// What the token programs moved under `call` of `mint` out of (`out`) or
/// into the account `account`.
fn moved(
    d: &Decoded,
    tx: &dad_decode::Tx<'_>,
    call: CallAt,
    mint: &Address,
    account: &Address,
    out: bool,
) -> u64 {
    d.transfers()
        .iter()
        .filter(|t| t.by == Some(call) && t.mint == Some(*mint))
        .filter(|t| {
            let side = if out { t.source } else { t.destination };
            side.and_then(|k| tx.key(k)) == Some(account)
        })
        .map(|t| t.atoms)
        .sum()
}

/// What Token-2022 held back in `account` over the transaction.
fn withheld(d: &Decoded, tx: &dad_decode::Tx<'_>, account: &Address) -> u64 {
    d.withheld()
        .iter()
        .filter(|w| tx.key(w.account) == Some(account))
        .map(|w| w.atoms)
        .sum()
}

/// **The decoder is the module's venue**: its names and program are the
/// module's `Info`'s; no address of the program never trades (each pool's
/// vaults are owned by its own account).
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

fn sighash(namespace: &str, name: &str) -> [u8; 8] {
    let digest = dad_wire::pda::sha256v(&[namespace.as_bytes(), b":", name.as_bytes()]);
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest[..8]);
    out
}

/// **Every discriminator the decoder reads is the hash of its name**, and
/// each instruction has the layout its accounts are read by; what the
/// decoder does not read has none.
#[test]
fn the_discriminators_are_the_hashes_of_their_names() {
    for (bytes, name) in [
        (discriminator::TWO_HOP_SWAP, "two_hop_swap"),
        (discriminator::TWO_HOP_SWAP_V2, "two_hop_swap_v2"),
        (discriminator::INCREASE_LIQUIDITY, "increase_liquidity"),
        (
            discriminator::INCREASE_LIQUIDITY_V2,
            "increase_liquidity_v2",
        ),
        (
            discriminator::INCREASE_LIQUIDITY_BY_TOKEN_AMOUNTS_V2,
            "increase_liquidity_by_token_amounts_v2",
        ),
        (discriminator::DECREASE_LIQUIDITY, "decrease_liquidity"),
        (
            discriminator::DECREASE_LIQUIDITY_V2,
            "decrease_liquidity_v2",
        ),
    ] {
        assert_eq!(bytes, sighash("global", name), "{name}");
    }
    for (bytes, name) in [
        (
            discriminator::LIQUIDITY_INCREASED_EVENT,
            "LiquidityIncreased",
        ),
        (
            discriminator::LIQUIDITY_DECREASED_EVENT,
            "LiquidityDecreased",
        ),
        (TRADED_EVENT, "Traded"),
    ] {
        assert_eq!(bytes, sighash("event", name), "{name}");
    }
    for (data, layout) in [
        (instruction::SWAP, Layout::Swap),
        (instruction::SWAP_V2, Layout::SwapV2),
        (discriminator::TWO_HOP_SWAP, Layout::TwoHop),
        (discriminator::TWO_HOP_SWAP_V2, Layout::TwoHopV2),
        (
            discriminator::INCREASE_LIQUIDITY,
            Layout::Liquidity(Change::Add),
        ),
        (
            discriminator::DECREASE_LIQUIDITY,
            Layout::Liquidity(Change::Remove),
        ),
        (
            discriminator::INCREASE_LIQUIDITY_V2,
            Layout::LiquidityV2(Change::Add),
        ),
        (
            discriminator::INCREASE_LIQUIDITY_BY_TOKEN_AMOUNTS_V2,
            Layout::LiquidityV2(Change::Add),
        ),
        (
            discriminator::DECREASE_LIQUIDITY_V2,
            Layout::LiquidityV2(Change::Remove),
        ),
    ] {
        assert_eq!(Layout::of(&data), Some(layout));
    }
    for name in [
        "initialize_pool",
        "initialize_pool_v2",
        "open_position",
        "open_position_with_token_extensions",
        "close_position",
        "collect_fees",
        "collect_fees_v2",
        "collect_reward",
        "collect_protocol_fees",
        "update_fees_and_rewards",
        "reset_position_range",
        "reposition_liquidity_v2",
    ] {
        assert_eq!(Layout::of(&sighash("global", name)), None, "{name}");
    }
}

/// **Each swap's sides are what left the trader's account and what
/// reached it**: its input all that the token program took from the
/// trader's account under the call, its output what it sent the account
/// less what the output's mint withheld of it, the fee the event states.
/// On every swap through one pool of every recorded transaction (a pool
/// of a route through two names the trader's accounts only where they
/// took part). On the Token-2022 buy the mint withholds 1,266,840 of the
/// 42,227,989 the vault sent, the event's fee, which Token-2022 held back
/// in the trader's account with the route's others; on the sale the input is what left the
/// trader, 74,155,292 more than its vault received. Seen red on a decoder
/// that books the output as the vault sent it, and on one that books the
/// input as the vault received it.
#[test]
fn each_side_is_what_left_or_reached_the_traders_account() {
    let mut checked = 0;
    for name in every_file() {
        decoded(&read(&name), |d, tx| {
            assert_eq!(d.undecoded(), [], "{name}: every call read");
            for leg in d.legs() {
                let events = traded_at(d, tx, leg.at);
                let [e] = events[..] else {
                    continue;
                };
                let (paid, got) = (&leg.input, &leg.output);
                let paid_from = paid.account.expect("the trader's account of the input");
                let got_into = got.account.expect("the trader's account of the output");
                assert_eq!(
                    moved(d, tx, leg.at, &paid.mint, &paid_from, true),
                    paid.atoms,
                    "{name}: paid"
                );
                assert_eq!(
                    moved(d, tx, leg.at, &got.mint, &got_into, false) - e.output_transfer_fee,
                    got.atoms,
                    "{name}: got"
                );
                checked += 1;
            }
        });
    }
    assert_eq!(checked, 11, "swaps through one pool checked");
    decoded(&read(tx::T22_OUT), |d, tx| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        let [e] = traded_at(d, tx, leg.at)[..] else {
            panic!("one event");
        };
        let account = leg.output.account.expect("the trader's account");
        assert_eq!(
            (
                moved(d, tx, leg.at, &leg.output.mint, &account, false),
                leg.output.atoms,
                e.output_transfer_fee
            ),
            (42_227_989, 40_961_149, 1_266_840)
        );
        // Token-2022 held back in the account at least the event's fee:
        // the route moves more of the coin through it.
        assert!(withheld(d, tx, &account) >= e.output_transfer_fee);
    });
    decoded(&read(tx::T22_IN), |d, tx| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        let [e] = traded_at(d, tx, leg.at)[..] else {
            panic!("one event");
        };
        assert_eq!(
            (leg.input.atoms, e.input_amount, e.input_transfer_fee),
            (1_483_105_835, 1_483_105_835, 74_155_292)
        );
    });
}

/// The fees of a leg as `(kind, mint, atoms)`.
fn fees(leg: &Leg) -> Vec<(FeeKind, Address, u64)> {
    leg.fees.iter().map(|f| (f.kind, f.mint, f.atoms)).collect()
}

/// **A swap's fees are the liquidity providers' and the protocol's, both
/// in the input's mint**, as its event states them; a leg names no base
/// and no reserves after it. Seen red on the fees put in the output's
/// mint.
#[test]
fn a_swaps_fees_are_the_providers_and_the_protocols_of_the_input() {
    let coin = addr("61V8vBaqAGMpgDQi4JcAwo1dmBGHsyhzodcPqnEVpump");
    decoded(&read(tx::SWAP), |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        assert_eq!(
            (
                leg.input.mint,
                leg.input.atoms,
                leg.output.mint,
                leg.output.atoms
            ),
            (coin, 297_000_000, NATIVE_MINT, 109_342_987)
        );
        assert_eq!(
            fees(leg),
            [
                (FeeKind::Lp, coin, 413_426),
                (FeeKind::Protocol, coin, 61_775)
            ]
        );
        assert_eq!((leg.base, leg.reserves_after), (None, None));
        assert_eq!(leg.program, PROGRAM);
    });
}

/// **Each swap names its pool and its trader where its layout puts
/// them**: `swap` the token authority at 1 and the pool at 2, `swap_v2`
/// at 3 and 4, both the transaction's signer here. Seen red on `swap_v2`'s
/// accounts read in `swap`'s order (the pool then the memo program, which
/// the event's pool refuses).
#[test]
fn each_swap_names_its_pool_and_trader_where_its_layout_puts_them() {
    for (name, trader, pool) in [(tx::SWAP, 1, 2), (tx::IN_ROUTE, 3, 4)] {
        let buf = read(name);
        decoded(&buf, |d, tx| {
            let [leg] = d.legs() else {
                panic!("{name}: one leg: {:?}", d.legs());
            };
            let cx = d.cx(tx).expect("a read transaction");
            assert_eq!(Some(&leg.trader), cx.account(leg.at, trader), "{name}");
            assert_eq!(leg.pool.as_ref(), cx.account(leg.at, pool), "{name}");
        });
    }
}

/// **A route through two pools is a leg on each, in the order they ran**,
/// the trader's in both, the first leg's output the second's input. In
/// `two_hop_swap` (A to B on both pools; and B to A on the first, the
/// way the instruction's byte 25 says) each leg names the trader's two
/// accounts; in `two_hop_swap_v2` the first pool's vault pays the
/// second's, and neither of those two sides names an account. Seen red on
/// the second pool's mints read from the first pool's vaults.
#[test]
fn a_route_through_two_pools_is_a_leg_on_each() {
    let sol = NATIVE_MINT;
    let (neon, usdt, usdc) = (
        addr("NeonTjSjsuo3rexg9o6vHuMXw62f9V7zvmu8M8Zut44"),
        addr("Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB"),
        addr("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
    );
    let route = |name: &str| -> Vec<Leg> {
        let buf = read(name);
        let i = program_calls(&buf)
            .into_iter()
            .find(|&i| {
                matches!(
                    Layout::of(&buf.calls[i].data),
                    Some(Layout::TwoHop | Layout::TwoHopV2)
                )
            })
            .expect("a route through two pools");
        let call = at(&buf, i);
        decoded(&buf, |d, _| {
            d.legs().iter().filter(|l| l.at == call).copied().collect()
        })
    };
    let [one, two] = route(tx::TWO_HOP)[..] else {
        panic!("two legs");
    };
    assert_eq!(
        (
            one.input.mint,
            one.input.atoms,
            one.output.mint,
            one.output.atoms
        ),
        (neon, 27_359_000_000_000, sol, 273_283_687)
    );
    assert_eq!(
        (
            two.input.mint,
            two.input.atoms,
            two.output.mint,
            two.output.atoms
        ),
        (sol, 273_283_687, usdt, 20_212_554)
    );
    assert_eq!(one.output.account, two.input.account);
    assert!(one.output.account.is_some());
    assert_eq!(one.trader, two.trader);

    let [one, two] = route(tx::TWO_HOP_B_TO_A)[..] else {
        panic!("two legs");
    };
    assert_eq!(
        (one.input.atoms, one.output.mint, one.output.atoms),
        (7_909_249, sol, 93_674)
    );
    assert_eq!(
        (
            two.input.mint,
            two.input.atoms,
            two.output.mint,
            two.output.atoms
        ),
        (sol, 93_674, usdc, 6_924)
    );

    let [one, two] = route(tx::TWO_HOP_V2)[..] else {
        panic!("two legs");
    };
    let coin = addr("2b1kV6DkPAnxd5ixfnxCpjxmKwqjjaYmCZfHsFu24GXo");
    assert_eq!(
        (
            one.input.mint,
            one.input.atoms,
            one.output.mint,
            one.output.atoms
        ),
        (sol, 60_480_914, coin, 4_478_603)
    );
    assert_eq!(
        (
            two.input.mint,
            two.input.atoms,
            two.output.mint,
            two.output.atoms
        ),
        (coin, 4_478_603, usdc, 4_478_885)
    );
    assert_eq!((one.output.account, two.input.account), (None, None));
    assert!(one.input.account.is_some() && two.output.account.is_some());
    assert_eq!(
        one.trader,
        addr("39axwtEXtpHKMP5N5M4UzxJUGi5LBMPsALmCqqEuKoak")
    );
    assert_eq!(one.trader, two.trader);
}

/// **A swap that moved nothing is no trade**: of the bot's eight calls,
/// the `swap_v2` whose event says nothing went in and nothing came out
/// gives no leg and no refusal, and the liquidity it put back and took
/// out around it is read. Seen red on a decoder that writes a leg of
/// zeros.
#[test]
fn a_swap_that_moved_nothing_is_no_trade() {
    let buf = read(tx::ZERO);
    let swap = program_calls(&buf)
        .into_iter()
        .find(|&i| Layout::of(&buf.calls[i].data) == Some(Layout::SwapV2))
        .expect("the swap");
    decoded(&buf, |d, tx| {
        let [e] = traded_at(d, tx, at(&buf, swap))[..] else {
            panic!("one event");
        };
        assert!(e.is_empty());
        assert_ne!(e.pre_sqrt_price, e.post_sqrt_price, "the price moved");
        assert_eq!(d.legs(), []);
        assert_eq!(d.undecoded(), []);
        let changes: Vec<Change> = d.liquidities().iter().map(|l| l.change).collect();
        assert_eq!(changes, [Change::Remove, Change::Remove, Change::Add]);
    });
}

/// **Liquidity put in or taken out is what left the authority's accounts
/// or reached them**, as the token program moved it under the call: on
/// each of the five instructions, the authority the one its layout names,
/// the pool the call's first account. Seen red on the v2 accounts read in
/// the first layout's order.
#[test]
fn liquidity_is_what_left_or_reached_the_authoritys_accounts() {
    for (name, change, authority) in [
        (tx::INCREASE, Change::Add, 2),
        (tx::DECREASE, Change::Remove, 2),
        (tx::INCREASE_V2, Change::Add, 4),
        (tx::DECREASE_V2, Change::Remove, 4),
        (tx::BY_AMOUNTS, Change::Add, 4),
    ] {
        decoded(&read(name), |d, tx| {
            assert_eq!(d.undecoded(), [], "{name}");
            let cx = d.cx(tx).expect("a read transaction");
            let [l] = d.liquidities() else {
                panic!("{name}: one record: {:?}", d.liquidities());
            };
            assert_eq!(l.change, change, "{name}");
            assert_eq!(Some(&l.owner), cx.account(l.at, authority), "{name}");
            assert_eq!(Some(&l.pool), cx.account(l.at, 0), "{name}");
            assert_eq!(l.lp, None);
            for side in l.sides.iter().flatten() {
                let account = side.account.expect("the authority's account");
                let out = change == Change::Add;
                assert_eq!(
                    moved(d, tx, l.at, &side.mint, &account, out),
                    side.atoms,
                    "{name}: {}",
                    side.mint
                );
            }
        });
    }
    decoded(&read(tx::INCREASE), |d, _| {
        let sides: Vec<(Address, u64)> = d.liquidities()[0]
            .sides
            .iter()
            .flatten()
            .map(|s| (s.mint, s.atoms))
            .collect();
        assert_eq!(
            sides,
            [
                (
                    addr("A7bdiYdS5GjqGFtxf17ppRHtDKPkkRqbKtR27dxvQXaS"),
                    1_335_408
                ),
                (
                    addr("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
                    24_004_370
                ),
            ]
        );
    });
}

/// **What the decoder does not read gives nothing**: a position's tokens
/// moved both ways by `reposition_liquidity_v2` are no record and no
/// refusal.
#[test]
fn a_reposition_gives_nothing() {
    decoded(&read(tx::REPOSITION), |d, _| {
        assert!(d.records().is_empty());
        assert_eq!(d.undecoded(), []);
    });
}

/// The undecoded calls of `buf`, as the decoder reads it.
fn undecoded(buf: &TxBuf) -> Vec<(CallAt, Undecoded)> {
    decoded(buf, |d, _| {
        assert!(d.records().is_empty(), "nothing kept of a refused call");
        d.undecoded().to_vec()
    })
}

/// **A swap through one pool whose lines are not all there is read from
/// its two transfers**, every other call needs the logs, and the decoder
/// needs the token balances: on every recorded transaction without its
/// logs, each `swap` and `swap_v2` gives the leg it gives with them (its
/// pool, trader, mints, accounts and amounts; the output of a Token-2022
/// coin what reached the trader, 42,227,989 sent less 1,266,840
/// withheld, as the balances say) with no fee, which no transfer says;
/// a swap that moved nothing still gives none; each route through two
/// pools and each liquidity call is `Needs` of the logs. Without token
/// balances every call is `Needs` of them. Seen red on the decoder that
/// refused a swap without its lines, and on one that read the output's
/// withheld part as the trader's.
#[test]
fn a_swap_without_its_lines_is_read_from_its_transfers() {
    let (mut swaps, mut twice) = (0, 0);
    for name in every_file() {
        let buf = read(&name);
        let with: Vec<Leg> = decoded(&buf, |d, _| d.legs().to_vec());
        let mut bare = buf.clone();
        bare.logs = None;
        let (without, refused) = decoded(&bare, |d, _| (d.legs().to_vec(), d.undecoded().to_vec()));
        for i in program_calls(&buf) {
            let (call, layout) = (at(&buf, i), Layout::of(&buf.calls[i].data));
            let of = |legs: &[Leg]| -> Vec<Leg> {
                legs.iter().filter(|l| l.at == call).copied().collect()
            };
            match layout {
                Some(Layout::Swap | Layout::SwapV2)
                    if refused.contains(&(call, Undecoded::Needs(Needs::LOGS))) =>
                {
                    // The one swap whose output's account the coin reached
                    // twice: what was withheld of each no line says.
                    assert_eq!(name, tx::T22_OUT, "{call:?}");
                    assert!(of(&without).is_empty());
                    twice += 1;
                }
                Some(Layout::Swap | Layout::SwapV2) => {
                    let want: Vec<Leg> = of(&with)
                        .into_iter()
                        .map(|l| Leg {
                            fees: FeeList::new(),
                            ..l
                        })
                        .collect();
                    assert_eq!(of(&without), want, "{name} {call:?}");
                    swaps += want.len();
                }
                Some(_) => assert!(
                    refused.contains(&(call, Undecoded::Needs(Needs::LOGS))),
                    "{name} {call:?}"
                ),
                None => {}
            }
        }
    }
    assert_eq!(swaps, 10);
    assert_eq!(twice, 1);
    let mut buf = read(tx::T22_OUT_ONCE);
    buf.logs = None;
    decoded(&buf, |d, tx| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        let account = leg.output.account.expect("the trader's account");
        let sent = moved(d, tx, leg.at, &leg.output.mint, &account, false);
        // 3,337,842 withheld, as the balances say and the event does.
        assert_eq!((sent, leg.output.atoms), (111_261_375, 107_923_533));
    });
    for name in [tx::SWAP, tx::INCREASE, tx::IN_ROUTE] {
        let mut buf = read(name);
        buf.tokens = None;
        let want: Vec<(CallAt, Undecoded)> = program_calls(&buf)
            .into_iter()
            .map(|i| (at(&buf, i), Undecoded::Needs(Needs::TOKENS)))
            .collect();
        assert_eq!(undecoded(&buf), want, "{name}");
    }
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

/// `buf` with its `Program data:` lines of the event `first` changed by
/// `change` (`None` drops the line), the `n`-th of them only.
fn with_event(
    buf: &TxBuf,
    first: [u8; 8],
    n: usize,
    change: impl Fn(&mut Vec<u8>) -> bool,
) -> TxBuf {
    let mut b = buf.clone();
    let lines = b.logs.as_mut().expect("the logs");
    let mut seen = 0;
    let mut out = Vec::new();
    for line in lines.drain(..) {
        let payload = line
            .strip_prefix("Program data: ")
            .and_then(decode64)
            .filter(|p| p.starts_with(&first));
        match payload {
            Some(mut p) if seen == n => {
                seen += 1;
                if change(&mut p) {
                    out.push(format!("Program data: {}", base64(&p)));
                }
            }
            Some(_) => {
                seen += 1;
                out.push(line);
            }
            None => out.push(line),
        }
    }
    assert!(seen > n, "the event to change");
    *lines = out;
    b
}

/// A `Program data:` field read back.
fn decode64(s: &str) -> Option<Vec<u8>> {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bits = 0u32;
    let mut n = 0;
    let mut out = Vec::new();
    for c in s.bytes().take_while(|&c| c != b'=') {
        let v = ABC.iter().position(|&a| a == c)? as u32;
        bits = (bits << 6) | v;
        n += 6;
        if n >= 8 {
            n -= 8;
            out.push((bits >> n) as u8);
        }
    }
    Some(out)
}

/// **An event that does not agree with its call is no record of it**:
/// one that names another pool, one whose way is not the instruction's,
/// one cut short, a swap with a second `Traded` of its own and a route
/// with one of its two dropped are each `Layout`, and nothing of the call
/// is kept. Seen red on each check removed.
#[test]
fn an_event_that_does_not_agree_with_its_call_is_layout() {
    let layout = |buf: &TxBuf| -> Vec<Undecoded> {
        undecoded(buf).into_iter().map(|(_, why)| why).collect()
    };
    let swap = read(tx::SWAP);
    // Another pool: its first byte changed.
    let other_pool = with_event(&swap, TRADED_EVENT, 0, |p| {
        p[8] ^= 1;
        true
    });
    assert_eq!(layout(&other_pool), [Undecoded::Layout]);
    // The way: the instruction's byte 41 turned over.
    let [i] = program_calls(&swap)[..] else {
        panic!("one call");
    };
    let mut other_way = swap.clone();
    other_way.calls[i].data[41] ^= 1;
    assert_eq!(layout(&other_way), [Undecoded::Layout]);
    // Cut short: the event's last byte gone.
    let cut = with_event(&swap, TRADED_EVENT, 0, |p| {
        p.pop();
        true
    });
    assert_eq!(layout(&cut), [Undecoded::Layout]);
    // A second event of its own: the line said twice.
    let mut twice = swap.clone();
    let lines = twice.logs.as_mut().expect("the logs");
    let line = lines
        .iter()
        .position(|l| {
            l.strip_prefix("Program data: ")
                .and_then(decode64)
                .is_some_and(|p| p.starts_with(&TRADED_EVENT))
        })
        .expect("the event's line");
    let again = lines[line].clone();
    lines.insert(line, again);
    assert_eq!(layout(&twice), [Undecoded::Layout]);
    // A route with its second event dropped.
    let route = with_event(&read(tx::TWO_HOP), TRADED_EVENT, 1, |_| false);
    assert_eq!(layout(&route), [Undecoded::Layout]);
}

/// **A mint that withheld more than the vault sent is unbalanced**: the
/// Token-2022 buy with its event's output fee made larger than its
/// output.
#[test]
fn an_output_fee_past_the_output_is_unbalanced() {
    let buf = with_event(&read(tx::T22_OUT), TRADED_EVENT, 0, |p| {
        // The output's fee, after the pool, the way and two prices and
        // the input, the output and the input's fee.
        let at = 8 + 32 + 1 + 16 + 16 + 8 + 8 + 8;
        p[at..at + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        true
    });
    let why: Vec<Undecoded> = undecoded(&buf).into_iter().map(|(_, w)| w).collect();
    assert_eq!(why, [Undecoded::Unbalanced]);
}

/// The legs of `name` as `(pool, mint in, atoms in, mint out, atoms out)`,
/// in the order they ran.
fn legs_of(name: &str) -> Vec<(Address, Address, u64, Address, u64)> {
    decoded(&read(name), |d, _| {
        assert_eq!(d.undecoded(), [], "{name}");
        d.legs()
            .iter()
            .map(|l| {
                (
                    l.pool.expect("a pool"),
                    l.input.mint,
                    l.input.atoms,
                    l.output.mint,
                    l.output.atoms,
                )
            })
            .collect()
    })
}

/// **Today's kept transactions read the same legs from the events**, each
/// pool where its layout names it (today's `tests/orca_whirlpool_pool.rs`,
/// whose numbers are the events' `Traded`): the split sale's direct swap
/// and its two routes' four pools; the `two_hop_swap_v2`'s two pools and
/// no leg of the liquidity put in after it; the lone `swap_v2`'s pool at
/// 4, not the token program at 0; the route's `swap_v2` on its pool.
#[test]
fn todays_kept_transactions_read_the_same_legs() {
    let (sol, usdc, usdt) = (
        NATIVE_MINT,
        addr("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
        addr("Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB"),
    );
    let pons = addr("poNSfquKq512ApeYjVghwViSun4x1MhCqHVH2Paq4jN");
    let pump = addr("pumpCmXqMfrsAkQ5r49WcJnRayYRqmXz6ae8H7H9Dfn");
    let mid = addr("6GmAFSYs4gk3FDao5FzzySQpPZaWsa4rUJHacpMpUNgx");
    assert_eq!(
        legs_of(tx::TWO_HOP_SPLIT),
        [
            (
                addr("91K93sZfDnATcQKwEdJHtkpDXM25unxPEjyFyT7HUapQ"),
                pons,
                577_526_400,
                sol,
                33_789_283
            ),
            (
                addr("5hi5QczRiM9mvZiGXVi7u7C4j1WZ9PHBiNaNLhvc62c4"),
                pons,
                192_508_800,
                usdc,
                1_145_715
            ),
            (
                addr("4HppGTweoGQ8ZZ6UcCgwJKfi5mJD9Dqwy6htCpnbfBLW"),
                usdc,
                1_145_715,
                sol,
                11_273_870
            ),
            (
                addr("7QVkBgFmHwga55bkp6Fd4pt9118BiZMF5Gq9E54qYbvo"),
                pons,
                192_508_800,
                mid,
                4_148_157_765
            ),
            (
                addr("6ash7NazTfoeszf7UkKufy8JLTZyaJJtCdkWvsjwpb1d"),
                mid,
                4_148_157_765,
                sol,
                11_274_894
            ),
        ]
    );
    assert_eq!(
        legs_of(tx::TWO_HOP_V2_THEN_DEPOSIT),
        [
            (
                addr("H7odUfcTxMX318u58aLGkZ2TRQ11kLDHTJcwqzBp3RbA"),
                pump,
                8_758_106_786,
                usdt,
                33_122_122
            ),
            (
                addr("FwewVm8u6tFPGewAyHmWAqad9hmF7mvqxK4mJ7iNqqGC"),
                usdt,
                33_122_122,
                sol,
                325_865_849
            ),
        ]
    );
    decoded(&read(tx::TWO_HOP_V2_THEN_DEPOSIT), |d, _| {
        let [l] = d.liquidities() else {
            panic!("one record: {:?}", d.liquidities());
        };
        assert_eq!(l.change, Change::Add);
        assert_eq!(l.pool, addr("BofA2ViUSudPBTUms2KRuG6AHNeMawjNfwqTJDgx5BKW"));
    });
    let [(pool, ..)] = legs_of(tx::SWAP_V2_ALONE)[..] else {
        panic!("one leg");
    };
    assert_eq!(pool, addr("3bYZCXv6rWpbT3zizsTArUdZ4SEmDRMCWtjzasz8nVpK"));
    let [(pool, ..)] = legs_of(tx::ROUTE_INTO_A_CURVE)[..] else {
        panic!("one leg");
    };
    assert_eq!(pool, addr("6R4r93V5fcMzc13CL2enEepDSYcr4Qx3ptZBDwudTXCo"));
}

/// **An instruction cut short or of too few accounts names no pool**: a
/// first eight bytes the decoder does not know or does not have are no
/// layout, and a swap that names fewer accounts than its layout reads, or
/// whose way byte is missing, is `Layout` with nothing kept (today's
/// `an_unknown_or_truncated_instruction_has_no_pool`).
#[test]
fn an_instruction_cut_short_names_no_pool() {
    assert_eq!(Layout::of(&instruction::SWAP[..7]), None);
    assert_eq!(Layout::of(&[0u8; 8]), None);
    let buf = read(tx::SWAP_V2_ALONE);
    let [i] = program_calls(&buf)[..] else {
        panic!("one call");
    };
    let mut few = buf.clone();
    few.calls[i].accounts.truncate(4);
    assert_eq!(
        undecoded(&few),
        [(at(&buf, i), Undecoded::Layout)],
        "fewer accounts than the pool's place"
    );
    let mut cut = buf.clone();
    cut.calls[i].data.truncate(41);
    assert_eq!(
        undecoded(&cut),
        [(at(&buf, i), Undecoded::Layout)],
        "no way byte"
    );
}
