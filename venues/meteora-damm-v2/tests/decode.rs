//! **What the decoder reads of DAMM v2's calls**, on transactions mainnet
//! ran (`tests/data/tx/`, each a `TxBuf` file named by its hash, copied
//! with the export tool and then written again with their log lines taken
//! out, which the decoder does not read), and on those transactions
//! changed byte by byte where a proof needs bytes the chain never wrote.

use std::path::Path;

use dad_decode::walk::{EVENT_TAG, NATIVE_MINT};
use dad_decode::{
    Address, CallAt, Change, Decode, Decoded, Decoders, Direction, FeeKind, Kind, Scratch, TxBuf,
    Undecoded,
};
use dad_venue::Venue;
use dad_venue_meteora_damm_v2::decode::{discriminator, Event, Layout, SwapEvent, DECODER};
use dad_venue_meteora_damm_v2::program::{instruction, POOL_AUTHORITY, PROGRAM};
use dad_venue_meteora_damm_v2::MODULE;

/// The files of the transactions read here: what each is. Two more are
/// read by the tests that read every file: `389ff380…`, `swap` selling a
/// token for SOL on a pool that takes its fee in both tokens, and
/// `709f5e46…`, a route of two swaps through two pools, SOL for a token
/// for USDC, each paying a referrer, the second into the trader's own
/// account of USDC.
mod tx {
    /// `swap2` with its input pinned, SOL for a token, on a pool that
    /// takes its fee in token b.
    pub const SWAP2_PINNED_IN: &str =
        "5a2a6a0c5de1b5be11588ed149f1e8c4883d1f30c8226f427627e9536c72c971";
    /// `swap2` with its output pinned.
    pub const SWAP2_PINNED_OUT: &str =
        "a52e7418853647ce806420043323e3de649969e6391c24d512919da8bcaab0ae";
    /// `swap` whose referrer's account is the trader's own account of the
    /// output.
    pub const REFERRED_TO_SELF: &str =
        "1808822d063473814d7f0c60929cc3905f5443e214795ac31df315ccbc91d4b3";
    /// A route of two swaps through a mint that withholds a Token-2022
    /// transfer fee: the first pays it out, the second takes it in.
    pub const WITHHOLDING_MINT: &str =
        "513da15ce5708b6b75f6bd23c4e4a00966a30a2b2b4bc649c76baf3c1e68f3fa";
    /// Two swaps of SOL for one token on two pools of the pair.
    pub const TWO_POOLS_ONE_PAIR: &str =
        "edfbe5400fc16ab88adc569d821f45aa5c37cf94fb455bd3f66d0a80ba3eb40f";
    /// A swap beside a pool of another program on the same pair.
    pub const BESIDE_ANOTHER_VENUE: &str =
        "063cf9a3b2e4b356b3599d67a9c112909b0b026392734eebe475728514577ff2";
    /// `swap` between two tokens, neither SOL: token b paid for token a.
    pub const TOKEN_FOR_TOKEN: &str =
        "bbcfb7ea8a10c1eb9c6e6b38183d1c42f1d79100840c3a5a2ebf4dd550c32568";
    /// `swap`, a token sold for SOL.
    pub const PLAIN_SALE: &str = "69bee8fc29eabfb44e4b84feeb91c7368108f09a889ae5f0d1a061b3545e1523";
    /// A zap: `add_liquidity`, `swap2`, `add_liquidity` on one pool.
    pub const ZAP: &str = "785842cdb3b26ff2d0a0a087fe2eb046e2ea40e8125f25fe1cdd2dba78e17ef5";
    /// `add_liquidity`.
    pub const ADD: &str = "a44e16a5a20d1afbbdc8cf5e1a7394c8b28fc9885e04fdcb8318960cc1593b46";
    /// `remove_liquidity` of a pool whose token a withholds a Token-2022
    /// transfer fee.
    pub const WITHHOLDING_REMOVAL: &str =
        "2521927b1063243460bc5878cf32bd57ad172b622e66f5c72bd316607c1d44bc";
    /// `claim_position_fee` then `remove_all_liquidity`.
    pub const CLAIM_AND_REMOVE: &str =
        "555dbd525d04dbd96d899e9f8b585b3dfaf7c343055144d521e194b30cc37a23";
    /// The three instructions that create a pool: `initialize_pool`,
    /// `initialize_customizable_pool`, `initialize_pool_with_dynamic_config`
    /// (under a launch curve's migration).
    pub const CREATE_WITH_CONFIG: &str =
        "2bd50ba541eb16e2950f814089cf96ba61fd862148f95bfb1dc732ad4deea3ff";
    pub const CREATE_CUSTOMIZABLE: &str =
        "90e6a95322980a52b50cc16cffeacd666beb99adb36c7eb83a77ac5e7b42112b";
    /// `initialize_customizable_pool` of a pool whose token a withholds a
    /// Token-2022 transfer fee.
    pub const WITHHOLDING_CREATE: &str =
        "1a47221ab03afa8a69f2d6daa1fdf23a3fb8799e32e9bd8edf1b501244856255";
    pub const CREATE_DYNAMIC: &str =
        "79ebf15c577bd6dbad423d86e979b95a7bb1d50e1ae01fdf5a7a7fdd7d0b71eb";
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
fn decoded<R>(buf: &TxBuf, check: impl FnOnce(&Decoded, &dad_decode::Tx<'_>) -> R) -> R {
    let view = buf.view();
    let tx = view.tx();
    let mut scratch = Scratch::default();
    let d = decoders().decode(&tx, &mut scratch);
    check(d, &tx)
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

/// The `i`-th account of the call at `at`.
fn account(tx: &dad_decode::Tx<'_>, at: CallAt, i: usize) -> Option<Address> {
    let call = tx.calls.iter().find(|c| c.at() == at)?;
    tx.key(*call.accounts.get(i)?).copied()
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

/// The swap events logged under the call at `at`.
fn swap_events(d: &Decoded, tx: &dad_decode::Tx<'_>, at: CallAt) -> Vec<SwapEvent> {
    let cx = d.cx(tx).expect("a transaction that reads");
    cx.events(at)
        .filter_map(|(_, data)| match Event::read(data) {
            Some(Ok(Event::Swap(e))) => Some(e),
            _ => None,
        })
        .collect()
}

/// **The decoder is the module's venue**: its names and program are the
/// module's `Info`'s; it reads the calls alone; the pool authority, which
/// holds every vault, is never a trader.
#[test]
fn the_decoder_is_the_modules_venue() {
    let (identity, info) = (DECODER.identity(), MODULE.info());
    assert_eq!(
        (identity.name, identity.label, identity.aliases),
        (info.name, info.label, info.aliases)
    );
    assert_eq!(identity.programs, [info.program]);
    assert_eq!(identity.kind, Kind::Venue);
    assert_eq!(identity.never_traders, [POOL_AUTHORITY]);
    assert!(DECODER.needs().is_empty());
}

fn sighash(namespace: &str, name: &str) -> [u8; 8] {
    let digest = dad_wire::pda::sha256v(&[namespace.as_bytes(), b":", name.as_bytes()]);
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest[..8]);
    out
}

/// **Every discriminator the decoder reads is the hash of its name**, and
/// each instruction has the layout its accounts are read by; a fee claim,
/// a reward claim and a reward withdrawn have none.
#[test]
fn the_discriminators_are_the_hashes_of_their_names() {
    for (bytes, name) in [
        (discriminator::ADD_LIQUIDITY, "add_liquidity"),
        (discriminator::REMOVE_LIQUIDITY, "remove_liquidity"),
        (discriminator::REMOVE_ALL_LIQUIDITY, "remove_all_liquidity"),
        (discriminator::CLAIM_POSITION_FEE, "claim_position_fee"),
        (discriminator::INITIALIZE_POOL, "initialize_pool"),
        (
            discriminator::INITIALIZE_CUSTOMIZABLE_POOL,
            "initialize_customizable_pool",
        ),
        (
            discriminator::INITIALIZE_POOL_WITH_DYNAMIC_CONFIG,
            "initialize_pool_with_dynamic_config",
        ),
    ] {
        assert_eq!(bytes, sighash("global", name), "{name}");
    }
    for (bytes, name) in [
        (discriminator::EVT_SWAP2, "EvtSwap2"),
        (discriminator::EVT_LIQUIDITY_CHANGE, "EvtLiquidityChange"),
        (discriminator::EVT_INITIALIZE_POOL, "EvtInitializePool"),
    ] {
        assert_eq!(bytes, sighash("event", name), "{name}");
    }
    for (data, layout) in [
        (instruction::SWAP, Layout::Swap),
        (instruction::SWAP2, Layout::Swap),
        (discriminator::ADD_LIQUIDITY, Layout::Add),
        (discriminator::REMOVE_LIQUIDITY, Layout::Remove),
        (discriminator::REMOVE_ALL_LIQUIDITY, Layout::Remove),
        (
            discriminator::INITIALIZE_CUSTOMIZABLE_POOL,
            Layout::Create { pool: 5 },
        ),
        (discriminator::INITIALIZE_POOL, Layout::Create { pool: 6 }),
        (
            discriminator::INITIALIZE_POOL_WITH_DYNAMIC_CONFIG,
            Layout::Create { pool: 7 },
        ),
    ] {
        assert_eq!(Layout::of(&data), Some(layout));
    }
    for name in [
        "claim_position_fee",
        "claim_reward",
        "withdraw_ineligible_reward",
    ] {
        assert_eq!(Layout::of(&sighash("global", name)), None, "{name}");
    }
}

/// **Each leg's sides are what left the trader's account and what reached
/// it**, as the token program moved them under the leg's call, on every
/// recorded transaction: the input what left its account of the input;
/// the output what reached its account of the output, less a referrer's
/// share where the swap names that same account as the referrer's, and
/// less what a mint that withholds kept back of it (one leg here, held by
/// [`a_mint_that_withholds_books_what_reached_the_trader`]).
#[test]
fn each_side_is_what_left_or_reached_the_traders_account() {
    let (mut checked, mut referred, mut withheld) = (0, 0, Vec::new());
    for name in every_file() {
        decoded(&read(&name), |d, tx| {
            assert_eq!(d.undecoded(), [], "{name}: every call read");
            for leg in d.legs() {
                let (Some(paid_from), Some(got_into)) = (leg.input.account, leg.output.account)
                else {
                    panic!("{name}: {:?} names both of the trader's accounts", leg.at);
                };
                assert_eq!(
                    moved(d, tx, leg.at, &leg.input.mint, &paid_from, true),
                    leg.input.atoms,
                    "{name}: {:?} paid",
                    leg.at
                );
                let referral: u64 = leg
                    .fees
                    .iter()
                    .filter(|f| f.kind == FeeKind::Referral && f.mint == leg.output.mint)
                    .filter(|_| account(tx, leg.at, 11) == Some(got_into))
                    .map(|f| f.atoms)
                    .sum();
                referred += u32::from(referral > 0);
                let into = moved(d, tx, leg.at, &leg.output.mint, &got_into, false);
                let kept = into - referral - leg.output.atoms;
                if kept > 0 {
                    withheld.push((name[..12].to_string(), leg.at, kept));
                }
                checked += 1;
            }
        });
    }
    assert_eq!((checked, referred), (14, 2), "legs checked, referred back");
    assert_eq!(
        withheld,
        [(
            tx::WITHHOLDING_MINT[..12].to_string(),
            CallAt::inner(0, 3),
            1_140_863_198_121
        )]
    );
}

/// **A mint that withholds a Token-2022 transfer fee: the leg books what
/// reached the trader, not what left the vault.** The route pays a coin
/// for `98xCy5…` on one pool and that for another coin on a second. Out
/// of the first pool's vault went 114,086,319,812,090 atoms; the trader's
/// account of the mint held none before and none after the transaction,
/// and the second swap took 112,945,456,613,969 out of it: so that is
/// what reached it, the first leg's output and the second's input. The
/// event states both amounts. Seen red on a decoder that books the
/// output as `included_transfer_fee_amount_out`.
#[test]
fn a_mint_that_withholds_books_what_reached_the_trader() {
    decoded(&read(tx::WITHHOLDING_MINT), |d, tx| {
        let [first, second] = d.legs() else {
            panic!("two legs: {:?}", d.legs());
        };
        let mint = addr("98xCy57xPk63rD851AEXap6MfbYHKsZQvAF5Mwnc2K84");
        let account = first.output.account.expect("the trader's account");
        assert_eq!((first.output.mint, second.input.mint), (mint, mint));
        assert_eq!(second.input.account, Some(account));
        let balance = tx
            .tokens
            .unwrap()
            .iter()
            .find(|b| tx.key(b.account) == Some(&account))
            .expect("the account's balance");
        assert_eq!((balance.before, balance.after), (Some(0), Some(0)));
        // What came in less what went out is what the account kept.
        assert_eq!(first.output.atoms, second.input.atoms);
        assert_eq!(first.output.atoms, 112_945_456_613_969);
        let sent = moved(d, tx, first.at, &mint, &account, false);
        assert_eq!(sent, 114_086_319_812_090, "what left the vault");
        let [e] = swap_events(d, tx, first.at)[..] else {
            panic!("one event");
        };
        assert_eq!(
            (
                e.included_transfer_fee_amount_out,
                e.excluded_transfer_fee_amount_out
            ),
            (sent, first.output.atoms)
        );
    });
}

/// **A referrer's share is a fee of the swap, with its recipient**: where
/// the swap names the trader's own account of the output as the
/// referrer's, the program pays the share into it beside the output
/// (110,379,891 and 4,419 atoms, the account's 110,384,310 after the
/// transaction), and the leg's output is the swap's alone.
#[test]
fn a_referrers_share_is_a_fee_paid_to_its_account_owner() {
    decoded(&read(tx::REFERRED_TO_SELF), |d, tx| {
        let [leg] = d.legs() else {
            panic!("one leg");
        };
        let trader = addr("Fs9RN3wAsuJKPbTmtX5eek1bhW5krNH8RkQxkFAtgNfR");
        assert_eq!(leg.trader, trader);
        assert_eq!(leg.output.atoms, 110_379_891);
        let referral: Vec<_> = leg
            .fees
            .iter()
            .filter(|f| f.kind == FeeKind::Referral)
            .map(|f| (f.mint, f.atoms, f.recipient))
            .collect();
        assert_eq!(referral, [(leg.output.mint, 4_419, Some(trader))]);
        let into = leg.output.account.unwrap();
        let after = tx
            .tokens
            .unwrap()
            .iter()
            .find(|b| tx.key(b.account) == Some(&into))
            .and_then(|b| b.after);
        assert_eq!(after, Some(110_384_310));
    });
}

/// **The reserves after a swap are what the pool tracks once the swap is
/// applied**, of the input's mint and of the output's. The zap swaps on
/// `DM7mLV…` and then adds to it: the swap leaves 128,270,025,820,048 of
/// token a and 557,928,807,397 of token b, and the add after it, which
/// puts in 10,382,462 and 45,160, states 128,270,036,202,510 and
/// 557,928,852,557, the swap's after plus the add. Two pools of one pair
/// each state their own; the pool beside another venue's on its pair
/// states 38,301,231,298 of `2yu92o…` and 358,736,740 of SOL. Seen red on
/// a decoder that states the reserves before the swap.
#[test]
fn the_reserves_are_the_pools_after_the_swap() {
    decoded(&read(tx::ZAP), |d, tx| {
        let [swap] = d.legs() else {
            panic!("one leg");
        };
        assert_eq!(
            swap.reserves_after,
            Some([128_270_025_820_048, 557_928_807_397]),
            "input's mint (token a) first"
        );
        let cx = d.cx(tx).unwrap();
        let add = d
            .liquidities()
            .iter()
            .find(|l| l.at > swap.at)
            .expect("the add after the swap");
        let after_add = cx
            .events(add.at)
            .find_map(|(_, data)| match Event::read(data) {
                Some(Ok(Event::Liquidity(e))) => Some(e),
                _ => None,
            })
            .expect("its event");
        let [a, b] = swap.reserves_after.unwrap();
        assert_eq!(
            (a + after_add.token_a_amount, b + after_add.token_b_amount),
            (after_add.reserve_a_amount, after_add.reserve_b_amount)
        );
        assert_eq!(
            (after_add.reserve_a_amount, after_add.reserve_b_amount),
            (128_270_036_202_510, 557_928_852_557)
        );
    });
    decoded(&read(tx::TWO_POOLS_ONE_PAIR), |d, _| {
        let stated: Vec<_> = d
            .legs()
            .iter()
            .map(|l| (l.pool, l.reserves_after))
            .collect();
        assert_eq!(
            stated,
            [
                (
                    Some(addr("9coDbwAB3nkGTs36HjiZGy3CeKB8w77MdRAiRjik4i2e")),
                    Some([111_893_785_414, 222_409_892_951_442])
                ),
                (
                    Some(addr("FjfJvMLfnHPdvWWEQXr9jWdind3wVjdPVEAKX17iJg2u")),
                    Some([2_441_373_488, 4_853_016_856_239])
                ),
            ]
        );
    });
    decoded(&read(tx::BESIDE_ANOTHER_VENUE), |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg");
        };
        assert_eq!(
            (leg.pool, leg.input.mint, leg.reserves_after),
            (
                Some(addr("CR8PiafmHWiMrhFV3e6CGFARB12uMtnUmnybtZ2TP2xW")),
                NATIVE_MINT,
                Some([358_736_740, 38_301_231_298])
            )
        );
    });
}

/// The data of the first `EvtSwap2` call in `buf`, past the event tag.
fn first_swap_event(buf: &mut TxBuf) -> &mut Vec<u8> {
    let program = buf.keys.iter().position(|k| *k == PROGRAM).unwrap() as u8;
    let call = buf
        .calls
        .iter_mut()
        .find(|c| {
            c.program == program
                && c.data.starts_with(&EVENT_TAG)
                && c.data.get(8..16) == Some(&discriminator::EVT_SWAP2[..])
        })
        .unwrap();
    &mut call.data
}

/// Where the two amounts the pool tracks after a swap sit in `EvtSwap2`'s
/// data, past the event tag and its discriminator.
const RESERVE_A_AT: usize = 16 + 164;
const RESERVE_B_AT: usize = 16 + 172;

/// **A pool that tracks no amounts states none**: an event that states
/// both at zero is a pool of the program's first layout, never a drained
/// one (a swap leaves its input's side above zero), and the leg says no
/// reserves; one side at zero is stated. Seen red with the check taken
/// away.
#[test]
fn a_pool_that_tracks_no_amounts_states_no_reserves() {
    let reserves = |a: u64, b: u64| {
        let mut buf = read(tx::SWAP2_PINNED_IN);
        let data = first_swap_event(&mut buf);
        data[RESERVE_A_AT..RESERVE_A_AT + 8].copy_from_slice(&a.to_le_bytes());
        data[RESERVE_B_AT..RESERVE_B_AT + 8].copy_from_slice(&b.to_le_bytes());
        decoded(&buf, |d, _| {
            assert_eq!(d.undecoded(), []);
            let [leg] = d.legs() else {
                panic!("one leg");
            };
            (leg.input.mint, leg.reserves_after)
        })
    };
    // SOL is the pool's token a here, and the input.
    let (input, as_recorded) = reserves(144_322_480_540, 866_115_936_435_879);
    assert_eq!(input, NATIVE_MINT);
    assert_eq!(as_recorded, Some([144_322_480_540, 866_115_936_435_879]));
    assert_eq!(reserves(0, 0).1, None);
    assert_eq!(reserves(5, 0).1, Some([5, 0]));
    assert_eq!(reserves(0, 7).1, Some([0, 7]));
}

/// **A swap between two tokens neither of which is a quote buys the
/// pool's token a where it reaches the trader**: the pool prices token a
/// in token b, and the instruction names it. 2,663.896313 `CWZ6Bs…` paid
/// for 28,457.458375 `EXUxec…` on `ASQstG…` is a buy of `EXUxec…`.
#[test]
fn a_swap_between_two_tokens_buys_the_pools_token_a() {
    decoded(&read(tx::TOKEN_FOR_TOKEN), |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg");
        };
        let (paid, bought) = (
            addr("CWZ6BsdnjkDVTGkmL6bGbJXXig6ceef12KvyGQW14cMt"),
            addr("EXUxecwg1wMMtDvTYZkJ8D2KxRKWE3joFEhvyEScTgan"),
        );
        assert_eq!(
            leg.pool,
            Some(addr("ASQstGzwYRPLBGbE8iW7JZEwgsVBiRYHkN6FWtjKoJhL"))
        );
        assert_eq!(leg.base, Some(bought));
        assert_eq!(
            (
                leg.input.mint,
                leg.input.atoms,
                leg.output.mint,
                leg.output.atoms
            ),
            (paid, 2_663_896_313, bought, 28_457_458_375)
        );
        let [trade] = d.trades() else {
            panic!("one trade");
        };
        assert_eq!(
            (trade.direction, trade.base.mint, trade.quote.mint),
            (Direction::Buy, bought, paid)
        );
    });
}

