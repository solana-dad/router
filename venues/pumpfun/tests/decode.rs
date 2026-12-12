//! **What the decoder reads of Pump.fun's calls**, on transactions
//! mainnet ran (`tests/data/tx/`, each a `TxBuf` file named by its hash;
//! see the folder's README), and on those transactions changed byte by
//! byte where a proof needs bytes the chain never wrote.

use std::path::Path;

use dad_decode::walk::NATIVE_MINT;
use dad_decode::{
    Address, CallAt, Decode, Decoded, Decoders, Direction, FeeKind, Kind, Launch, Part, Scratch,
    TxBuf, Undecoded,
};
use dad_venue::Venue;
use dad_venue_pumpfun::decode::{discriminator, CreateEvent, Event, Layout, TradeEvent, DECODER};
use dad_venue_pumpfun::program::{self, instruction, PROGRAM};
use dad_venue_pumpfun::MODULE;

/// The files of the transactions read here: what each is.
mod tx {
    /// A `buy_exact_sol_in` of the first layout on a Token-2022 coin.
    pub const FIRST_LAYOUT_BUY: &str =
        "ee44f2270844931d89386386eac919a02a3ab0b9a58925ee07489b6ff19da86d";
    /// A `buy_v3` on a curve quoted in SOL.
    pub const V3_BUY: &str = "c40509a68199d1f03a168a59dca46fbb136d2f0ecf21e3517ce598187a097873";
    /// The Mayhem program's agent buys and sells a Mayhem coin, a crank
    /// signing; the agent's sale under a thousandth of a SOL.
    pub const AGENT_BUY: &str = "7e0edd75a2baba06a090a4839c81a8b4bc54f2cd77758c6aa018145e5597c09f";
    pub const AGENT_SALE: &str = "c431f338cf8520a6f77c951fd81f4a5078044504918ffd1eacd8bccbb890b3dc";
    pub const AGENT_SMALL_SALE: &str =
        "508fb7b38e75ef742c47d855d26590767bf0b1b228e89d7fd38f1b993f9a8932";
    /// A Mayhem coin's create and its creator's buy; a user's first buy
    /// beside a create of a Mayhem coin.
    pub const MAYHEM_CREATE: &str =
        "a96348c5412f1676e0ba1f1bb9498f461e4460e5717d713d90a64d6e2722946f";
    pub const MAYHEM_USER_BUY: &str =
        "e46e7e86609a6a45bbb7ce327f86fa22b4542a719aa35ff32914bdf970b750ce";
    /// A `create_v2` on SOL with the creator's buy; one quoted in a token;
    /// a create its creator and two co-signers buy in.
    pub const CREATE: &str = "df066732e0d890da07e74098bd727c94256ecb1f7f7c72a3ec51e885779d2882";
    pub const CREATE_TOKEN_QUOTED: &str =
        "0de4657f3c91b5c5cd95f072d1c266f1603d7fcd86c276ff1b5ed671a733e2a1";
    pub const BUNDLED_CREATE: &str =
        "5c6ce91113736faa9500148664984535178b08d791ad4797644131567bb41982";
    /// A buy that empties a curve quoted in SOL, its part past the curve
    /// filled at the pool's price; its curve's migration.
    pub const SYNTHETIC_MIGRATION: &str =
        "50919c1001049b9717345aa5e17468de670cc1dfc7c922d4999f8a7e18a774ef";
    pub const MIGRATE_AFTER_SYNTHETIC: &str =
        "b81f5f4b5521e317456540249904748aebe5b27538912a0b6e7b9e475609a7ca";
    /// A buy that completes a curve quoted in a token.
    pub const COMPLETE_TOKEN_QUOTED: &str =
        "47a12d823dc4c7fc66775181ff6e9aca3f1b8c1addd1497d1415899e7e9bbdbe";
    /// `migrate_v2` of a curve quoted in SOL, and of one quoted in a token.
    pub const MIGRATE_SOL: &str =
        "edffb649ad621ce28cff45efee5f368e38d742b3452e5e778acb3eaaf62aefea";
    pub const MIGRATE_TOKEN_QUOTED: &str =
        "8560c7fe3ffdd40bf56eec17483f54c4a37663c478f2f62d13a60c5d8c0bbee8";
    /// A buy of a coin that pays cashback.
    pub const CASHBACK_BUY: &str =
        "f7d3d1de5e46abb494f51247aeb3f366b9f5ca51669e1510a61fd3071d69c92d";
    /// A sale on a curve quoted in a token, the token routed on.
    pub const TOKEN_CURVE_SALE: &str =
        "b91b0bd106f045ee972528295ad80e9f9fa32cf2c97ad06653fc2ce91beb3c81";
    /// A buy of the third family on a curve quoted in a token.
    pub const TOKEN_CURVE_BUY: &str =
        "ab171e70ba5c3fa4bd176307322c74e82738e26fb864d510a1e9cdbd98ed923e";
    /// Two wallets buying one curve in one transaction, by the same amount.
    pub const TWO_BUYERS_SAME_AMOUNT: &str =
        "478739e971fc91aa678ef8bbf12590a221fd01610a7637bcf490a73bc64d33a5";
    /// A sale after the program's upgrade that appended a field.
    pub const SALE_AFTER_UPGRADE: &str =
        "0b3d01183a6eadab0afc931ec4dc03a964e2e22a6674ab43b703426cb26be8a3";
    /// A create whose transaction failed.
    pub const FAILED_CREATE: &str =
        "7d31509633bbf76bd15331d1c2990041b00811207a4a5ec538e35d15ed647061";
}

