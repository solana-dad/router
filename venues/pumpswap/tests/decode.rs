//! **What the decoder reads of PumpSwap's calls**, on transactions
//! mainnet ran (`tests/data/tx/`, each a `TxBuf` file named by its hash,
//! written without the transactions' log lines, which the decoder does not
//! read), and on those transactions changed byte by byte where a proof
//! needs bytes the chain never wrote.

use std::path::Path;

use dad_decode::walk::NATIVE_MINT;
use dad_decode::{
    Address, CallAt, Change, Decode, Decoded, Decoders, Direction, FeeKind, Kind, Move, Scratch,
    TxBuf, Undecoded,
};
use dad_venue::Venue;
use dad_venue_pumpswap::decode::{discriminator, Event, Layout, DECODER};
use dad_venue_pumpswap::program::{self, instruction, PROGRAM};
use dad_venue_pumpswap::MODULE;

/// The files of the transactions read here: what each is.
mod tx {
    /// `buy_v2`, which pins the coins it buys, on a pool quoted in SOL.
    pub const BUY_V2: &str = "d2181f5292ab8138684e32cef2a7c9d03a0dc39a465f97119e7f71299c00f4ef";
    /// `sell_v2` on a pool quoted in SOL.
    pub const SELL_V2: &str = "99471987cedb35ac4fcfb9e67f805a79bbebcca65c042c7db3cac80a1d085321";
    /// `buy_exact_quote_in` of the first family on a pool quoted in USDC,
    /// under a route, its event from before the program stated a cashback.
    pub const FIRST_FAMILY_USDC_BUY: &str =
        "db6245cd41e034a2f3b52d4d5fed8b3aa00baeefd981432f92ac12ca2c6708e8";
    /// `sell` of the first family on a pool whose base is SOL.
    pub const SOL_BASE_SALE: &str =
        "ea8b148e506f21c2d5ecc85fcdcf0e9677ace117e71c4e1bfa4f3fa3b2ebff89";
    /// A buy of a coin that pays cashback, under an aggregator.
    pub const CASHBACK_BUY: &str =
        "38013d79957e01ac6de1261086e4ec11a7b3aa9155e6e1ac7f5d3927db26acbd";
    /// A sale of a coin that pays cashback, under a route.
    pub const CASHBACK_SALE: &str =
        "8ce1adb8913d6e1a64477e4c27f9e5a9c8f4216c73ce4ea25419e2b5249e3c74";
    /// `multi_hop_swap` through two pools: a sale into the coin the second
    /// pool sells for SOL; a buy of a coin with the coin the first pool
    /// buys with SOL.
    pub const HOPS_TWO_POOLS_SALE: &str =
        "c98ab3ef578acdf57ea00b5ae11fc0758a64621670ceb54f502584b9a6c96e3a";
    pub const HOPS_TWO_POOLS_BUY: &str =
        "67b1fb612f4c5ff42b0b16de4379a0a6dc14f6effe728ee3b5c702c6bd6c5d5e";
    /// `multi_hop_swap` from a pool into a launch curve, and from a launch
    /// curve into a pool.
    pub const HOPS_POOL_THEN_CURVE: &str =
        "731fd6ad3f1c93559b1b76fc7dc5ce82b28bb439a21691ff468283dd5087d46f";
    pub const HOPS_CURVE_THEN_POOL: &str =
        "04207b4cf6108c583f1f416e4d88bdd29c73d8d754c0392465c30d92c0341c52";
    /// `multi_hop_swap` of one hop, on the program's first build of it
    /// (a test cluster's), whose route names fifteen accounts of its own.
    pub const HOPS_FIRST_BUILD: &str =
        "76fc72e1179da3299b6e5db283d7defceec89775a158584c80e0f9398b6d89c4";
    /// `boost_buy_and_burn`: a buyback wallet buys and the program burns
    /// the coins; a crank signs.
    pub const BOOST: &str = "20d3a3bc1670c836becb230156a3c3f6cefa2febed0b746bb64cd46fc4c31cc5";
    /// A launch curve's migration, which creates its pool.
    pub const CREATE_POOL: &str =
        "edffb649ad621ce28cff45efee5f368e38d742b3452e5e778acb3eaaf62aefea";
    /// `deposit` and `withdraw`.
    pub const DEPOSIT: &str = "d46766e552ff189d4a08d90841cfcdde2ee3cbc2d4120cdcae224282025609a1";
    pub const WITHDRAW: &str = "d888f98f34290a54f1d65f1ad7f2659ff5759bc9398c14490659f281d1bfb130";
}