/// **A swap with its output pinned pays what it pinned**: the event's
/// first amount is the output, and what left the trader is no more than
/// the second.
#[test]
fn a_pinned_swap_pays_what_it_pinned() {
    decoded(&read(tx::SWAP2_PINNED_OUT), |d, tx| {
        let [leg] = d.legs() else {
            panic!("one leg");
        };
        let [e] = swap_events(d, tx, leg.at)[..] else {
            panic!("one event");
        };
        assert_eq!(e.swap_mode, 2);
        assert_eq!(leg.output.atoms, e.amount_0);
        assert!(leg.input.atoms <= e.amount_1);
        assert_eq!(
            (leg.input.atoms, leg.output.atoms),
            (327_847, 1_909_575_569)
        );
    });
}

/// **Liquidity is what moved between the owner's accounts and the pool**,
/// under the call: an add what left the owner (on `a44e16…` the mint
/// withholds, and the owner paid 5,190,678,427 for the 5,185,487,748 the
/// pool took in), a removal what reached it, a pool created what left its
/// payer, of each of the pool's two mints in its order; a fee claimed is
/// no liquidity and makes no record. A removal of a mint that withholds is
/// [`a_removal_of_a_mint_that_withholds_books_what_reached_the_owner`].
#[test]
fn liquidity_is_what_moved_between_the_owner_and_the_pool() {
    let mut seen = Vec::new();
    for name in [
        tx::ADD,
        tx::ZAP,
        tx::CLAIM_AND_REMOVE,
        tx::CREATE_WITH_CONFIG,
        tx::CREATE_CUSTOMIZABLE,
        tx::WITHHOLDING_CREATE,
        tx::CREATE_DYNAMIC,
    ] {
        decoded(&read(name), |d, tx| {
            assert_eq!(d.undecoded(), [], "{name}");
            for l in d.liquidities() {
                assert_eq!(l.program, PROGRAM);
                let out = l.change != Change::Remove;
                for side in l.sides.iter().flatten() {
                    let account = side.account.expect("the owner's account");
                    assert_eq!(
                        moved(d, tx, l.at, &side.mint, &account, out),
                        side.atoms,
                        "{name}: {:?} {:?}",
                        l.at,
                        l.change
                    );
                }
                seen.push((name[..12].to_string(), l.change));
            }
        });
    }
    assert_eq!(
        seen,
        [
            (tx::ADD[..12].to_string(), Change::Add),
            (tx::ZAP[..12].to_string(), Change::Add),
            (tx::ZAP[..12].to_string(), Change::Add),
            (tx::CLAIM_AND_REMOVE[..12].to_string(), Change::Remove),
            (tx::CREATE_WITH_CONFIG[..12].to_string(), Change::Open),
            (tx::CREATE_CUSTOMIZABLE[..12].to_string(), Change::Open),
            (tx::WITHHOLDING_CREATE[..12].to_string(), Change::Open),
            (tx::CREATE_DYNAMIC[..12].to_string(), Change::Open),
        ]
    );
}