/// The Mayhem program's agent: the wallet its trades are.
const AGENT: &str = "BwWK17cbHxwWBKZkUYvzxLcNQ1YVyaFezduWbtm2de6s";
const MAYHEM: Address = Address::from_str_const("MAyhSmzXzV1pTf7LsNkrNwkWKTo4ougAJ1PPg47MD4e");

fn addr(s: &str) -> Address {
    s.parse().expect("an address")
}

fn read(name: &str) -> TxBuf {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/tx");
    let bytes = std::fs::read(dir.join(format!("{name}.dadtx"))).expect("a recorded transaction");
    TxBuf::named(name, &bytes).expect("a file named by its hash")
}

fn decoders() -> Decoders {
    Decoders::new([&DECODER as &dyn Decode]).expect("a registry")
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
    assert_eq!(identity.kind, Kind::Launch);
    assert!(DECODER.needs().is_empty());
}

fn sighash(namespace: &str, name: &str) -> [u8; 8] {
    let digest = dad_wire::pda::sha256v(&[namespace.as_bytes(), b":", name.as_bytes()]);
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest[..8]);
    out
}

/// **Every discriminator the decoder reads is the hash of its name**, but
/// the migration's event's, whose name holds the identifier of the
/// module its pool is opened in: that one is the one the recorded
/// migrations logged (`a_complete_and_a_migration_name_the_curves_quote`).
#[test]
fn the_discriminators_are_the_hashes_of_their_names() {
    for (bytes, name) in [
        (discriminator::BUY, "buy"),
        (discriminator::BUY_EXACT_SOL_IN, "buy_exact_sol_in"),
        (discriminator::SELL, "sell"),
        (discriminator::MULTI_HOP_CURVE_SWAP, "multi_hop_curve_swap"),
        (discriminator::CREATE, "create"),
        (discriminator::CREATE_V2, "create_v2"),
        (discriminator::MIGRATE, "migrate"),
        (discriminator::MIGRATE_V2, "migrate_v2"),
    ] {
        assert_eq!(bytes, sighash("global", name), "{name}");
    }
    for (bytes, name) in [
        (discriminator::TRADE_EVENT, "TradeEvent"),
        (discriminator::CREATE_EVENT, "CreateEvent"),
        (discriminator::COMPLETE_EVENT, "CompleteEvent"),
        (
            discriminator::POST_COMPLETE_BUY_EVENT,
            "PostCompleteBuyEvent",
        ),
    ] {
        assert_eq!(bytes, sighash("event", name), "{name}");
    }
    for (data, layout) in [
        (discriminator::BUY, Layout::First),
        (discriminator::BUY_EXACT_SOL_IN, Layout::First),
        (discriminator::SELL, Layout::First),
        (instruction::BUY_V2, Layout::V2),
        (instruction::BUY_EXACT_QUOTE_IN_V2, Layout::V2),
        (instruction::SELL_V2, Layout::V2),
        (instruction::BUY_V3, Layout::V3),
        (instruction::BUY_EXACT_QUOTE_IN_V3, Layout::V3),
        (instruction::SELL_V3, Layout::V3),
        (discriminator::MULTI_HOP_CURVE_SWAP, Layout::Hops),
    ] {
        assert_eq!(Layout::of(&data), Some(layout));
    }
    assert_eq!(Layout::of(&discriminator::CREATE_V2), None);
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

/// **Each leg's coin is what the token program moved between its curve and
/// another account under its call**, and its curve is the one the mint
/// derives (worked out here, never by the decoder): on every recorded
/// transaction, every call's legs together moved what the transfers of
/// the coin out of the curve (a buy) or into it (a sale) say. Seen red on
/// a decoder that reads the coin one atom over.
#[test]
fn each_legs_coin_is_what_moved_out_of_or_into_its_curve() {
    let mut checked = 0;
    for name in every_file() {
        decoded(&read(&name), |d, _| {
            assert_eq!(d.undecoded(), [], "{name}: every call read");
            let mut calls: Vec<CallAt> = d.legs().iter().map(|l| l.at).collect();
            calls.dedup();
            for call in calls {
                let of_call: Vec<_> = d.legs().iter().filter(|l| l.at == call).collect();
                let curve = of_call[0].pool.expect("a curve the instruction names");
                let coin = of_call[0].base.expect("the coin the curve prices");
                assert_eq!(program::bonding_curve(&coin), Some(curve), "{name}");
                let buy = of_call[0].output.mint == coin;
                let legs: u64 = of_call
                    .iter()
                    .map(|l| if buy { l.output.atoms } else { l.input.atoms })
                    .sum();
                let moved: u64 = d
                    .transfers()
                    .iter()
                    .filter(|t| t.by == Some(call) && t.mint == Some(coin))
                    .filter(|t| {
                        if buy {
                            t.source_owner == Some(curve)
                        } else {
                            t.destination_owner == Some(curve)
                        }
                    })
                    .map(|t| t.atoms)
                    .sum();
                assert_eq!(legs, moved, "{name}: {call:?}");
                checked += 1;
            }
        });
    }
    assert_eq!(checked, 42, "calls checked");
}

/// **A trade of the first layout**: SOL into the curve, the fees on top,
/// as the program's event says them; the curve at its fourth account.
#[test]
fn a_first_layout_buy_pays_its_fees_on_top() {
    decoded(&read(tx::FIRST_LAYOUT_BUY), |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        assert_eq!(
            (leg.input.mint, leg.input.atoms, leg.output.atoms),
            (NATIVE_MINT, 10_000, 350_892_339)
        );
        let fees: Vec<(FeeKind, u64)> = leg.fees.iter().map(|f| (f.kind, f.atoms)).collect();
        assert_eq!(fees, [(FeeKind::Protocol, 94), (FeeKind::Creator, 30)]);
        assert_eq!(
            leg.pool,
            Some(addr("BNG6XqBAP2SYamPqYhzWXrND76esUMRXNFubX29jQamZ"))
        );
        assert_eq!(
            leg.reserves_after,
            Some([98_313_969, 789_595_123_023_299]),
            "the curve's real reserves after, quote then coin"
        );
    });
}