fn addr(s: &str) -> Address {
    s.parse().expect("an address")
}

fn read(name: &str) -> TxBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/tx");
    let bytes = std::fs::read(dir.join(format!("{name}.dadtx"))).expect("a recorded transaction");
    TxBuf::named(name, &bytes).expect("a file named by its hash")
}

static QUOTES: [Address; 1] = [NATIVE_MINT];

fn decoders() -> Decoders {
    Decoders::new([&DECODER as &dyn Decode])
        .expect("a registry")
        .with_quotes(&QUOTES)
}

/// Reads `buf` with the decoder alone, and hands what it read to `check`.
fn decoded(buf: &TxBuf, check: impl FnOnce(&Decoded, &dad_decode::Tx<'_>)) {
    let view = buf.view();
    let tx = view.tx();
    let mut scratch = Scratch::default();
    let d = decoders().decode(&tx, &mut scratch);
    check(d, &tx);
}

/// The legs as `(trader, input mint, input atoms, output mint, output
/// atoms)`.
fn legs(d: &Decoded) -> Vec<(Address, Address, u64, Address, u64)> {
    d.legs()
        .iter()
        .map(|l| {
            (
                l.trader,
                l.input.mint,
                l.input.atoms,
                l.output.mint,
                l.output.atoms,
            )
        })
        .collect()
}

/// Every recorded transaction, by its file's name.
fn every_file() -> Vec<String> {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/tx");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("the recorded transactions")
        .filter_map(|e| {
            let p = e.ok()?.path();
            let stem = p.file_stem()?.to_string_lossy().into_owned();
            (p.extension()? == "dadtx").then_some(stem)
        })
        .collect();
    names.sort();
    names
}

/// **The decoder is the module's venue**: its names and program are the
/// module's `Info`'s; it reads the calls alone.
#[test]
fn the_decoder_is_the_modules_venue() {
    let (identity, info) = (DECODER.identity(), MODULE.info());
    assert_eq!(
        (identity.name, identity.label, identity.aliases),
        (info.name, info.label, info.aliases)
    );
    assert_eq!(identity.programs, [info.program]);
    assert_eq!(identity.kind, Kind::Venue);
    assert!(DECODER.needs().is_empty());
}

fn sighash(namespace: &str, name: &str) -> [u8; 8] {
    let digest = dad_wire::pda::sha256v(&[namespace.as_bytes(), b":", name.as_bytes()]);
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest[..8]);
    out
}

/// **Every discriminator the decoder reads is the hash of its name**, and
/// each instruction has the layout its accounts are read by.
#[test]
fn the_discriminators_are_the_hashes_of_their_names() {
    for (bytes, name) in [
        (discriminator::MULTI_HOP_SWAP, "multi_hop_swap"),
        (discriminator::BOOST_BUY_AND_BURN, "boost_buy_and_burn"),
        (discriminator::CREATE_POOL, "create_pool"),
        (discriminator::DEPOSIT, "deposit"),
        (discriminator::WITHDRAW, "withdraw"),
    ] {
        assert_eq!(bytes, sighash("global", name), "{name}");
    }
    for (bytes, name) in [
        (discriminator::BUY_EVENT, "BuyEvent"),
        (discriminator::SELL_EVENT, "SellEvent"),
        (discriminator::CREATE_POOL_EVENT, "CreatePoolEvent"),
        (discriminator::DEPOSIT_EVENT, "DepositEvent"),
        (discriminator::WITHDRAW_EVENT, "WithdrawEvent"),
    ] {
        assert_eq!(bytes, sighash("event", name), "{name}");
    }
    for (data, layout) in [
        (instruction::BUY, Layout::Swap),
        (instruction::BUY_EXACT_QUOTE_IN, Layout::Swap),
        (instruction::SELL, Layout::Swap),
        (instruction::BUY_V2, Layout::Swap),
        (instruction::BUY_EXACT_QUOTE_IN_V2, Layout::Swap),
        (instruction::SELL_V2, Layout::Swap),
        (discriminator::MULTI_HOP_SWAP, Layout::Hops),
        (discriminator::BOOST_BUY_AND_BURN, Layout::Boost),
        (discriminator::CREATE_POOL, Layout::Liquidity),
        (discriminator::DEPOSIT, Layout::Liquidity),
        (discriminator::WITHDRAW, Layout::Liquidity),
    ] {
        assert_eq!(Layout::of(&data), Some(layout));
    }
    assert_eq!(Layout::of(&instruction::INIT_USER_VOLUME_ACCUMULATOR), None);
}

