//! **What each public module says of its swaps, held to recorded trades**:
//! the self-check reads each trade of the launch curves, of the pool
//! program, of the pools whose swaps are told by one byte, of the
//! constant-product pools that log their swaps, of the pools of price bins,
//! of the concentrated-liquidity pools and of the rest of the decoded
//! venues as a feed carries it, with the
//! modules' decoders, and each fill comes with the side its call pinned or
//! why the module's quote does not price it.

use std::path::Path;

use dad_decode::{Decoders, Scratch, TxBuf};
use dad_selfcheck::accuracy::Source;
use dad_selfcheck::{accuracy, Abstain, Fill};
use dad_source::{BalanceWrite, IxSeen, TxSeen};
use dad_testkit::accounts::{account, Chain};
use dad_venue::{Address, Candidate, Clock, Mode, Side, Venue};
use dad_venue_pumpfun::program::MAYHEM_PROGRAM;

/// **The transaction recorded as `name` in the tests of the module of
/// `folder`**, or in the conformance corpus where it names other modules.
fn recorded(folder: &str, name: &str) -> TxBuf {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let file = format!("{name}.dadtx");
    let local = root
        .join("../../venues")
        .join(folder)
        .join("tests/data/tx")
        .join(&file);
    let path = if local.is_file() {
        local
    } else {
        root.join("../../conformance/transactions")
            .join(folder)
            .join(file)
    };
    let bytes = std::fs::read(path).expect("a recorded transaction");
    TxBuf::named(name, &bytes).expect("a file named by its hash")
}

/// **`buf` as a feed carries it**: its keys, its calls and, where
/// `balances`, the token balances it left; no logs.
fn seen(buf: &TxBuf, balances: bool) -> TxSeen {
    let view = buf.view();
    let tx = view.tx();
    TxSeen {
        signature: *tx.signature,
        slot: tx.slot,
        index: tx.index,
        ok: tx.ok,
        keys: tx.keys.to_vec(),
        writable: vec![false; tx.keys.len()],
        signers: None,
        instructions: tx
            .calls
            .iter()
            .map(|c| IxSeen {
                program: c.program,
                accounts: c.accounts.to_vec(),
                data: c.data.to_vec(),
                outer: c.outer,
                inner: c.inner,
                stack_height: c.height.map(u32::from),
            })
            .collect(),
        balances: if balances {
            tx.tokens
                .unwrap_or(&[])
                .iter()
                .map(|t| BalanceWrite {
                    account: tx.keys[usize::from(t.account)],
                    mint: t.mint,
                    wallet: t.owner.unwrap_or_default(),
                    token_program: t.program.unwrap_or_default(),
                    amount: t.after.unwrap_or(0),
                    before: t.before,
                    slot: tx.slot,
                    tx_index: tx.index,
                })
                .collect()
        } else {
            Vec::new()
        },
    }
}

/// **The fills of `buf`, read as the feed carried it (`seen`)**, on each
/// pool the public modules' decoders read of the whole transaction, each
/// with the module's word on its swaps: `(the venue's name, the fill)`.
fn fills_of(buf: &TxBuf, seen: &TxSeen) -> Vec<(&'static str, Fill)> {
    let view = buf.view();
    let tx = view.tx();
    let modules = dad_modules::public();
    let decoders = Decoders::new(modules.iter().filter_map(|m| m.decoded())).expect("one build");
    let mut scratch = Scratch::default();
    let pools: Vec<(Address, Address)> = decoders
        .decode(&tx, &mut scratch)
        .legs()
        .iter()
        .filter_map(|l| Some((l.program, l.pool?)))
        .collect();
    let mut out = Vec::new();
    for (program, pool) in pools {
        let module = modules
            .iter()
            .find(|m| m.venue().info().program == program)
            .expect("a public module's leg");
        let calls = module.swap_calls_of();
        for fill in accuracy::decoded(&decoders, &mut scratch, seen, &pool, &[], &calls) {
            if !out.iter().any(|(_, f)| *f == fill) {
                out.push((module.venue().info().name, fill));
            }
        }
    }
    out
}

/// **The fills of the transaction recorded as `name` in the tests of the
/// module of `folder`**, read as a feed carries it (its keys, calls and
/// token balances, no logs), on each pool the public modules' decoders
/// read, each with the module's word on its swaps: `(the venue's name,
/// the fill)`; and the programs of its top-level instructions.
fn fills(folder: &str, name: &str) -> (Vec<(&'static str, Fill)>, Vec<Address>) {
    let buf = recorded(folder, name);
    let seen = seen(&buf, true);
    let top = seen
        .instructions
        .iter()
        .filter(|ix| ix.inner.is_none())
        .filter_map(|ix| seen.keys.get(usize::from(ix.program)).copied())
        .collect();
    (fills_of(&buf, &seen), top)
}

/// The names of the launch curves' venue and of their pools'.
fn curves() -> &'static str {
    dad_venue_pumpfun::MODULE.info().name
}

fn pools() -> &'static str {
    dad_venue_pumpswap::MODULE.info().name
}

/// **A lending pair's swap is read by its decoder at what it moved**: the
/// program pays both sides by `TransferChecked`, of either token program.
#[test]
fn a_lending_pairs_checked_transfers_are_its_fill() {
    let (fills, _) = fills(
        "omnipair",
        "0a8c3c58d5cb52a87a063730d5b277660caf5f5e129b5e3277489842567788aa",
    );
    let pair = Address::from_str_const("Cp2nGCWWfqkUmPR3pPKoR376Fti8wuYRFrSWJZq1a9SA");
    let amounts: Vec<_> = (fills.iter())
        .filter(|(_, fill)| fill.pool == pair)
        .map(|(_, fill)| (fill.amount_in, fill.amount_out, fill.unquoted))
        .collect();
    assert_eq!(amounts, [(783_316, 1_945_462, None)]);
}