/// **A `buy_v3` books what its buyer paid**, the curve at its sixth
/// account, and the curve's reserves after, virtual and real.
#[test]
fn a_v3_buy_books_what_its_buyer_paid() {
    decoded(&read(tx::V3_BUY), |d, _| {
        assert_eq!(
            legs(d),
            [(
                addr("DxgBpb6JdL3j69YrrLHQhryXygX8rBF1eJtYp7dcFvx2"),
                NATIVE_MINT,
                133_236_094,
                addr("JBLocKXWgPujPHAxr3Qt3ngrMdc8sxZFynRYNsGrpump"),
                807_435_984_682
            )]
        );
        let [Launch::Trade(t)] = d.launches() else {
            panic!("{:?}", d.launches());
        };
        let r = t.reserves.expect("the curve's reserves");
        assert_eq!(
            (r.virtual_base, r.virtual_quote, r.real_base, r.real_quote),
            (
                444_024_158_213_344,
                72_496_056_022,
                Some(164_124_158_213_344),
                Some(42_496_056_022)
            )
        );
    });
}

/// **The Mayhem agent's trades are the agent's**, not the crank's that
/// signs: its buy, its sale, its sale under a thousandth of a SOL; the
/// Mayhem program the route. A user's buy beside a Mayhem create is the
/// user's, and the supply the agent is given at the create no trade.
#[test]
fn the_mayhem_agents_trades_are_the_agents() {
    for (name, direction, coin, sol) in [
        (tx::AGENT_BUY, Direction::Buy, 825_918_123_618, 23_260_567),
        (
            tx::AGENT_SALE,
            Direction::Sell,
            4_383_103_023_973,
            78_355_443,
        ),
        (
            tx::AGENT_SMALL_SALE,
            Direction::Sell,
            9_351_572_617_695,
            971_978,
        ),
    ] {
        decoded(&read(name), |d, _| {
            let [t] = d.trades() else {
                panic!("{name}: one trade, read {:?}", d.trades());
            };
            assert_eq!(
                (t.wallet, t.direction, t.base.atoms, t.quote.atoms, t.route),
                (addr(AGENT), direction, coin, sol, Some(MAYHEM)),
                "{name}"
            );
        });
    }
    for (name, buyer) in [
        (
            tx::MAYHEM_CREATE,
            "DpnHfEwVeH7ByPqieojtUQxrcUTmUxwXet6HBvXEmyhg",
        ),
        (
            tx::MAYHEM_USER_BUY,
            "4h4Qzu3t1rnDU28Rcekz46ym6byLdjj2ysqz24b8U931",
        ),
    ] {
        decoded(&read(name), |d, _| {
            let [t] = d.trades() else {
                panic!("{name}: one trade, read {:?}", d.trades());
            };
            assert_eq!((t.wallet, t.direction), (addr(buyer), Direction::Buy));
        });
    }
}

/// The create's event, read again from the call the record names.
fn create_event(d: &Decoded, tx: &dad_decode::Tx<'_>, at: CallAt) -> CreateEvent {
    let cx = d.cx(tx).expect("read");
    cx.events(at)
        .find_map(|(_, data)| match Event::read(data) {
            Some(Ok(Event::Create(e))) => Some(e),
            _ => None,
        })
        .expect("a create event")
}