/// The call that made the leg at `at`: a hop's is the event's caller.
fn call_of(d: &Decoded, at: CallAt) -> CallAt {
    if d.is_event(at) {
        d.caller(at).expect("an event's caller")
    } else {
        at
    }
}

/// What the token program moved under `call` of `mint` out of (`out`) or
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

/// **Each leg's sides are what left the trader's account and what reached
/// it**, as the token program moved them under the leg's call: on a buy
/// the pool's part, the protocol's, the creator's and a coin's cashback,
/// on a sale what the pool paid less them. On every recorded transaction,
/// every side whose account the call names. Seen red on a decoder that
/// leaves the cashback out of a buy, and on one that reads the creator's
/// fee nowhere.
#[test]
fn each_side_is_what_left_or_reached_the_traders_account() {
    let mut checked = 0;
    for name in every_file() {
        decoded(&read(&name), |d, tx| {
            assert_eq!(d.undecoded(), [], "{name}: every call read");
            for leg in d.legs() {
                let call = call_of(d, leg.at);
                for (side, out) in [(&leg.input, true), (&leg.output, false)] {
                    let Some(account) = side.account else {
                        continue;
                    };
                    assert_eq!(
                        moved(d, tx, call, &side.mint, &account, out),
                        side.atoms,
                        "{name}: {:?} {}",
                        leg.at,
                        if out { "paid" } else { "got" }
                    );
                    checked += 1;
                }
            }
        });
    }
    assert_eq!(checked, 21, "sides checked");
}

/// **Every hop of `multi_hop_swap` is a leg**, at the event that logged
/// it, so that the hops and the launch curves' hops of one route are in
/// the order they ran; and the route is one trade. Seen red on a decoder
/// that reads a call's first event alone (a hop dropped), and on one that
/// places a hop at the route's call.
#[test]
fn every_hop_of_a_multi_hop_swap_is_a_leg() {
    let seller = addr("EHkXQxT8Pds63yVf4kVxfCgzrzSks181CryaqhdFdgAf");
    let (a, b) = (
        addr("2FZe2xmCaXUEE4ZZCZX1WsZduFWBqLLTJRTzp63ZZrm4"),
        addr("5tCju6YNxHq5zrA6tGndr6F7TK42mpUFmeE31cSFpump"),
    );
    decoded(&read(tx::HOPS_TWO_POOLS_SALE), |d, _| {
        assert_eq!(
            legs(d),
            [
                (seller, a, 356_023_778_063, b, 1_126_927_618),
                (seller, b, 1_126_927_618, NATIVE_MINT, 41_225_133),
            ]
        );
        let pools: Vec<_> = d.legs().iter().map(|l| (l.pool, l.base)).collect();
        assert_eq!(
            pools,
            [
                (
                    Some(addr("98RNYRdzA5k9amGaM9W8pDpSfECV1C1tRrhxaqfRJbXy")),
                    Some(a)
                ),
                (
                    Some(addr("8ewuF2o8ACro7fqWepZ3tKhkbBjndZU4Ldk9scRPw83d")),
                    Some(b)
                ),
            ]
        );
        let [t] = d.trades() else {
            panic!("one trade: {:?}", d.trades());
        };
        assert_eq!(
            (t.wallet, t.direction, t.base.atoms, t.quote.atoms),
            (seller, Direction::Sell, 356_023_778_063, 41_225_133)
        );
    });
    let buyer = addr("ACZzB5X42NLhPajbZJzgMPTne97bSHkabiNmw6JjiPgg");
    let (c, coin) = (
        addr("9oxWMhM4QN1hLGNutaTFcBjMjJce6QxrvVxAcGW6pump"),
        addr("BMdVnWUjQKD3HyFzeePmi7SbyB1SN6qjotGXQx58WLVo"),
    );
    decoded(&read(tx::HOPS_TWO_POOLS_BUY), |d, _| {
        assert_eq!(
            legs(d),
            [
                (buyer, NATIVE_MINT, 2_689_776, c, 654_973_754),
                (buyer, c, 654_973_754, coin, 48_310_013_187),
            ]
        );
        let [t] = d.trades() else {
            panic!("one trade: {:?}", d.trades());
        };
        assert_eq!(
            (t.direction, t.base.mint, t.base.atoms, t.quote.atoms),
            (Direction::Buy, coin, 48_310_013_187, 2_689_776)
        );
    });
    // Beside a launch curve's hop: the pool's hop is placed where it ran,
    // after the curve's call on the way out of a curve, before it on the
    // way in.
    for (name, after_the_curve) in [
        (tx::HOPS_CURVE_THEN_POOL, true),
        (tx::HOPS_POOL_THEN_CURVE, false),
    ] {
        decoded(&read(name), |d, tx| {
            let [leg] = d.legs() else {
                panic!("{name}: one leg of the pool, read {:?}", d.legs());
            };
            let curve = tx
                .calls
                .iter()
                .find(|c| tx.key(c.program) == Some(&program::CURVE_PROGRAM))
                .expect("the curve's hop")
                .at();
            assert!(d.is_event(leg.at), "{name}: at its event");
            assert_eq!(leg.at > curve, after_the_curve, "{name}: {:?}", leg.at);
        });
    }
    // The program's first build, whose route names fifteen accounts.
    decoded(&read(tx::HOPS_FIRST_BUILD), |d, _| {
        assert_eq!(
            legs(d),
            [(
                addr("Amie5RQHNNiKSX7u2Ded8CtjhoaeRC8aw1fY3zAox7Qp"),
                NATIVE_MINT,
                20_000_000,
                addr("EgVicYv8RpyLdci9GAnw4cGgpgohJVAzJ6M5u6uofair"),
                989_719_219_156
            )]
        );
    });
}