/// **A removal of a mint that withholds books what reached the owner**:
/// the vault of token a sent 1,472,912,666 atoms, and the owner's account
/// rose by 1,465,548,102, what the event states reached it. Seen red on a
/// decoder that books a removal's `transfer_fee_included_token_a_amount`.
#[test]
fn a_removal_of_a_mint_that_withholds_books_what_reached_the_owner() {
    decoded(&read(tx::WITHHOLDING_REMOVAL), |d, tx| {
        let [l] = d.liquidities() else {
            panic!("one removal");
        };
        assert_eq!(l.change, Change::Remove);
        let a = l.sides[0].expect("token a");
        let account = a.account.unwrap();
        assert_eq!(moved(d, tx, l.at, &a.mint, &account, false), 1_472_912_666);
        let balance = tx
            .tokens
            .unwrap()
            .iter()
            .find(|b| tx.key(b.account) == Some(&account))
            .expect("the owner's account");
        let rose = balance.after.unwrap() - balance.before.unwrap_or(0);
        assert_eq!((a.atoms, rose), (1_465_548_102, 1_465_548_102));
    });
}

/// **A pool created with a mint that withholds books what left the
/// payer**: 400,000,000,000,000 of token a left the payer's account under
/// the create, and the pool took in 396,000,000,000,000 of it, as its
/// event states. Seen red on a create's sides read from what the pool
/// took in.
#[test]
fn a_pool_created_with_a_mint_that_withholds_books_what_left_the_payer() {
    decoded(&read(tx::WITHHOLDING_CREATE), |d, tx| {
        let [l] = d.liquidities() else {
            panic!("one create: {:?}", d.liquidities());
        };
        assert_eq!(l.change, Change::Open);
        let a = l.sides[0].expect("token a");
        let paid_from = a.account.expect("the payer's account");
        assert_eq!(a.atoms, 400_000_000_000_000);
        assert_eq!(
            moved(d, tx, l.at, &a.mint, &paid_from, true),
            400_000_000_000_000
        );
        let cx = d.cx(tx).unwrap();
        let e = cx
            .events(l.at)
            .find_map(|(_, data)| match Event::read(data) {
                Some(Ok(Event::Create(e))) => Some(e),
                _ => None,
            })
            .expect("its event");
        assert_eq!(
            (e.token_a_amount, e.total_amount_a),
            (396_000_000_000_000, 400_000_000_000_000)
        );
    });
}