/// **A create**: the coin, its curve and creator, its texts, the decimals
/// its mint was made with, the billion it minted, the curve as it opens
/// (30 SOL over 1,073,000,000 tokens); on a curve quoted in a token, that
/// token. A Mayhem create says so in its event.
#[test]
fn a_create_says_its_coin_curve_and_opening() {
    for (name, quote, virtual_quote, mayhem, text) in [
        (tx::CREATE, NATIVE_MINT, 30_000_000_000, false, "DODGE"),
        (
            tx::CREATE_TOKEN_QUOTED,
            addr("pumpCmXqMfrsAkQ5r49WcJnRayYRqmXz6ae8H7H9Dfn"),
            728_851_375_205,
            false,
            "The Pumpfun Cult",
        ),
        (tx::MAYHEM_CREATE, NATIVE_MINT, 30_000_000_000, true, "Fomo"),
    ] {
        decoded(&read(name), |d, tx| {
            let c = d
                .launches()
                .iter()
                .find_map(|l| match l {
                    Launch::Create(c) => Some(c),
                    _ => None,
                })
                .expect("a create");
            assert_eq!(c.program, PROGRAM);
            assert_eq!(program::bonding_curve(&c.mint), c.curve, "{name}");
            assert_eq!(
                (c.quote, c.decimals, c.supply),
                (Some(quote), Some(6), Some(1_000_000_000_000_000)),
                "{name}"
            );
            let r = c.reserves.expect("the curve as it opens");
            assert_eq!(
                (r.virtual_base, r.virtual_quote),
                (1_073_000_000_000_000, virtual_quote),
                "{name}"
            );
            let texts: Vec<&str> = [c.name, c.symbol, c.uri]
                .into_iter()
                .map(|s| d.text(tx, s.expect("a text")).expect("text that reads"))
                .collect();
            assert!(texts.iter().any(|t| t.contains(text)), "{name}: {texts:?}");
            let e = create_event(d, tx, c.at);
            assert_eq!(e.is_mayhem_mode, Some(mayhem), "{name}");
            assert_eq!(Some(e.creator.unwrap_or(e.user)), c.creator, "{name}");
        });
    }
}

/// **A bundled create**: the create, then the creator's buy and two
/// co-signers', each its own leg and its own trade.
#[test]
fn a_bundled_creates_buys_are_each_buyers() {
    decoded(&read(tx::BUNDLED_CREATE), |d, _| {
        let creator = addr("BjwL82HZMNv5nqEZ65gL34gBKT8n1q2veYjcct7Ag88Z");
        let traders: Vec<Address> = d.legs().iter().map(|l| l.trader).collect();
        assert_eq!(traders.len(), 3);
        assert_eq!(traders[0], creator);
        let paid: Vec<u64> = d.legs().iter().map(|l| l.input.atoms).collect();
        assert_eq!(paid, [1_100_000_000, 111_286_150, 111_285_586]);
        assert_eq!(d.trades().len(), 3);
        assert!(d.trades().iter().all(|t| t.part == Part::Whole));
    });
}

/// **A buy that empties its curve is two legs of its buyer**: the curve's
/// part, at the curve's price, with the curve's reserves after (no coin
/// left); and the part past it, at the pool's price, with none; then the
/// curve complete, quoted in SOL.
#[test]
fn a_synthetic_migration_is_a_second_leg_of_its_buyer() {
    decoded(&read(tx::SYNTHETIC_MIGRATION), |d, _| {
        let buyer = addr("8tRP3P9fLuQxwodJeDtuB5jVKpRsHEPz7W6o3nUnwitp");
        let l = d.legs();
        assert_eq!(l.len(), 2);
        assert_eq!(
            legs(d).iter().map(|x| (x.0, x.2, x.4)).collect::<Vec<_>>(),
            [
                (buyer, 2_337_646_051, 5_734_240_575_806),
                (buyer, 195_930_552, 470_013_405_798)
            ]
        );
        assert_eq!(l[0].reserves_after, Some([85_005_359_541, 0]));
        assert_eq!(l[1].reserves_after, None);
        assert!(d.launches().iter().any(|x| matches!(
            x,
            Launch::Complete(c) if c.quote == Some(NATIVE_MINT) && c.mint == l[0].output.mint
        )));
        // One trade: the buyer's whole purchase.
        let [t] = d.trades() else {
            panic!("{:?}", d.trades());
        };
        assert_eq!(
            (t.wallet, t.base.atoms, t.quote.atoms),
            (buyer, 6_204_253_981_604, 2_533_576_603)
        );
    });
}