/// The fees of the one leg of `d`, by kind.
fn fees(d: &Decoded) -> Vec<(FeeKind, u64)> {
    let [leg] = d.legs() else {
        panic!("one leg: {:?}", d.legs());
    };
    leg.fees.iter().map(|f| (f.kind, f.atoms)).collect()
}

/// **A buy of a coin that pays cashback pays it**, on top, as a fee
/// credited to the buyer itself: its 491,086 lamports are the pool's
/// 485,021 and its share 98, the protocol's 4,511 and the 1,456 the
/// program moved into the account it keeps of the buyer's volume (the
/// address worked out here from the buyer, never by the decoder).
#[test]
fn a_cashback_buy_pays_its_cashback() {
    decoded(&read(tx::CASHBACK_BUY), |d, tx| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        assert_eq!(leg.input.atoms, 491_086);
        assert_eq!(
            fees(d),
            [
                (FeeKind::Lp, 98),
                (FeeKind::Protocol, 4_511),
                (FeeKind::Creator, 0),
                (FeeKind::Other, 1_456)
            ]
        );
        let cashback = leg.fees.iter().find(|f| f.kind == FeeKind::Other).unwrap();
        assert_eq!(cashback.recipient, Some(leg.trader));
        let accumulator = program::user_volume_accumulator(&leg.trader).unwrap();
        let credited: u64 = d
            .transfers()
            .iter()
            .filter(|t| t.by == Some(leg.at) && t.destination_owner == Some(accumulator))
            .map(|t| t.atoms)
            .sum();
        assert_eq!(credited, 1_456);
        let _ = tx;
    });
}

/// **A sale of a coin that pays cashback is paid less it**: the pool's
/// 1,259,900,937 lamports are the seller's 1,244,401,055, the protocol's
/// 11,719,423 and the 3,780,459 of cashback the program moves into the
/// account it keeps of the seller's volume, which the seller's own
/// account does not get.
#[test]
fn a_cashback_sale_is_paid_less_its_cashback() {
    decoded(&read(tx::CASHBACK_SALE), |d, tx| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        assert_eq!(leg.output.atoms, 1_244_401_055);
        assert_eq!(
            fees(d),
            [
                (FeeKind::Lp, 252_031),
                (FeeKind::Protocol, 11_719_423),
                (FeeKind::Creator, 0),
                (FeeKind::Other, 3_780_459)
            ]
        );
        let accumulator = program::user_volume_accumulator(&leg.trader).unwrap();
        let credited: u64 = d
            .transfers()
            .iter()
            .filter(|t| t.by == Some(leg.at) && t.destination_owner == Some(accumulator))
            .map(|t| t.atoms)
            .sum();
        assert_eq!(credited, 3_780_459);
        let _ = tx;
    });
}