/// `buf` with the `i`-th account of the first call of the program whose
/// layout is `layout` made the key at `key`.
fn with_account(buf: &TxBuf, layout: fn(Layout) -> bool, i: usize, key: u8) -> TxBuf {
    let mut b = buf.clone();
    let program = b.keys.iter().position(|k| *k == PROGRAM).unwrap() as u8;
    let call = b
        .calls
        .iter_mut()
        .find(|c| c.program == program && Layout::of(&c.data).is_some_and(layout))
        .unwrap();
    call.accounts[i] = key;
    b
}

/// The key of the token program in `buf`, which no event names as a
/// pool, a position, a mint or an owner.
fn unnamed(buf: &TxBuf) -> u8 {
    buf.keys
        .iter()
        .position(|k| *k == dad_decode::walk::TOKEN_PROGRAM)
        .unwrap() as u8
}

/// **An event is held to the instruction it was logged under**: where the
/// instruction names another pool, position, owner, mint, creator or payer
/// than its event, the call is `Layout` and nothing of it is kept; so is a
/// swap event whose way the input account's mint does not take, a second
/// swap event under one swap, an event under an instruction of no layout
/// here (a reward claim among them), one cut short, and one that names a
/// way of swapping the program does not write. Seen red on each check
/// taken away.
#[test]
fn every_event_is_held_to_its_instruction() {
    let swap = read(tx::PLAIN_SALE);
    let add = read(tx::ADD);
    let remove = read(tx::CLAIM_AND_REMOVE);
    let create = read(tx::CREATE_CUSTOMIZABLE);
    let is_swap = |l| l == Layout::Swap;
    let is_add = |l| l == Layout::Add;
    let is_remove = |l| l == Layout::Remove;
    let is_create = |l| matches!(l, Layout::Create { .. });
    let disc = |buf: &TxBuf, bytes: [u8; 8]| {
        let mut b = buf.clone();
        let program = b.keys.iter().position(|k| *k == PROGRAM).unwrap() as u8;
        let call = b
            .calls
            .iter_mut()
            .find(|c| c.program == program && Layout::of(&c.data) == Some(Layout::Swap))
            .unwrap();
        call.data[..8].copy_from_slice(&bytes);
        b
    };
    let mut cut = swap.clone();
    first_swap_event(&mut cut).truncate(16 + 179);
    let mut way = swap.clone();
    first_swap_event(&mut way)[16 + 32] = 2;
    // The way turned: the input account holds the other mint.
    let mut turned = swap.clone();
    let byte = &mut first_swap_event(&mut turned)[16 + 32];
    *byte = 1 - *byte;
    // The swap's event logged a second time, last of its instruction.
    let mut twice = swap.clone();
    let program = twice.keys.iter().position(|k| *k == PROGRAM).unwrap() as u8;
    let at = twice
        .calls
        .iter()
        .position(|c| {
            c.program == program
                && c.data.starts_with(&EVENT_TAG)
                && c.data.get(8..16) == Some(&discriminator::EVT_SWAP2[..])
        })
        .unwrap();
    let outer = twice.calls[at].outer;
    let last = twice.calls.iter().rposition(|c| c.outer == outer).unwrap();
    let mut again = twice.calls[at].clone();
    again.inner = twice.calls[last].inner.map(|i| i + 1);
    twice.calls.insert(last + 1, again);
    let cases: Vec<(&str, TxBuf)> = vec![
        (
            "a swap's pool",
            with_account(&swap, is_swap, 1, unnamed(&swap)),
        ),
        (
            "an add's pool",
            with_account(&add, is_add, 0, unnamed(&add)),
        ),
        (
            "an add's position",
            with_account(&add, is_add, 1, unnamed(&add)),
        ),
        (
            "an add's owner",
            with_account(&add, is_add, 9, unnamed(&add)),
        ),
        (
            "a removal's owner",
            with_account(&remove, is_remove, 10, unnamed(&remove)),
        ),
        ("a swap's way turned", turned),
        ("a swap's event logged twice", twice),
        (
            "a removal's pool",
            with_account(&remove, is_remove, 1, unnamed(&remove)),
        ),
        (
            "a removal's position",
            with_account(&remove, is_remove, 2, unnamed(&remove)),
        ),
        (
            "a create's pool",
            with_account(&create, is_create, 5, unnamed(&create)),
        ),
        (
            "a create's token a",
            with_account(&create, is_create, 7, unnamed(&create)),
        ),
        (
            "a create's token b",
            with_account(&create, is_create, 8, unnamed(&create)),
        ),
        (
            "a create's creator",
            with_account(&create, is_create, 0, unnamed(&create)),
        ),
        (
            "a create's payer",
            with_account(&create, is_create, 3, unnamed(&create)),
        ),
        (
            "a reward claimed",
            disc(&swap, sighash("global", "claim_reward")),
        ),
        (
            "a reward withdrawn",
            disc(&swap, sighash("global", "withdraw_ineligible_reward")),
        ),
        ("an event cut short", cut),
        ("a way the program does not write", way),
    ];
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
    // The same swap as `swap2` is read: one leg on its pool.
    decoded(&disc(&swap, instruction::SWAP2), |d, _| {
        let pools: Vec<_> = d.legs().iter().map(|l| l.pool).collect();
        assert_eq!(
            pools,
            [Some(addr("EdJ2ncBiXJfJAVBkf2Tr4qteC2u8ZxQv4vdQmgBYskiv"))]
        );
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