/// **A trade the Mayhem program makes for its agent is not judged**
/// (`unquoted_route`): it is charged on a rule of its own. A buy of an
/// amount of tokens, called by the wallet itself, pins the output.
#[test]
fn a_trade_the_mayhem_program_makes_is_not_judged() {
    for name in [
        "7e0edd75a2baba06a090a4839c81a8b4bc54f2cd77758c6aa018145e5597c09f",
        "c431f338cf8520a6f77c951fd81f4a5078044504918ffd1eacd8bccbb890b3dc",
        "508fb7b38e75ef742c47d855d26590767bf0b1b228e89d7fd38f1b993f9a8932",
    ] {
        let (fills, top) = fills("pumpfun", name);
        assert!(
            top.contains(&MAYHEM_PROGRAM),
            "{name}: not the Mayhem program's"
        );
        assert_eq!(fills.len(), 1, "{name}: {fills:?}");
        assert_eq!(fills[0].0, curves());
        assert_eq!(fills[0].1.unquoted, Some(Abstain::UnquotedRoute), "{name}");
    }
    // `buy_v3`, the wallet's own call.
    let (fills, _) = fills(
        "pumpfun",
        "c40509a68199d1f03a168a59dca46fbb136d2f0ecf21e3517ce598187a097873",
    );
    assert_eq!(fills.len(), 1, "{fills:?}");
    assert_eq!(
        (fills[0].1.side, fills[0].1.unquoted),
        (Some(Mode::ExactOut), None)
    );
}

/// **A hop of the pool program's route is not judged** (`unquoted_call`),
/// on the launch curve the route crosses (`multi_hop_curve_swap`, which
/// the pool program alone calls) and on the pool (`multi_hop_swap`).
#[test]
fn a_hop_of_the_pool_programs_route_is_not_judged() {
    for name in [
        "731fd6ad3f1c93559b1b76fc7dc5ce82b28bb439a21691ff468283dd5087d46f",
        "04207b4cf6108c583f1f416e4d88bdd29c73d8d754c0392465c30d92c0341c52",
    ] {
        let (fills, _) = fills("pumpswap", name);
        let venues: Vec<&str> = fills.iter().map(|(v, _)| *v).collect();
        assert!(venues.contains(&curves()), "{name}: {venues:?}");
        assert!(venues.contains(&pools()), "{name}: {venues:?}");
        for (venue, fill) in &fills {
            assert_eq!(
                fill.unquoted,
                Some(Abstain::UnquotedCall),
                "{name}: {venue}"
            );
        }
    }
}

/// **A buy whose coins the program burns is not judged** (`unquoted_call`):
/// `boost_buy_and_burn` pays no fee of the pool, and the module quotes the
/// buy that pays them.
#[test]
fn a_buy_whose_coins_are_burnt_is_not_judged() {
    let (fills, _) = fills(
        "pumpswap",
        "20d3a3bc1670c836becb230156a3c3f6cefa2febed0b746bb64cd46fc4c31cc5",
    );
    assert_eq!(fills.len(), 1, "{fills:?}");
    assert_eq!(fills[0].0, pools());
    assert_eq!(fills[0].1.unquoted, Some(Abstain::UnquotedCall));
}

/// The name of the venue of the pools whose swaps are told by one byte.
fn one_byte_pools() -> &'static str {
    dad_venue_raydium_v4::MODULE.info().name
}

/// **A swap of the pools whose swaps are told by one byte is read by the
/// module's decoder from what a feed carries**, its calls and the token
/// balances (its swaps name the pool's vaults, and only the balances say
/// their mints), and judged on the side its call pins: each form, at the
/// top level and in a router's call, as the program moved it. The
/// router's sale is one the balances of the fee payer do not read
/// (`no_fill`): the wallet the router names is not the payer. A feed
/// without the balances gives no fill. Seen red on the view handed no
/// balances.
#[test]
fn a_one_byte_swap_is_read_from_the_calls_and_the_balances() {
    for (name, side, amounts) in [
        (
            "019cda46c951d5e79ff50e6e5549d588e765954ea6f850216b2949f69b791ba2",
            Mode::ExactIn,
            (317_026_996_138, 223_605),
        ),
        (
            "54162d93628b063ef1f7745aeb7fc86ff2114b03f0b29b687eeec0c37e8a26f5",
            Mode::ExactOut,
            (867_744_726, 3_248_000_000),
        ),
        (
            "07440fe86d054ea6b590ecfd0ded7fca9de03f0ece0fe9a4d902eb2af405514e",
            Mode::ExactIn,
            (14_456_018_426, 25_410_539),
        ),
        (
            "0140cc6a5e61b7ab980cd4637a2b5ee7831920d9b4ad685d012864dc36618c69",
            Mode::ExactOut,
            (5_263_633_486, 33_039_653),
        ),
        (
            "0670723988b6b4bededcef83781744ef1239e6ebb8dcb9d5f99ebeb1d0f94cf5",
            Mode::ExactIn,
            (61_678_298_977, 2_615_786_126),
        ),
    ] {
        let (fills, _) = fills("raydium-v4", name);
        let [(venue, fill)] = &fills[..] else {
            panic!("{name}: one fill, {fills:?}");
        };
        assert_eq!(*venue, one_byte_pools(), "{name}");
        assert_eq!(
            (fill.source, fill.side, fill.unquoted),
            (Source::Decoder, Some(side), None),
            "{name}"
        );
        assert_eq!((fill.amount_in, fill.amount_out), amounts, "{name}");
        let buf = recorded("raydium-v4", name);
        assert_eq!(
            fills_of(&buf, &seen(&buf, false)),
            [],
            "{name}: no balances"
        );
    }
    // The router's sale, as the balances of the fee payer read it.
    let name = "0670723988b6b4bededcef83781744ef1239e6ebb8dcb9d5f99ebeb1d0f94cf5";
    let (fills, _) = fills("raydium-v4", name);
    let fill = &fills[0].1;
    let buf = recorded("raydium-v4", name);
    let seen = seen(&buf, true);
    let program = dad_venue_raydium_v4::MODULE.info().program;
    let vaults: Vec<Address> = seen
        .balances
        .iter()
        .filter(|b| b.wallet == dad_venue_raydium_v4::program::AUTHORITY)
        .map(|b| b.account)
        .collect();
    assert_eq!(
        accuracy::from_balances(
            &seen,
            &fill.pool,
            &program,
            [fill.input, fill.output],
            &vaults,
            1
        ),
        Err(Abstain::NoFill)
    );
}