/// **A complete and a migration name the mint the curve was priced in**,
/// SOL or a token, the pool and the program of the pool, and what the
/// migration deposited.
#[test]
fn a_complete_and_a_migration_name_the_curves_quote() {
    decoded(&read(tx::COMPLETE_TOKEN_QUOTED), |d, _| {
        let c = d
            .launches()
            .iter()
            .find_map(|l| match l {
                Launch::Complete(c) => Some(c),
                _ => None,
            })
            .expect("a complete");
        assert_eq!(
            c.quote,
            Some(addr("A7bdiYdS5GjqGFtxf17ppRHtDKPkkRqbKtR27dxvQXaS"))
        );
    });
    for (name, quote, base, quote_atoms) in [
        (
            tx::MIGRATE_SOL,
            NATIVE_MINT,
            206_900_000_000_000,
            84_990_359_056,
        ),
        (
            tx::MIGRATE_TOKEN_QUOTED,
            addr("Xsv9hRk1z5ystj9MhnA7Lq4vjSsLwzL2nxrwmwtD3re"),
            206_900_000_000_000,
            3_179_708_800,
        ),
        (
            tx::MIGRATE_AFTER_SYNTHETIC,
            NATIVE_MINT,
            206_429_986_594_202,
            85_183_871_196,
        ),
    ] {
        decoded(&read(name), |d, tx| {
            let [Launch::Migrate(m)] = d.launches() else {
                panic!("{name}: {:?}", d.launches());
            };
            assert_eq!(
                (m.quote, m.base_atoms, m.quote_atoms),
                (Some(quote), Some(base), Some(quote_atoms)),
                "{name}"
            );
            // The pool's program: one the migration called, no program of
            // the chain's own and not the curve's.
            let to = m.to.expect("the pool's program");
            assert!(
                to != PROGRAM && !dad_decode::walk::LEAVES.contains(&to),
                "{name}"
            );
            assert!(
                tx.calls.iter().any(|c| c.outer == m.at.outer
                    && c.inner.is_some()
                    && tx.key(c.program) == Some(&to)),
                "{name}"
            );
            assert!(m.pool.is_some() && m.curve.is_some(), "{name}");
            assert!(d.legs().is_empty(), "{name}: a migration is no trade");
        });
    }
}

/// **A buy of a coin that pays cashback pays the cashback too**: the
/// program credits it to the buyer's own account of its volume, and the
/// buyer's lamports paid it, a fee of its own beside the protocol's (the
/// creator's share is the cashback on such a coin). The buyer paid 1 SOL,
/// as the transfers under its call say: held to them, not only to the
/// event's numbers.
#[test]
fn a_cashback_buy_pays_its_cashback() {
    decoded(&read(tx::CASHBACK_BUY), |d, tx| {
        let [leg] = d.legs() else {
            panic!("{:?}", d.legs());
        };
        assert_eq!(leg.input.atoms, 1_000_000_000);
        let fees: Vec<(FeeKind, u64)> = leg.fees.iter().map(|f| (f.kind, f.atoms)).collect();
        assert_eq!(
            fees,
            [
                (FeeKind::Protocol, 9_382_717),
                (FeeKind::Creator, 0),
                (FeeKind::Other, 2_962_963)
            ]
        );
        assert_eq!(
            leg.fees.iter().nth(2).and_then(|f| f.recipient),
            Some(leg.trader)
        );
        // What the transaction moved under the buy's call, out of the
        // buyer's lamports: the curve's part, the protocol's two shares
        // and the cashback, into the account the instruction names for the
        // buyer's volume (its twenty-first): the leg's input, whole.
        let call = tx
            .calls
            .iter()
            .find(|c| c.at() == leg.at)
            .expect("its call");
        let volume = tx.key(call.accounts[20]).copied();
        let moved: Vec<(u64, Option<Address>)> = d
            .transfers()
            .iter()
            .filter(|t| t.by == Some(leg.at) && t.source_owner == Some(leg.trader))
            .map(|t| (t.atoms, t.destination.and_then(|k| tx.key(k)).copied()))
            .collect();
        assert_eq!(
            moved.iter().map(|(a, _)| a).collect::<Vec<_>>(),
            [&2_962_963, &987_654_320, &4_691_359, &4_691_358]
        );
        assert_eq!(
            moved[0].1, volume,
            "the cashback, into the buyer's volume account"
        );
        assert_eq!(moved[1].1, leg.pool, "the curve's part");
        assert_eq!(moved.iter().map(|(a, _)| a).sum::<u64>(), leg.input.atoms);
    });
}