/// **A `boost_buy_and_burn` is the buy of the buyback wallet that pays
/// it**, not of the crank that signs: 0.408245749 SOL out of its account
/// into the pool's quote vault for 858,746.587268 coins, which the program
/// burns out of the pool's base vault, so no account of the buyer is named
/// for them; the payment is the swap's side and no holder edge. Seen red
/// on the boost's leg left unwritten (the payment read as an edge).
#[test]
fn a_boost_buy_is_the_buyback_wallets() {
    decoded(&read(tx::BOOST), |d, tx| {
        let wallet = addr("YSz9829mTzrpB7noLmu8TAA8tmqAaiYtRohjYQtpt8n");
        let coin = addr("ChbVsh6prPJaLf1Gj3jgY74rg2NXryFwfkoijPwnSN15");
        let pool = addr("DxbCu5NoCMKfG19MHKK8TP67SeDpd1yRYKvrxYwYRkes");
        // The buyer's payment reached the pool's quote vault: a swap's
        // side, so no edge between two holders.
        let paid: u64 = d
            .transfers()
            .iter()
            .filter(|t| t.source_owner == Some(wallet) && t.destination_owner == Some(pool))
            .map(|t| t.atoms)
            .sum();
        assert_eq!(paid, 408_245_749, "the payment into the pool's vault");
        assert_eq!(d.holder_edges().count(), 0, "no holder edge");
        assert_eq!(
            legs(d),
            [(wallet, NATIVE_MINT, 408_245_749, coin, 858_746_587_268)]
        );
        let leg = &d.legs()[0];
        assert_eq!(leg.output.account, None);
        assert_ne!(tx.keys[0], wallet, "a crank signs");
        let burnt: u64 = d
            .transfers()
            .iter()
            .filter(|t| t.by == Some(leg.at) && matches!(t.kind, Move::Burn | Move::BurnChecked))
            .filter(|t| t.mint == Some(coin) && t.source_owner == leg.pool)
            .map(|t| t.atoms)
            .sum();
        assert_eq!(burnt, 858_746_587_268);
        let [t] = d.trades() else {
            panic!("one trade: {:?}", d.trades());
        };
        assert_eq!((t.wallet, t.direction), (wallet, Direction::Buy));
    });
}

/// **A pool's base may be SOL**: the leg says so, and the trade is the
/// buy of the token, SOL being the build's quote.
#[test]
fn a_pool_whose_base_is_sol_names_it_its_base() {
    decoded(&read(tx::SOL_BASE_SALE), |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        assert_eq!(
            (leg.base, leg.input.mint, leg.input.atoms),
            (Some(NATIVE_MINT), NATIVE_MINT, 793_275_778)
        );
        let [t] = d.trades() else {
            panic!("one trade: {:?}", d.trades());
        };
        assert_eq!(
            (t.direction, t.base.mint),
            (
                Direction::Buy,
                addr("2FwVPid4QZbfFoGrYczq2ZfH3P4QejcmWXy4wKYyPgKN")
            )
        );
    });
}

/// **A swap of the second family pays the protocol no recipient**: the
/// event names the System program, and the fee has none.
#[test]
fn a_second_family_swap_names_no_protocol_recipient() {
    for name in [tx::BUY_V2, tx::SELL_V2] {
        decoded(&read(name), |d, _| {
            let [leg] = d.legs() else {
                panic!("{name}: one leg: {:?}", d.legs());
            };
            let protocol = leg
                .fees
                .iter()
                .find(|f| f.kind == FeeKind::Protocol)
                .unwrap();
            assert_eq!(protocol.recipient, None, "{name}");
            assert!(protocol.atoms > 0, "{name}");
        });
    }
    decoded(&read(tx::FIRST_FAMILY_USDC_BUY), |d, _| {
        let protocol = d.legs()[0]
            .fees
            .iter()
            .find(|f| f.kind == FeeKind::Protocol)
            .copied()
            .unwrap();
        assert_eq!(
            (protocol.atoms, protocol.recipient),
            (
                4_654,
                Some(addr("JCRGumoE9Qi5BBgULTgdgTLjSgkCMSbF62ZZfGs84JeU"))
            )
        );
    });
}