/// **Two swaps of one pool in one route are two fills**, each the side
/// its call pins: what the self-check reads of a pool traded twice.
#[test]
fn two_one_byte_swaps_on_one_pool_are_two_fills() {
    let (fills, _) = fills(
        "raydium-v4",
        "3746f123e9a138004c3d7f2c57c3accee536be4f71668c09d326e88e2d3b4072",
    );
    let ours: Vec<(u64, u64)> = fills
        .iter()
        .filter(|(v, _)| *v == one_byte_pools())
        .map(|(_, f)| (f.amount_in, f.amount_out))
        .collect();
    assert_eq!(ours, [(190_000, 2_526_060), (18_810_000, 250_079_364)]);
}

/// The name of the venue of the constant-product pools that log their
/// swaps.
fn logged_pools() -> &'static str {
    dad_venue_raydium_cpmm::MODULE.info().name
}

/// **A swap of the constant-product pools that log their swaps is read by
/// the module's decoder from what a feed carries**: its calls and
/// the token balances, no logs, so from its two transfers; each judged on
/// the side its call pins, at the top level and in another program's
/// call, as the program moved it. The output of a coin that withholds a
/// fee is what reached the trader, as the balances say: without them no
/// fill, while a swap whose output withholds nothing still has its own.
/// Two swaps of one pool are two fills, the second not judged
/// (`other_call`): the transaction's state before is not the one it found.
/// Seen red on the decoder giving no leg without the logs, on its output
/// read as the vault sent it, and on the view handed no balances.
#[test]
fn a_logged_swap_is_read_from_the_calls_and_the_balances() {
    let sol = dad_decode::walk::NATIVE_MINT;
    for (name, want, without) in [
        // `swap_base_input`, at the top level.
        (
            "0c898d24c508c3184583484ae3ed698366f9447b869258f2422471303457750e",
            vec![(Mode::ExactIn, 1_144_353, 8_657_567_403)],
            1,
        ),
        // `swap_base_output`, a buy that pins the coins it takes.
        (
            "1eebbb0612e5c5f6b082890c22d8cbc0ce9cb9d9bb52eed5026f9111674661dd",
            vec![(Mode::ExactOut, 107_140_745, 21_025_476_818)],
            1,
        ),
        // In another program's call, a coin that withholds a fee bought.
        (
            "03cabe77d4303142695e4e646a37ae3207b9025112d8ac7381b72bae79ba8b39",
            vec![(Mode::ExactIn, 85_832_658, 12_584_296_900)],
            0,
        ),
        // Bought and sold back on one pool: 145,605,821 sent, 4,368,175
        // held back.
        (
            "41ae280b1a8d2d3a59607351ea6de87bcce260b728cf71a30ea168317c7b735a",
            vec![
                (Mode::ExactIn, 100_000, 141_237_646),
                (Mode::ExactIn, 72_812_370, 48_214),
            ],
            1,
        ),
    ] {
        let (fills, _) = fills("raydium-cpmm", name);
        let got: Vec<_> = fills
            .iter()
            .enumerate()
            .map(|(i, (venue, f))| {
                assert_eq!(*venue, logged_pools(), "{name}");
                // A swap after another on its pool is not judged on the
                // state the transaction found.
                let unquoted = (i > 0).then_some(Abstain::OtherCall);
                assert_eq!(
                    (f.source, f.unquoted),
                    (Source::Decoder, unquoted),
                    "{name}"
                );
                (f.side.expect("a side"), f.amount_in, f.amount_out)
            })
            .collect();
        assert_eq!(got, want, "{name}");
        assert_eq!(fills[0].1.input, sol, "{name}: a buy first");
        let buf = recorded("raydium-cpmm", name);
        assert_eq!(
            fills_of(&buf, &seen(&buf, false)).len(),
            without,
            "{name}: no balances"
        );
    }
}

/// **A swap of the pools of ticks is read by the module's decoder**, from
/// the two moves under its call, at the top level or as a hop of another
/// program's route beside other venues' swaps, and judged on its input,
/// which `swap` pins. Seen red on the module given no decoder: a swap in a
/// route had no fill, the payer's balances being no one swap's, and the
/// self-check judged one fill of the venue in twenty.
#[test]
fn a_swap_of_the_pools_of_ticks_is_read_from_its_two_moves() {
    let ticks = dad_venue_dlmm_pro::MODULE.info().name;
    for (name, want) in [
        (
            "f2563490612d1899305237ac976801b2a49d6d27cf0180a01908664a38367cce",
            (11_232_412, 10_410_925),
        ),
        (
            "b859839fdcc57b8d236492f165477978d80c36dec619c37fcd271e9fb6e5c9f0",
            (40_000_000, 2_396_765),
        ),
        (
            "7d64ec8820c32ec893c6cda4592af6b3619823eea1aba5cb4191225fb6d1f361",
            (3_129_289_987, 596_549),
        ),
    ] {
        let (fills, _) = fills("dlmm-pro", name);
        let got: Vec<_> = fills
            .iter()
            .filter(|(v, _)| *v == ticks)
            .map(|(_, f)| {
                assert_eq!((f.source, f.unquoted), (Source::Decoder, None), "{name}");
                (f.side, f.amount_in, f.amount_out)
            })
            .collect();
        assert_eq!(got, [(Some(Mode::ExactIn), want.0, want.1)], "{name}");
    }
}