/// **On a curve quoted in a token the event's amounts are the quote's**:
/// the fixed SOL fields are zero, and the quote, its amount, the fees in
/// it and the curve's reserves of it are in what the program appended.
/// The coin is a buy of the curve's base, not the sale of its quote.
#[test]
fn a_token_curve_trades_in_its_quote() {
    decoded(&read(tx::TOKEN_CURVE_BUY), |d, _| {
        let quote = addr("TTWofwAge91oFhZs7kpQdyrVRkmevgM88xijGvQFbKo");
        let [leg] = d.legs() else {
            panic!("{:?}", d.legs());
        };
        assert_eq!((leg.input.mint, leg.input.atoms), (quote, 384_252));
        assert_eq!(leg.output.atoms, 9_967_575_107_699);
        let fees: Vec<(FeeKind, u64)> = leg.fees.iter().map(|f| (f.kind, f.atoms)).collect();
        assert_eq!(
            fees,
            [(FeeKind::Protocol, 3_581), (FeeKind::Creator, 3_770)]
        );
        assert!(leg.fees.iter().all(|f| f.mint == quote));
        assert_eq!(leg.reserves_after, Some([9_699_647, 385_665_315_987_005]));
        assert_eq!(leg.base, Some(leg.output.mint));
    });
}

/// **Two wallets buying one curve by the same amount** are two legs, each
/// of its own call and its own buyer.
#[test]
fn two_buys_of_one_curve_are_each_of_its_call() {
    decoded(&read(tx::TWO_BUYERS_SAME_AMOUNT), |d, _| {
        let l = d.legs();
        assert_eq!(l.len(), 2);
        assert_ne!(l[0].at, l[1].at);
        assert_ne!(l[0].trader, l[1].trader);
        assert_eq!(l[0].output.atoms, l[1].output.atoms);
        assert_eq!(d.trades().len(), 2);
    });
}

/// **A sale after the upgrade that appended a field to the event** reads
/// as one before it: the quote's amounts are where the program put them.
#[test]
fn a_sale_after_an_upgrade_reads() {
    decoded(&read(tx::SALE_AFTER_UPGRADE), |d, _| {
        assert_eq!(
            legs(d).iter().map(|x| (x.2, x.4)).collect::<Vec<_>>(),
            [(581_094_855_164, 207_022_253)]
        );
    });
}

/// **A failed transaction is read for nothing**: no leg, no launch.
#[test]
fn a_failed_create_is_nothing() {
    decoded(&read(tx::FAILED_CREATE), |d, tx| {
        assert!(!tx.ok);
        assert!(d.records().is_empty());
    });
}

/// The call of the first leg of `buf`, its event's place and data.
fn first_trade(buf: &TxBuf) -> (usize, usize) {
    let view = buf.view();
    let tx = view.tx();
    let mut scratch = Scratch::default();
    let d = decoders().decode(&tx, &mut scratch);
    let at = d.legs()[0].at;
    let call = tx
        .calls
        .iter()
        .position(|c| c.at() == at)
        .expect("the leg's call");
    let event = tx
        .calls
        .iter()
        .position(|c| {
            c.outer == at.outer
                && c.inner > at.inner
                && c.data.get(8..16) == Some(&discriminator::TRADE_EVENT[..])
        })
        .expect("its event");
    (call, event)
}

/// What the decoder says of `buf`: its legs, and why each call gave none.
fn read_back(buf: &TxBuf) -> (usize, Vec<Undecoded>) {
    let view = buf.view();
    let tx = view.tx();
    let mut scratch = Scratch::default();
    let d = decoders().decode(&tx, &mut scratch);
    (
        d.legs().len(),
        d.undecoded().iter().map(|(_, why)| *why).collect(),
    )
}

/// **Bytes that do not read give no record**, never a default: an event
/// cut inside its fees, a flag that is neither 0 nor 1, a curve quoted in
/// a token whose SOL field is not zero, an event that names another coin
/// than its instruction. Each is `Layout`, and the call's records are
/// taken back.
#[test]
fn an_event_that_does_not_read_or_agree_gives_no_record() {
    let buf = read(tx::V3_BUY);
    assert_eq!(read_back(&buf), (1, vec![]));
    let (call, event) = first_trade(&buf);
    // Cut inside the fees (16 bytes of tag and discriminator, then 200).
    let mut cut = buf.clone();
    cut.calls[event].data.truncate(16 + 200);
    // `is_buy` neither 0 nor 1.
    let mut flag = buf.clone();
    flag.calls[event].data[16 + 48] = 2;
    // Another coin than the instruction's.
    let mut coin = buf.clone();
    coin.calls[event].data[16] ^= 1;
    for (what, b) in [("cut", cut), ("flag", flag), ("coin", coin)] {
        assert_eq!(read_back(&b), (0, vec![Undecoded::Layout]), "{what}");
    }
    // A curve quoted in a token whose event says lamports moved.
    let token = read(tx::TOKEN_CURVE_BUY);
    let (swap, event) = first_trade(&token);
    let mut sol = token.clone();
    sol.calls[event].data[16 + 32] = 1;
    assert_eq!(read_back(&sol), (0, vec![Undecoded::Layout]), "sol");
    // An instruction that names another quote than its event: the mint's
    // place in the quote's.
    let mut quote = token.clone();
    quote.calls[swap].accounts[2] = quote.calls[swap].accounts[1];
    assert_eq!(read_back(&quote), (0, vec![Undecoded::Layout]), "quote");
    let _ = call;
}