/// **Liquidity**: a pool a migration creates, its creator the coin's pool
/// authority (worked out here from the coin), what it put in of each mint
/// and the shares it was given; a deposit and a withdrawal, each mint as
/// the token program moved it between the owner's account and the pool's
/// vault, and the shares minted and burnt.
#[test]
fn liquidity_is_what_moved_between_the_owner_and_the_pool() {
    decoded(&read(tx::CREATE_POOL), |d, _| {
        let [l] = d.liquidities() else {
            panic!("one liquidity: {:?}", d.liquidities());
        };
        let base = addr("DGqtqakNu7akikk4hAAKWCdrwDh91PfxNFiapr62pump");
        assert_eq!((l.change, l.program), (Change::Open, PROGRAM));
        assert_eq!(Some(l.owner), program::pool_authority(&base));
        let sides: Vec<_> = l
            .sides
            .iter()
            .map(|s| s.map(|s| (s.mint, s.atoms, s.decimals)))
            .collect();
        assert_eq!(
            sides,
            [
                Some((base, 206_900_000_000_000, Some(6))),
                Some((NATIVE_MINT, 84_990_359_056, Some(9)))
            ]
        );
        assert_eq!(l.lp.map(|s| s.atoms), Some(4_193_388_282_504));
    });
    for (name, change) in [(tx::DEPOSIT, Change::Add), (tx::WITHDRAW, Change::Remove)] {
        decoded(&read(name), |d, tx| {
            let [l] = d.liquidities() else {
                panic!("{name}: one liquidity: {:?}", d.liquidities());
            };
            assert_eq!(l.change, change, "{name}");
            let add = change == Change::Add;
            for side in l.sides.iter().flatten() {
                let account = side.account.expect("the owner's account");
                assert_eq!(
                    moved(d, tx, l.at, &side.mint, &account, add),
                    side.atoms,
                    "{name}"
                );
            }
            let lp = l.lp.expect("the shares");
            let shares: u64 = d
                .transfers()
                .iter()
                .filter(|t| t.by == Some(l.at) && t.mint == Some(lp.mint))
                .filter(|t| {
                    matches!(
                        t.kind,
                        Move::MintTo | Move::MintToChecked | Move::Burn | Move::BurnChecked
                    )
                })
                .map(|t| t.atoms)
                .sum();
            assert_eq!(shares, lp.atoms, "{name}: the shares");
        });
    }
}

/// `buf` with the `i`-th account of the first call of PumpSwap's program
/// that is no event made the key at `key`.
fn with_account(buf: &TxBuf, i: usize, key: u8) -> TxBuf {
    let mut b = buf.clone();
    let program = b.keys.iter().position(|k| *k == PROGRAM).unwrap() as u8;
    let call = b
        .calls
        .iter_mut()
        .find(|c| c.program == program && Layout::of(&c.data).is_some())
        .unwrap();
    call.accounts[i] = key;
    b
}

/// The key of the System program in `buf`, which no event names as a
/// pool, a trader or a mint.
fn system(buf: &TxBuf) -> u8 {
    buf.keys
        .iter()
        .position(|k| *k == dad_decode::walk::SYSTEM_PROGRAM)
        .unwrap() as u8
}