/// The names of the venues of the pools of price bins and of the
/// concentrated-liquidity pools.
fn bins() -> &'static str {
    dad_venue_meteora_dlmm::MODULE.info().name
}

fn concentrated() -> &'static str {
    dad_venue_raydium_clmm::MODULE.info().name
}

/// A recorded swap's name, its fills `(side, in, out)`, and how many it
/// has without the balances.
type Case<'a> = (&'a str, Vec<(Option<Mode>, u64, u64)>, usize);

/// `(name, [(side, in, out)], fills without the balances)` of recorded
/// swaps of `folder`, held to the fills the self-check reads of each as a
/// feed carries it, every one the decoder's and of `venue`.
fn held(folder: &str, venue: &str, cases: &[Case<'_>]) {
    held_as(folder, venue, None, cases);
}

/// The same, each fill let go for `unquoted`.
fn held_as(folder: &str, venue: &str, unquoted: Option<Abstain>, cases: &[Case<'_>]) {
    for (name, want, without) in cases {
        let (fills, _) = fills(folder, name);
        let got: Vec<_> = fills
            .iter()
            .map(|(v, f)| {
                assert_eq!(*v, venue, "{name}");
                assert_eq!(
                    (f.source, f.unquoted),
                    (Source::Decoder, unquoted),
                    "{name}"
                );
                (f.side, f.amount_in, f.amount_out)
            })
            .collect();
        assert_eq!(&got, want, "{name}");
        let buf = recorded(folder, name);
        assert_eq!(
            fills_of(&buf, &seen(&buf, false)).len(),
            *without,
            "{name}: no balances"
        );
    }
}

/// **A swap of the pools of price bins is read by the module's decoder
/// from what a feed carries**: its calls (its events are calls) and the
/// token balances; each judged on the side its call pins, `swap2` its
/// input and `swap_exact_out2` its output, a host's fee paid into the
/// trader's own account no smaller input. The output of a coin that
/// withholds a fee is what reached the trader (228,120,256 sent, 456,241
/// held back), as the balances say: without them no fill, while a swap
/// whose output withholds nothing still has its own. Seen red on the
/// module given no decoder (its fills read from the payer's balances
/// alone) and on the view handed no balances.
#[test]
fn a_swap_of_the_pools_of_bins_is_read_from_the_calls_and_the_balances() {
    held(
        "meteora-dlmm",
        bins(),
        &[
            (
                "0cff6d83563b2076c6211819cbce37dd26cd1a98e04e055f4870af7e3ccdcf1d",
                vec![(Some(Mode::ExactIn), 3_891, 6_289)],
                1,
            ),
            (
                "7bc878ad9516d5efc3cb68ca24da7767ecf53b5929a373374813937f6d618a05",
                vec![(Some(Mode::ExactOut), 3_140_131, 91_512_723)],
                1,
            ),
            (
                "252874760e8705a54bb170dfda8a65ddc31e36a1789454b7571d608699622621",
                vec![(Some(Mode::ExactIn), 22_602_005_668, 1_033_673_058)],
                1,
            ),
            (
                "9a3e00ec0f2b4c18ea7e3bfa8cd2b820f0b6057f76ca8418cd3fa75dcdc3045c",
                vec![(Some(Mode::ExactIn), 159_398_173, 228_120_256 - 456_241)],
                0,
            ),
        ],
    );
}

/// **A swap of the concentrated-liquidity pools is read by the module's
/// decoder from what a feed carries**: its calls and the token balances,
/// no logs, so from its two transfers; its side is in its data past its
/// amounts, in the input flag the module says where to read, and each is
/// judged on that side (all exact-in here). `swap_v2` at the top level, `swap`
/// under another program's call (its mints its vaults', as the balances
/// say), a route split over two pools of one pair (two fills), the sale
/// of a coin that withholds a fee, and the buy of one whose output is
/// what reached the trader. Without the balances `swap`, and a swap
/// whose output's withholding only they say, give none. Seen red on the
/// module given no decoder.
#[test]
fn a_swap_of_the_concentrated_pools_is_read_from_the_calls_and_the_balances() {
    held(
        "raydium-clmm",
        concentrated(),
        &[
            (
                "8d173f2eef505ac184a6f21469aaec6099dccd6e9e4bb3a7b95b9f25adae2b14",
                vec![(Some(Mode::ExactIn), 80_030_000, 6_558_430)],
                0,
            ),
            (
                "452e6995550b5e784299255e096e7864af77bd5729f1f9387db2409ffedb2ae4",
                vec![(Some(Mode::ExactIn), 236_264_552, 233_146_591_276)],
                0,
            ),
            (
                "43d7f43f49a01163ee0b5144d99b3b60fdaa47060b7cf99ffcc65c26dab4ce5f",
                vec![
                    (Some(Mode::ExactIn), 98_150, 508),
                    (Some(Mode::ExactIn), 574_576, 2_980),
                ],
                0,
            ),
            (
                "def075191ef386dbf1ebdd5dd88b36674483e197c154f13d86433f466f3688c2",
                vec![(Some(Mode::ExactIn), 137_530_243, 1_885_537_605)],
                1,
            ),
            (
                "c163500c627122aadca3235a915d67c17a5b4033e0afa311cd68b2f6143e9766",
                vec![(Some(Mode::ExactIn), 100_000, 217_406_098_278_902)],
                0,
            ),
        ],
    );
}

/// **A swap of the launch curves quoted in a token, of the pools of
/// vaults' shares and of the pools of a market cap's fees is read by its
/// module's decoder** from what a feed carries, its calls and the token
/// balances, and judged on the side its call pins where the module states
/// its swaps: a buy and a sale with the input pinned, a buy with the
/// output pinned, a buy of a coin and with a quote that withhold; a swap
/// at the top level and one that pays a host; a Pro pool's sale and buy,
/// whose sides the module does not state. Until these decoders were
/// given, the fill was read from the fee payer's balances alone.
#[test]
fn a_swap_of_three_more_venues_is_read_by_its_decoder() {
    use dad_venue_heaven::MODULE as HEAVEN;
    use dad_venue_meteora_damm_v1::MODULE as SHARES;
    use dad_venue_raydium_launchlab::MODULE as CURVES;
    for (folder, venue, name, side, amounts) in [
        (
            "raydium-launchlab",
            CURVES.info().name,
            "88329419db3c22c667e110ce7ad0b9f82d62cf5508866c813be8552a3fd8449b",
            Some(Mode::ExactIn),
            (99_990_000, 2_495_282_483_118),
        ),
        (
            "raydium-launchlab",
            CURVES.info().name,
            "8594f8748e201e4a644468b7a9e3ede63659c2ffdc5e703e24a124fad8703fad",
            Some(Mode::ExactIn),
            (12_808_929_914_500, 435_263_408),
        ),
        (
            "raydium-launchlab",
            CURVES.info().name,
            "0bcf189edff99a5e4f3b512d6483554ea69e4006541486a453c14812f9c7fc57",
            Some(Mode::ExactOut),
            (9_961_506, 3_155_396_096_107),
        ),
        (
            "raydium-launchlab",
            CURVES.info().name,
            "dfb6a0597438ab4e50f0b1207207ff62e9551a59623c2e56f975ccc2da7f231c",
            Some(Mode::ExactIn),
            (21_170_694, 13_938_293_695_181),
        ),
        (
            "meteora-damm-v1",
            SHARES.info().name,
            "8ee61ca5845ffd1639e636c4dde67acea2f854ba681da51caa7d8a5547c85459",
            Some(Mode::ExactIn),
            (7_205_000_000, 118_827_330),
        ),
        (
            "meteora-damm-v1",
            SHARES.info().name,
            "c8c35965f978df54c2f89f4cdd2dde9244f1d9a49b84475d8f1bcd4d415f00cd",
            Some(Mode::ExactIn),
            (5_411_748, 72_575_669),
        ),
        (
            "heaven",
            HEAVEN.info().name,
            "2d06fa602233bcc8418d27b54cc9d5945395dd27697a2fc8bc85386e655ca27d",
            None,
            (544_301_901_871, 898_390),
        ),
        (
            "heaven",
            HEAVEN.info().name,
            "52e6142117f7e6609d376f1abbd1e9af9cdf91cda40f6c4e45239ca9d144608b",
            None,
            (100_000_000, 499_248_873_309),
        ),
    ] {
        // Its venue's: a route's hop of another venue has its own.
        let (fills, _) = fills(folder, name);
        let mine: Vec<&Fill> = fills
            .iter()
            .filter(|(v, _)| *v == venue)
            .map(|(_, f)| f)
            .collect();
        let [fill] = mine[..] else {
            panic!("{name}: one fill, {fills:?}");
        };
        // The Pro pool's buy follows the pool's creation in its own
        // transaction: there was no state before it to judge it on.
        let unquoted = name.starts_with("52e61421").then_some(Abstain::OtherCall);
        assert_eq!(
            (fill.source, fill.side, fill.unquoted),
            (Source::Decoder, side, unquoted),
            "{name}"
        );
        assert_eq!((fill.amount_in, fill.amount_out), amounts, "{name}");
    }
}

/// **A swap of the launch curves that pays a sharer's cut is not the
/// module's to quote**: the trader's front end set a rate on top of the
/// curve's fees, 0.5% here, which the module's legs leave at zero, so the
/// fill is read whole, on the side its call pins, and not judged. A buy
/// and a sale, each with the input pinned. The curve's other recorded
/// trades name no rate and are judged as before
/// (`a_swap_of_three_more_venues_is_read_by_its_decoder`). Red with the
/// lists given no sharer's rate: each is judged on the module's quote,
/// which prices no cut, 50 bps over the fill at a rate of 0.5%.
#[test]
fn a_swap_of_the_launch_curves_that_pays_a_sharer_is_not_quoted() {
    use dad_venue_raydium_launchlab::MODULE as CURVES;
    for (name, amounts) in [
        (
            "70cfc9ed2be96ac36b2e772a5f4e2348afaa646e1baca2048d7a16f8cdca9ef9",
            (100_000_000, 3_390_262_178_232),
        ),
        (
            "cf50783cb33f0671ea13564ca91dadd1f08144e125ffd317b8ac575f79069e84",
            (3_390_262_178_232, 93_425_127),
        ),
    ] {
        let (fills, _) = fills("raydium-launchlab", name);
        let mine: Vec<&Fill> = fills
            .iter()
            .filter(|(v, _)| *v == CURVES.info().name)
            .map(|(_, f)| f)
            .collect();
        let [fill] = mine[..] else {
            panic!("{name}: one fill, {fills:?}");
        };
        assert_eq!(
            (fill.source, fill.side, fill.unquoted),
            (
                Source::Decoder,
                Some(Mode::ExactIn),
                Some(Abstain::UnquotedCall)
            ),
            "{name}"
        );
        assert_eq!((fill.amount_in, fill.amount_out), amounts, "{name}");
    }
}

/// **A swap of the whirlpools and a buy of the launch curves without logs
/// are read by their modules' decoders** from what a feed carries: a
/// whirlpool's `swap` and `swap_v2` from their two transfers, their mints
/// the vaults' as the balances say (without the balances, none); a curve's
/// buy from the lamports its trader sent the curve and the two fee
/// wallets and the coins the curve sent back, which need no balance. A
/// curve's sale, whose lamports leave the curve's own account with no
/// transfer, gives none. A whirlpool's side is its input flag, which the
/// module says where to read (both exact-in here); the curves' module
/// states no side. Seen red on the modules given no decoder.
#[test]
fn a_swap_of_the_whirlpools_and_a_buy_of_the_curves_are_read_by_their_decoders() {
    held(
        "orca-whirlpool",
        dad_venue_orca_whirlpool::MODULE.info().name,
        &[
            (
                "20cc7e4b014926b0aaef23859ef9ea6f141e57edfad8c17db4075654139e7ce2",
                vec![(Some(Mode::ExactIn), 297_000_000, 109_342_987)],
                0,
            ),
            (
                "f92eece1be32f4402a1651fc27604a0bacaf65883243eecf000756f626353f5d",
                vec![(Some(Mode::ExactIn), 70_000_000, 294_660_632)],
                0,
            ),
        ],
    );
    held(
        "moonit",
        dad_venue_moonit::MODULE.info().name,
        &[
            (
                "54ef44277b6c31dc25de52b712a87f70d277c0dee7ee4c8c02b9b3cd4b911467",
                vec![(None, 10_000_000, 353_022_594_456_592)],
                1,
            ),
            (
                "8fe6b4182e7f5f5ce5514d209a57e94159c46d4fbb31bedb1a3ea75a72e8fc30",
                vec![(None, 998_000, 3_115_551_903_293)],
                1,
            ),
        ],
    );
    let sale = "7c1809700f2246cd7d1b8ef43ccb3573605d607bdafca947cbaf74ab5e471cd7";
    assert_eq!(fills("moonit", sale).0, []);
}

/// **A buy and a sale of the curves whose program moves both by transfers
/// are read by their module's decoder without logs**, top level and in a
/// route, each judged on its input, which its call pins.
#[test]
fn a_buy_and_a_sale_of_the_curves_paid_by_transfers_are_read_by_their_decoder() {
    held(
        "boop-fun",
        dad_venue_boop_fun::MODULE.info().name,
        &[
            (
                "7d324df7feec31134b87eba2dfe2bf1e8fdc4e1465a238cb7786bdb3b4a16687",
                vec![(Some(Mode::ExactIn), 50_000_000, 1_662_139_390_716_380)],
                1,
            ),
            (
                "10919ef8b3d9ac95767726efd4616b82a90c90fa3757e8897dba159490c1c82c",
                vec![(Some(Mode::ExactIn), 1_308_887_262_756_759, 38_849_025)],
                1,
            ),
            (
                "e671799033e12fe0a6926bedad4f38503e1f08789595b5501ea8d72f99d71a1c",
                vec![(Some(Mode::ExactIn), 33_255_592_870_289, 979_120)],
                1,
            ),
        ],
    );
    held(
        "memefun",
        dad_venue_memefun::MODULE.info().name,
        &[
            (
                "5fcee4aeeb4f2a7cc88b0f62f47cbc8a179732549831eec99de7d8bd04b0177e",
                vec![(Some(Mode::ExactIn), 495_026_476, 5_850_902_316_526)],
                1,
            ),
            (
                "54a4a5534ac4e05281d9c1f2fbda7d2a195cda13baab0923a80be498c326d66b",
                vec![(Some(Mode::ExactIn), 23_356_814_899_832, 1_310_094_994)],
                1,
            ),
            (
                "33bca71945893d7afff7cd9dd52ed13995e2a3b1f02202d7769719aca7ed5396",
                vec![(Some(Mode::ExactIn), 72_116_682, 1_280_680_732_739)],
                1,
            ),
            (
                "e4228924e3a606928a0d1b8acbec71e32139ded20b274df15608062b370c4f37",
                vec![(Some(Mode::ExactIn), 1_299_474_913, 90_868)],
                1,
            ),
        ],
    );
    held(
        "trends",
        dad_venue_trends::MODULE.info().name,
        &[
            (
                "b14e17c05b82260bf71357a850005953b48377ea949a116938875c9ec6c91227",
                vec![(Some(Mode::ExactIn), 1_326_300, 43_498_710_969)],
                1,
            ),
            (
                "f4702f914ce340edec9d8344b83e4ef0966b58b34c393224433381599ef070d8",
                vec![(Some(Mode::ExactIn), 700_568_961_611, 19_215_622)],
                1,
            ),
            (
                "4f4f24b46c4a46390e8c18d6126b26e367922541ce46e2160c5e046832e39e23",
                vec![(Some(Mode::ExactIn), 2_582_028_466_704, 75_746_929)],
                1,
            ),
        ],
    );
    held(
        "virtuals",
        dad_venue_virtuals::MODULE.info().name,
        &[
            (
                "7515dd36b961e802d5535c10203f15653bfc9ee6bd361aed7a8f43c398bd3037",
                vec![(Some(Mode::ExactOut), 681_647_329_449, 101_109_906_162_727)],
                1,
            ),
            (
                "b6b7146f819af53eb54485cb28f93824b160e59294e0d1798a1f783f4afe75b3",
                vec![(Some(Mode::ExactIn), 90_132_905_298_383, 590_833_439_195)],
                1,
            ),
        ],
    );
}

/// A routed sale also contains another venue's leg. The self-check reads
/// the sale on the curve from its own transfers.
#[test]
fn a_routed_virtuals_sale_is_judged_on_its_own_leg() {
    let name = "07474575d0d875def88c7e65a5a7933942b05600fbcc023ab9cdc0d554237f34";
    let (fills, _) = fills("virtuals", name);
    let venue = dad_venue_virtuals::MODULE.info().name;
    let pools = dad_venue_meteora_damm_v1::MODULE.info().name;
    assert!(fills.iter().any(|(v, _)| *v == pools));
    let legs: Vec<_> = fills.iter().filter(|(v, _)| *v == venue).collect();
    let [(_, sale)] = legs.as_slice() else {
        panic!("expected one sale on the curve, got {legs:?}");
    };
    assert_eq!((sale.source, sale.unquoted), (Source::Decoder, None));
    assert_eq!(sale.side, Some(Mode::ExactIn));
    assert_eq!(
        (sale.amount_in, sale.amount_out),
        (40_925_960_332_425, 264_313_518_494)
    );
}

/// A buy on a pool called at the top level, and a sale in a route, are
/// read by the pools' decoder from the event the program logs by calling itself.
/// Each names a partner, whose rates the module does not quote.
#[test]
fn a_sendfun_amm_buy_and_routed_sale_are_read_by_its_decoder() {
    held_as(
        "sendfun-amm",
        dad_venue_sendfun_amm::MODULE.info().name,
        Some(Abstain::UnquotedCall),
        &[
            (
                "c49468c250f179e313047255767315f0f0a23f172f5aa91effde400543fc347e",
                vec![(Some(Mode::ExactIn), 4_000_000_000, 3_680_740_062_652)],
                1,
            ),
            (
                "2eb5523271da87171e9f0f169242107a1d443ec239a81022cf526f88017fd8bc",
                vec![(Some(Mode::ExactIn), 70_605_397_716, 86_214_630)],
                1,
            ),
        ],
    );
}

/// **A swap that ended before the amount it names is told so where what it
/// took does not say it**: a curve's last buy, 9,900,000 lamports named and
/// 28 taken for the tokens left, and a swap that came to its price limit on
/// 956 atoms that round up to all it named. One that names no limit and
/// took all it named is not.
#[test]
fn a_swap_that_ended_early_is_told_so() {
    let one = |folder, name| {
        let (fills, _) = fills(folder, name);
        assert_eq!(fills.len(), 1, "{fills:?}");
        let f = fills[0].1;
        assert_eq!((f.side, f.unquoted), (Some(Mode::ExactIn), None));
        (f.amount_in, f.amount_out, f.may_stop)
    };
    assert_eq!(
        one(
            "pumpfun",
            "ccc69114ec9bc9419c882daadc38d89abd854a46d712664a0d58cf4e85b804a6"
        ),
        (28, 32_077_617, true)
    );
    assert_eq!(
        one(
            "raydium-clmm",
            "e061f8b9ecf1a3d626fe91697c7e751d0050a907ba02e86462115f1b157bb7d4"
        ),
        (956, 15_410, true)
    );
    assert_eq!(
        one(
            "raydium-clmm",
            "8d173f2eef505ac184a6f21469aaec6099dccd6e9e4bb3a7b95b9f25adae2b14"
        ),
        (80_030_000, 6_558_430, false)
    );
}

/// **A partial fill that emptied its pool is not a wrong quote**: a `swap2`
/// that may fill in part named 323,120,840 atoms and took 317,998,014, the
/// last of them for the 5,070 of USDC left. The module's price of those
/// 5,070 is 317,906,836, since an atom of USDC costs more than the
/// difference: held to that, the fill read as 2 basis points over.
#[test]
fn a_partial_fill_that_empties_its_pool_is_not_judged() {
    let at = Address::from_str_const;
    let pool = at("BnC3GXLYsRT7K9TKrSQ3kpk1Czq22mAAh4XHdaN5cqwW");
    let (fills, _) = fills(
        "meteora-damm-v2",
        "710a55bc5f70f8405c0c397afd0018a38b35180028ae8582251d5370e0f34003",
    );
    let (_, fill) = (fills.iter())
        .find(|(_, fill)| fill.pool == pool)
        .expect("its fill");
    assert_eq!((fill.amount_in, fill.amount_out), (317_998_014, 5_070));
    assert_eq!((fill.side, fill.may_stop), (Some(Mode::ExactIn), true));
    assert_eq!(fill.unquoted, None);

    let data = |name: &str| {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"));
        let file = root
            .join("../../venues/meteora-damm-v2/tests/data")
            .join(name);
        std::fs::read(file).expect("a recorded account")
    };
    let mut chain = Chain::new();
    for (key, owner, name) in [
        (
            pool,
            dad_venue_meteora_damm_v2::MODULE.info().program,
            "pool-partial-fill.bin".into(),
        ),
        (
            fill.input,
            at("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"),
            format!("mint-{}.bin", fill.input),
        ),
        (
            fill.output,
            at("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"),
            format!("mint-{}.bin", fill.output),
        ),
    ] {
        chain.put(key, account(owner, data(&name), 1_000_000_000));
    }
    let opened = dad_venue_meteora_damm_v2::MODULE
        .open(&Candidate::account(pool), &chain)
        .expect("opens");
    let clock = Clock {
        slot: 486_233_525,
        unix_timestamp: 1_798_295_982,
        epoch: 1_125,
    };
    let judged = |fill: &Fill| accuracy::judge(&*opened, &chain, &clock, fill);
    assert_eq!(judged(fill), Err(Abstain::Short));
    // On either side, as a mode of no side was judged.
    let either = Fill {
        side: None,
        ..*fill
    };
    let off = judged(&either).expect("judged");
    assert_eq!((off.module, off.bps()), (317_906_836, Some(2)));
}

/// **A swap that pays another referrer than the trader is not judged**
/// (`unquoted_call`): 8,198 atoms of the output went to it, and the module
/// quotes the swap whose trader is its own.
#[test]
fn a_swap_that_pays_another_its_referral_is_not_judged() {
    let (fills, _) = fills(
        "guacswap",
        "5f639e5f085b463c1425d9f0ac26f9efb9ea2d618cf86c8d168d46ea83026036",
    );
    let (_, f) = fills
        .iter()
        .find(|(venue, _)| *venue == dad_venue_guacswap::MODULE.info().name)
        .expect("its fill");
    assert_eq!(f.amount_out, 32_692_606);
    assert_eq!(f.unquoted, Some(Abstain::UnquotedCall));
}

/// **A swap that carries a proof signed by the exchange's router is not
/// judged** (`unquoted_call`): it runs at the fee the proof names. The swap
/// the module builds, which carries none, is.
#[test]
fn a_stableswap_swap_at_a_signed_fee_is_not_judged() {
    use dad_venue_stableswap::program::{Token, PROGRAM};
    use dad_venue_stableswap::trade::{swap, Accounts, PROOF_AT};
    let key = |n: u8| Address::new_from_array([n; 32]);
    let side = |n| Side {
        mint: key(n),
        token_program: key(9),
        native: false,
    };
    let token = |n| Token {
        state: key(n),
        vault: key(n + 1),
    };
    let ix = swap(
        &Accounts {
            pair: key(1),
            trader: key(2),
            source: key(3),
            destination: key(4),
            gives: side(5),
            receives: side(6),
            token_in: token(10),
            token_out: token(20),
        },
        11_000_000,
        10_989_000,
    );
    let sysvar = Address::from_str_const("Sysvar1nstructions1111111111111111111111111");
    let modules = dad_modules::public();
    let calls = modules
        .iter()
        .find(|m| m.venue().info().program == PROGRAM)
        .expect("a public module")
        .swap_calls_of();
    let said = |proof: Option<Address>| {
        let mut keys: Vec<Address> = ix.accounts.iter().map(|a| a.pubkey).collect();
        if let Some(proof) = proof {
            keys[PROOF_AT] = proof;
        }
        let accounts = (0..16).collect();
        keys.push(PROGRAM);
        let tx = TxSeen {
            signature: [3; 64],
            slot: 10,
            index: 0,
            ok: true,
            writable: vec![false; keys.len()],
            keys,
            signers: None,
            instructions: vec![IxSeen {
                program: 16,
                accounts,
                data: ix.data.clone(),
                outer: 0,
                inner: None,
                stack_height: Some(1),
            }],
            balances: vec![],
        };
        accuracy::stated(&tx, 0, None, &PROGRAM, &calls)
    };
    assert_eq!(said(None), (Some(Mode::ExactIn), None));
    assert_eq!(
        said(Some(sysvar)),
        (Some(Mode::ExactIn), Some(Abstain::UnquotedCall))
    );
}

/// A buy and a sale on a floor-price market, called at the top level and in a
/// route, are read by the markets' decoder from the event the program logs by
/// calling itself.
#[test]
fn a_rise_buy_and_sale_alone_and_routed_are_read_by_its_decoder() {
    held(
        "rise",
        dad_venue_rise::MODULE.info().name,
        &[
            (
                "5f535253f15d7323ffde86a238b2398ca8ded9d60b5388f079384af8baf9c7d1",
                vec![(Some(Mode::ExactIn), 500_000_000, 951_023_218_755)],
                1,
            ),
            (
                "7ffc4009b1aaf8989ebcec4edd30164a78f726c0775b3c21799eb2bedda268bb",
                vec![(Some(Mode::ExactIn), 13_491_648_165_846, 5_510_250_597)],
                1,
            ),
            (
                "134fbb7c61c2e5fa61093989c8b78b22fa1abeea6bd1dfbe1c7fe8d0eb066872",
                vec![(Some(Mode::ExactIn), 3_396_600_000, 6_501_632_233_296)],
                1,
            ),
            (
                "8f936e1b1d0daed95bac862b32dc3f34956a305ce0b9090b9f2213747119b75d",
                vec![(Some(Mode::ExactIn), 50_000_000_000_000, 19_210_228_797)],
                1,
            ),
        ],
    );
}

/// A buy on a launch curve and a sale, both in a route, are read by the
/// curves' decoder from the event the program logs by calling itself. Each
/// names a partner, whose rates the module does not quote.
#[test]
fn a_sendfun_launchpad_routed_buy_and_sale_are_read_by_its_decoder() {
    held_as(
        "sendfun-launchpad",
        dad_venue_sendfun_launchpad::MODULE.info().name,
        Some(Abstain::UnquotedCall),
        &[
            (
                "99153234607e827061b33882baffb46cfb4847f9811d2db9e68426f318598b83",
                vec![(Some(Mode::ExactIn), 509_026_711, 1_956_042_227_972)],
                1,
            ),
            (
                "6546313465c50406a1cecf64318020aed2797f0a68ef8613f0a28298bc0659b1",
                vec![(Some(Mode::ExactIn), 3_881_739_611_252, 1_012_260_967)],
                1,
            ),
        ],
    );
}

/// A swap on a DAO's pool in a route, while a proposal is decided, is read
/// by the pools' decoder: the trader's side, the markets' trades apart.
#[test]
fn a_routed_metadao_swap_is_read_by_its_decoder() {
    let name = "773ec4544577d72a502e3fb8545bd7dc2b1899acfca3dcac9371a00d6bfea823";
    let (fills, _) = fills("metadao", name);
    let venue = dad_venue_metadao::MODULE.info().name;
    let legs: Vec<_> = fills.iter().filter(|(v, _)| *v == venue).collect();
    let [(_, swap)] = legs.as_slice() else {
        panic!("expected one swap on the pool, got {legs:?}");
    };
    assert_eq!((swap.source, swap.unquoted), (Source::Decoder, None));
    assert_eq!(swap.side, Some(Mode::ExactIn));
    assert_eq!((swap.amount_in, swap.amount_out), (53_402_551, 35_614_631));
}