/// **A sale on a curve quoted in a token** pays the seller the quote the
/// event's appended part says, less the fees, in that quote.
#[test]
fn a_token_curve_sale_pays_in_its_quote() {
    decoded(&read(tx::TOKEN_CURVE_SALE), |d, _| {
        let quote = addr("JCcPanFZ2kxJ2BRwcgr1mMS5kmTCMsTof1au4DJapump");
        let [leg] = d.legs() else {
            panic!("{:?}", d.legs());
        };
        assert_eq!(
            (leg.input.atoms, leg.output.mint, leg.output.atoms),
            (4_518_460_844_764, quote, 347_377_176_984)
        );
        assert_eq!(leg.base, Some(leg.input.mint));
        assert!(leg.fees.iter().all(|f| f.mint == quote));
    });
}

/// **A create's event read as far as it goes**: cut after its creator's
/// wallet (as the program wrote it before it grew), it still names the
/// coin, the curve and the texts, and states no creator, supply or
/// opening; the quote is then the instruction's, SOL where `create_v2`
/// names none past its sixteenth account, else the mint it names there.
#[test]
fn a_create_event_cut_short_reads_what_it_has() {
    for (name, quote) in [
        (tx::CREATE, NATIVE_MINT),
        (
            tx::CREATE_TOKEN_QUOTED,
            addr("pumpCmXqMfrsAkQ5r49WcJnRayYRqmXz6ae8H7H9Dfn"),
        ),
    ] {
        let mut buf = read(name);
        let event = buf
            .calls
            .iter()
            .position(|c| c.data.get(8..16) == Some(&discriminator::CREATE_EVENT[..]))
            .expect("the create's event");
        // Three strings, then the coin, the curve, the wallet.
        let data = &buf.calls[event].data;
        let mut at = 16;
        for _ in 0..3 {
            let n = u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize;
            at += 4 + n;
        }
        buf.calls[event].data.truncate(at + 96);
        decoded(&buf, |d, _| {
            let c = d
                .launches()
                .iter()
                .find_map(|l| match l {
                    Launch::Create(c) => Some(c),
                    _ => None,
                })
                .expect("a create");
            assert_eq!(
                (c.creator, c.supply, c.reserves.is_none(), c.quote),
                (None, None, true, Some(quote)),
                "{name}"
            );
            assert!(c.name.is_some() && c.curve.is_some(), "{name}");
        });
    }
}

/// **An instruction of no layout here names no curve**: its trade's event
/// still gives the trader's leg, with no pool and no accounts; the curve is
/// never derived and never read from a place another layout gives it.
#[test]
fn an_instruction_of_no_layout_gives_its_leg_without_a_curve() {
    let buf = read(tx::V3_BUY);
    let (call, _) = first_trade(&buf);
    let mut unknown = buf.clone();
    unknown.calls[call].data[..8].copy_from_slice(&[1; 8]);
    let view = unknown.view();
    let tx = view.tx();
    let mut scratch = Scratch::default();
    let d = decoders().decode(&tx, &mut scratch);
    let [leg] = d.legs() else {
        panic!("{:?}", d.legs());
    };
    assert_eq!(leg.pool, None);
    assert_eq!(
        (leg.input.account, leg.output.account),
        (Some(leg.trader), None)
    );
    assert_eq!(
        (leg.input.atoms, leg.output.atoms),
        (133_236_094, 807_435_984_682)
    );
}

/// The place of the event `disc` in `buf`.
fn event_of(buf: &TxBuf, disc: [u8; 8]) -> usize {
    buf.calls
        .iter()
        .position(|c| c.data.get(8..16) == Some(&disc[..]))
        .expect("the event")
}