/// **An event is held to the instruction it was logged under**: where the
/// instruction names another pool or trader than its event, the call is
/// `Layout` and nothing of it is kept; so is an event under an instruction
/// of no layout here, and one cut short. Seen red on each check taken
/// away.
#[test]
fn every_event_is_held_to_its_instruction() {
    let cases: Vec<(&str, TxBuf)> = {
        let swap = read(tx::BUY_V2);
        let hops = read(tx::HOPS_TWO_POOLS_SALE);
        let boost = read(tx::BOOST);
        let deposit = read(tx::DEPOSIT);
        let create = read(tx::CREATE_POOL);
        let mut unknown = swap.clone();
        let program = unknown.keys.iter().position(|k| *k == PROGRAM).unwrap() as u8;
        let call = unknown
            .calls
            .iter_mut()
            .find(|c| c.program == program && c.inner.is_none())
            .unwrap();
        call.data[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        let mut cut = swap.clone();
        let event = cut
            .calls
            .iter_mut()
            .find(|c| c.program == program && c.data.get(8..16) == Some(&discriminator::BUY_EVENT))
            .unwrap();
        event.data.truncate(16 + 303);
        // The route's second pool event naming its first pool.
        let mut back = hops.clone();
        let first_pool = addr("98RNYRdzA5k9amGaM9W8pDpSfECV1C1tRrhxaqfRJbXy");
        let route = back.keys.iter().position(|k| *k == PROGRAM).unwrap() as u8;
        let second = back
            .calls
            .iter_mut()
            .filter(|c| {
                c.program == route
                    && matches!(
                        c.data.get(8..16),
                        Some(d) if d == discriminator::BUY_EVENT || d == discriminator::SELL_EVENT
                    )
            })
            .nth(1)
            .unwrap();
        second.data[16 + 112..16 + 144].copy_from_slice(first_pool.as_ref());
        vec![
            ("a swap's pool", with_account(&swap, 0, system(&swap))),
            ("a swap's trader", with_account(&swap, 1, system(&swap))),
            ("a hop's trader", with_account(&hops, 0, system(&hops))),
            ("a hop's pool", with_account(&hops, 18, system(&hops))),
            ("a hop's event naming an earlier hop's pool", back),
            ("a boost's buyer", with_account(&boost, 7, system(&boost))),
            ("a boost's pool", with_account(&boost, 0, system(&boost))),
            (
                "a deposit's pool",
                with_account(&deposit, 0, system(&deposit)),
            ),
            (
                "a deposit's owner",
                with_account(&deposit, 2, system(&deposit)),
            ),
            ("a create's pool", with_account(&create, 0, system(&create))),
            ("a create's base", with_account(&create, 3, system(&create))),
            ("an instruction of no layout", unknown),
            ("an event cut short", cut),
        ]
    };
    for (what, buf) in &cases {
        decoded(buf, |d, _| {
            assert!(
                d.undecoded()
                    .iter()
                    .any(|(_, why)| *why == Undecoded::Layout),
                "{what}: {:?}",
                d.undecoded()
            );
            assert!(
                d.legs().iter().all(|l| l.program != PROGRAM)
                    && d.liquidities().iter().all(|l| l.program != PROGRAM),
                "{what}: nothing kept"
            );
        });
    }
}

/// **What an event the decoder reads says beyond the records**, read
/// again from the call the record names: a buy's event under a route, the
/// pool's vaults before it and the buyback's share of the protocol fee.
#[test]
fn an_event_reads_again_from_its_call() {
    decoded(&read(tx::HOPS_TWO_POOLS_SALE), |d, tx| {
        let cx = d.cx(tx).expect("read");
        let leg = &d.legs()[1];
        let call = call_of(d, leg.at);
        let e = cx
            .events(call)
            .find_map(|(at, data)| match Event::read(data) {
                Some(Ok(Event::Swap(e))) if at == leg.at => Some(e),
                _ => None,
            })
            .expect("the hop's event");
        assert_eq!((e.is_buy, e.pool), (false, leg.pool.unwrap()));
        assert_eq!(
            e.quote_with_lp_fee - e.protocol_fee - e.creator_fee() - e.cashback(),
            leg.output.atoms
        );
        assert_eq!(e.user_quote_amount, leg.output.atoms);
    });
}

/// The swap event logged under `call`'s calls of `buf`, the first one.
fn first_swap_event(d: &Decoded, tx: &dad_decode::Tx<'_>) -> dad_venue_pumpswap::decode::SwapEvent {
    let cx = d.cx(tx).expect("read");
    let leg = &d.legs()[0];
    cx.events(call_of(d, leg.at))
        .find_map(|(_, data)| match Event::read(data) {
            Some(Ok(Event::Swap(e))) => Some(e),
            _ => None,
        })
        .expect("a swap event")
}

/// **A swap event's tail is read as far as the event goes**, field by
/// field past a buy's instruction name, whatever its length: the pool's
/// signed virtual reserve where the event has it, none from the first
/// field it ends before (the program's events from before the reserve end
/// at the buyback's share). Seen red on a buy's name read as four bytes.
#[test]
fn a_swaps_tail_is_read_as_far_as_its_event_goes() {
    for (name, ix_name, buyback, virtual_quote, creator_fees) in [
        (
            tx::HOPS_FIRST_BUILD,
            Some("multi_hop_swap"),
            Some(18_370),
            Some(583_150_126),
            None,
        ),
        (
            tx::FIRST_FAMILY_USDC_BUY,
            Some("buy_exact_quote_in"),
            Some(2_327),
            None,
            None,
        ),
        (
            tx::CASHBACK_SALE,
            None,
            Some(5_859_711),
            Some(17_584_505_909),
            None,
        ),
        (
            tx::SOL_BASE_SALE,
            None,
            Some(39_286_485),
            Some(-317_320),
            Some(0),
        ),
    ] {
        decoded(&read(name), |d, tx| {
            let e = first_swap_event(d, tx);
            let t = e.tail.expect("a tail");
            let cx = d.cx(tx).unwrap();
            let call = call_of(d, d.legs()[0].at);
            let text = t.ix_name.map(|(start, end)| {
                let (_, data) = cx
                    .events(call)
                    .find(|(_, data)| matches!(Event::read(data), Some(Ok(Event::Swap(_)))))
                    .unwrap();
                std::str::from_utf8(&data[8 + start as usize..8 + end as usize]).unwrap()
            });
            assert_eq!(
                (
                    text,
                    t.buyback_fee,
                    t.virtual_quote_reserves,
                    t.creator_fees_held
                ),
                (ix_name, buyback, virtual_quote, creator_fees),
                "{name}"
            );
        });
    }
}

/// **A hop's mints are those its route names**, never read off the
/// accounts its event names: the coin between two hops never reaches an
/// account of the trader. The first build's one hop with its event's
/// account of the base blanked reads the same leg, with no account. Seen
/// red on the base mint read off the event's account's balance.
#[test]
fn a_hops_mints_are_its_routes() {
    let buf = read(tx::HOPS_FIRST_BUILD);
    let mut blanked = buf.clone();
    let event = blanked
        .calls
        .iter_mut()
        .find(|c| c.data.get(8..16) == Some(&discriminator::BUY_EVENT))
        .expect("the hop's event");
    event.data[16 + 176..16 + 208].fill(0);
    let mut before = Vec::new();
    decoded(&buf, |d, _| before = legs(d));
    decoded(&blanked, |d, _| {
        assert_eq!(legs(d), before);
        assert_eq!(d.legs()[0].output.account, None);
    });
}

/// **The swaps the module states are the calls its decoder reads as
/// trades**: on every recorded transaction that succeeded, each call of
/// the venue's program the decoder reads a leg of, at the call or at an
/// event it logged below it (a route's hops), starts as one of the swaps
/// the module states (`Venue::swaps`, what the self-check counts as a
/// trade), and each other call of the program (a launch, a change of
/// liquidity, a claim, an event the program logs to itself) as none.
#[test]
fn the_swaps_the_module_states_are_the_calls_its_decoder_reads_as_trades() {
    let program = MODULE.info().program;
    let swaps = MODULE.swaps();
    let (mut traded, mut other) = (0, 0);
    for name in every_file() {
        decoded(&read(&name), |d, tx| {
            if !tx.ok {
                return;
            }
            let calls = tx.calls;
            let ours = |c: &dad_decode::Call<'_>| tx.key(c.program) == Some(&program);
            let stated = |c: &dad_decode::Call<'_>| swaps.iter().any(|s| c.data.starts_with(s));
            let leg = |c: &dad_decode::Call<'_>| d.legs().iter().any(|l| l.at == c.at());
            // The calls made under the one at `i`: those after it, of its
            // top-level instruction, that ran deeper.
            let below = |i: usize| {
                let (outer, height) = (calls[i].outer, calls[i].height.unwrap_or(1));
                calls[i + 1..]
                    .iter()
                    .take_while(move |c| c.outer == outer && c.height.unwrap_or(1) > height)
            };
            for (i, call) in calls.iter().enumerate() {
                if !ours(call) {
                    continue;
                }
                let first = &call.data[..call.data.len().min(8)];
                if stated(call) {
                    let read = leg(call) || below(i).any(|c| ours(c) && leg(c));
                    assert!(
                        read,
                        "{name}: a swap with no leg at {:?}, {first:02x?}",
                        call.at()
                    );
                    traded += 1;
                    continue;
                }
                // A leg at a call no swap made is an event of a route
                // whose swap the module states, logged below it.
                let of_route = (0..i).any(|k| {
                    ours(&calls[k]) && stated(&calls[k]) && below(k).any(|c| c.at() == call.at())
                });
                assert!(
                    !leg(call) || of_route,
                    "{name}: a leg at {:?}, {first:02x?}, which no stated swap made",
                    call.at()
                );
                if !leg(call) {
                    other += 1;
                }
            }
        });
    }
    assert!(traded > 0 && other > 0, "{traded} swaps, {other} others");
}