/// **Every event is held to the instruction it was logged under**, where
/// the instruction names what the event says: a trade's trader; the part
/// of a buy past its curve's coin, buyer and curve; a complete's coin and
/// curve; the quote of a trade of the first layout, which is SOL; a
/// create's coin. Each named otherwise is `Layout`, and nothing of the
/// call is kept. Seen red on each check taken away.
#[test]
fn every_event_is_held_to_its_instruction() {
    let mut cases: Vec<(&str, TxBuf)> = Vec::new();
    let v3 = read(tx::V3_BUY);
    let (_, event) = first_trade(&v3);
    let mut trader = v3.clone();
    trader.calls[event].data[16 + 49] ^= 1;
    cases.push(("a trade's trader", trader));
    let synthetic = read(tx::SYNTHETIC_MIGRATION);
    for (what, disc, at) in [
        (
            "the past part's buyer",
            discriminator::POST_COMPLETE_BUY_EVENT,
            0,
        ),
        (
            "the past part's coin",
            discriminator::POST_COMPLETE_BUY_EVENT,
            32,
        ),
        (
            "the past part's curve",
            discriminator::POST_COMPLETE_BUY_EVENT,
            64,
        ),
        (
            "the past part's quote",
            discriminator::POST_COMPLETE_BUY_EVENT,
            96,
        ),
        ("a complete's coin", discriminator::COMPLETE_EVENT, 32),
        ("a complete's curve", discriminator::COMPLETE_EVENT, 64),
    ] {
        let mut b = synthetic.clone();
        let i = event_of(&b, disc);
        b.calls[i].data[16 + at] ^= 1;
        cases.push((what, b));
    }
    // A trade of the first layout whose event names a token as its quote:
    // the name of its instruction, the flag, four amounts, the holders,
    // then the quote.
    let first = read(tx::FIRST_LAYOUT_BUY);
    let (_, event) = first_trade(&first);
    let mut quote = first.clone();
    let p = &quote.calls[event].data[16..];
    let n = u32::from_le_bytes(p[250..254].try_into().unwrap()) as usize;
    let mut at = 254 + n + 1 + 32;
    let holders = u32::from_le_bytes(p[at..at + 4].try_into().unwrap()) as usize;
    at += 4 + holders * 34;
    quote.calls[event].data[16 + at..16 + at + 32].fill(7);
    cases.push(("a first layout's quote", quote));
    // A create whose event names another coin: past its three texts.
    let create = read(tx::CREATE);
    let i = event_of(&create, discriminator::CREATE_EVENT);
    let mut coin = create.clone();
    let mut at = 16;
    for _ in 0..3 {
        let d = &coin.calls[i].data;
        at += 4 + u32::from_le_bytes(d[at..at + 4].try_into().unwrap()) as usize;
    }
    coin.calls[i].data[at] ^= 1;
    cases.push(("a create's coin", coin));
    for (what, b) in cases {
        let view = b.view();
        let tx = view.tx();
        let mut scratch = Scratch::default();
        let d = decoders().decode(&tx, &mut scratch);
        assert!(
            d.undecoded()
                .iter()
                .any(|(_, why)| *why == Undecoded::Layout),
            "{what}: {:?}",
            d.undecoded()
        );
        let refused: Vec<CallAt> = d.undecoded().iter().map(|(at, _)| *at).collect();
        assert!(
            d.legs().iter().all(|l| !refused.contains(&l.at))
                && d.launches()
                    .iter()
                    .all(|l| !refused.contains(&launch_at(l))),
            "{what}: nothing of the call kept"
        );
    }
}

fn launch_at(l: &Launch) -> CallAt {
    match l {
        Launch::Create(c) => c.at,
        Launch::Trade(t) => t.at,
        Launch::Complete(c) => c.at,
        Launch::Migrate(m) => m.at,
    }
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

/// **A trade's event since the creation-slot tax reads**: eight bytes
/// longer than the one before it, its last field the tax the trade paid,
/// a part of its fee and not added to it. The event of a real buy reads
/// as an event before the tax does, and the tax off its end: 0, as on
/// every trade while the rate is 0. Cut by those eight bytes it is an
/// event from before the tax, the same in all else; written as a trade
/// that paid the tax, it reads the rate and the amount where the program
/// writes them.
#[test]
fn a_trade_event_since_the_creation_slot_tax_reads() {
    let path =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/trade-event-after-the-tax.bin");
    let payload = std::fs::read(path).expect("a recorded event");
    let event = TradeEvent::read(&payload).expect("the event reads");
    assert_eq!(
        event.mint,
        addr("4cZsB6UgdUBTi13JMusBap9r2qGW1MPrdaSVAYkSpump")
    );
    assert!(event.is_buy);
    assert_eq!(
        (event.sol_amount, event.token_amount),
        (1_466_666_666, 13_078_494_946_713)
    );
    assert_eq!((event.fee_basis_points, event.fee), (95, 13_933_334));
    assert_eq!(
        (event.creator_fee_basis_points, event.creator_fee),
        (30, 4_400_000)
    );
    let tail = event.tail.expect("its tail");
    assert_eq!(tail.quote_mint, Address::default());
    assert_eq!(
        tail.quote,
        Some((1_466_666_666, 60_820_214_381, 30_820_214_381))
    );
    assert_eq!(tail.block0_fee, Some(0));
    let before = TradeEvent::read(&payload[..payload.len() - 8]).expect("cut, it reads");
    assert_eq!(before.tail.unwrap().block0_fee, None);
    assert_eq!(
        TradeEvent {
            tail: Some(dad_venue_pumpfun::decode::TradeTail {
                block0_fee: Some(0),
                ..before.tail.unwrap()
            }),
            ..before
        },
        event
    );
    // Taxed at 250 basis points: the rate is the protocol's and the tax
    // together, and the amount is the event's last eight bytes.
    let mut taxed = payload.clone();
    taxed[153..161].copy_from_slice(&345u64.to_le_bytes());
    let end = taxed.len() - 8;
    taxed[end..].copy_from_slice(&3_666_667u64.to_le_bytes());
    let event = TradeEvent::read(&taxed).unwrap();
    assert_eq!(event.fee_basis_points, 345);
    assert_eq!(event.tail.unwrap().block0_fee, Some(3_666_667));
}
