//! **What the decoder reads of Meteora DLMM's swaps and liquidity**, on
//! transactions mainnet ran (`tests/data/tx/` and, those that name other
//! modules, `conformance/transactions/meteora-dlmm/`, each a `TxBuf` file
//! named by its hash, recorded with their log lines and token balances), and on those transactions changed byte
//! by byte where a proof needs bytes the chain never wrote.

use std::path::{Path, PathBuf};

use dad_decode::walk::{EVENT_TAG, NATIVE_MINT};
use dad_decode::{
    Address, CallAt, Change, Decode, Decoded, Decoders, FeeKind, Kind, Leg, Needs, Scratch, TxBuf,
    Undecoded,
};
use dad_venue::Venue;
use dad_venue_meteora_dlmm::decode::{at, discriminator, is_swap, SwapEvent, DECODER};
use dad_venue_meteora_dlmm::program::{instruction, EVENT_AUTHORITY, PROGRAM, SWAP_EVENT};
use dad_venue_meteora_dlmm::MODULE;

/// The files of the transactions read here: what each is.
mod tx {
    /// `swap2`, X in (a Token-2022 coin) for USDC, at the top of a bot's
    /// instruction; no host: the fee's mint is not said.
    pub const SWAP2_X_IN: &str = "0cff6d83563b2076c6211819cbce37dd26cd1a98e04e055f4870af7e3ccdcf1d";
    /// `swap`, Y in, inside a route of another program that moves more
    /// tokens around it: fees 114, of which 11 the protocol's.
    pub const SWAP_Y_IN_ROUTED: &str =
        "feaa43b4c1e09d5b106cf4e6a962646a8fc85df992dcc4e0368c1a37c9ae1f95";
    /// `swap2` whose host is the trader's own account of the input: 904,081
    /// lamports of wrapped SOL back from the input's reserve.
    pub const HOST_INTO_INPUT: &str =
        "252874760e8705a54bb170dfda8a65ddc31e36a1789454b7571d608699622621";
    /// `swap2` on a pair that takes its fee in Y, X in: the host's 88,989
    /// lamports of the output paid into the trader's account of the output.
    pub const HOST_INTO_OUTPUT: &str =
        "168080bfc61f120a8e39b23a6626e9e7d3f813d8d58bf326aef86c8a0e8eca90";
    /// `swap2` whose host is a third account: 594 lamports.
    pub const HOST_ELSEWHERE: &str =
        "1aab0ba91a88b5454ae1b946a5ab0071bc5f42afdbd7f848996e65b47916d147";
    /// A swap whose output is a Token-2022 coin that withholds 0.2% of a
    /// transfer: 456,241 of the 228,120,256 the reserve sent.
    pub const WITHHELD: &str = "9a3e00ec0f2b4c18ea7e3bfa8cd2b820f0b6057f76ca8418cd3fa75dcdc3045c";
    /// `swap_exact_out2`: the output pinned.
    pub const EXACT_OUT2: &str = "7bc878ad9516d5efc3cb68ca24da7767ecf53b5929a373374813937f6d618a05";
    /// A bot's liquidity moved on one pair: two `remove_liquidity_by_range2`
    /// then two `add_liquidity2`, each logging its event, and no swap.
    pub const ADD_LIQUIDITY: &str =
        "376c88c2e5ae927205882572907cd5e093d6f18d1f3b91cf4da31d496d97e16b";
    /// `add_liquidity_one_side`: 487,608,747 lamports of wrapped SOL into X.
    pub const ONE_SIDE: &str = "f21fc2e4984f97919e804e1c2acc880a1addaf7b5ccc49c226644390b4122c78";
    /// `rebalance_liquidity`, which logs no `AddLiquidity`: X and Y put in.
    pub const REBALANCE: &str = "4f99ac0c1193ebfea4fd7a2be2ff5dbd43323da1ff20ec68683cf051819909c8";
    /// `swap2` whose output is a Token-2022 coin received into an account
    /// the transaction opened and closed (no balance names it), then sent
    /// on whole to another pool: nothing withheld; its host the trader's
    /// account of the input.
    pub const OPENED_AND_CLOSED: &str =
        "a6fbffac50d0073c3de0208ba127b871d79a64e18a324e1b92f3592f323eac92";
    /// `swap2` whose output is a Token-2022 coin that withholds 3%, into an
    /// account another pool's swap paid the same coin into: what was
    /// withheld of each no line says.
    pub const TWO_INTO_ONE: &str =
        "5f5efbfd59eeaad12cf20fac9630528ede4b287614b828ba3be01ea4217fd204";
}

/// Where the recorded transactions are: the module's own, and those that
/// name other modules.
fn transaction_dirs() -> [PathBuf; 2] {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    [
        root.join("tests/data/tx"),
        root.join("../../conformance/transactions/meteora-dlmm"),
    ]
}

fn addr(s: &str) -> Address {
    s.parse().expect("an address")
}

fn read(name: &str) -> TxBuf {
    let file = format!("{name}.dadtx");
    let path = transaction_dirs()
        .into_iter()
        .map(|dir| dir.join(&file))
        .find(|p| p.is_file())
        .expect("a recorded transaction");
    let bytes = std::fs::read(path).expect("a recorded transaction");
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

/// Every recorded transaction, by its file's name.
fn every_file() -> Vec<String> {
    let mut names: Vec<String> = transaction_dirs()
        .iter()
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

/// The program's key among the transaction's keys.
fn program_key(buf: &TxBuf) -> u8 {
    buf.keys
        .iter()
        .position(|k| *k == PROGRAM)
        .expect("the program among the keys") as u8
}

/// The places of the program's swap calls, in the order they ran.
fn swap_calls(buf: &TxBuf) -> Vec<usize> {
    let program = program_key(buf);
    (0..buf.calls.len())
        .filter(|&i| buf.calls[i].program == program && is_swap(&buf.calls[i].data))
        .collect()
}

/// The places of the program's `Swap` events.
fn swap_events(buf: &TxBuf) -> Vec<usize> {
    let program = program_key(buf);
    (0..buf.calls.len())
        .filter(|&i| {
            let c = &buf.calls[i];
            c.program == program
                && c.data.get(..8) == Some(&EVENT_TAG[..])
                && c.data.get(8..16) == Some(&SWAP_EVENT[..])
        })
        .collect()
}

/// The places of the program's `Swap2Evt` events.
fn split_events(buf: &TxBuf) -> Vec<usize> {
    let program = program_key(buf);
    (0..buf.calls.len())
        .filter(|&i| {
            let c = &buf.calls[i];
            c.program == program
                && c.data.get(..8) == Some(&EVENT_TAG[..])
                && c.data.get(8..16) == Some(&discriminator::SWAP2_EVT[..])
        })
        .collect()
}

fn at_of(buf: &TxBuf, i: usize) -> CallAt {
    CallAt {
        outer: buf.calls[i].outer,
        inner: buf.calls[i].inner,
    }
}

/// The event of `buf`'s `k`-th `Swap` event call.
fn event(buf: &TxBuf, k: usize) -> SwapEvent {
    let i = swap_events(buf)[k];
    SwapEvent::read(&buf.calls[i].data[8..])
        .expect("a swap event")
        .expect("one that reads")
}

/// The address the `i`-th account of call `call` names.
fn account(buf: &TxBuf, call: usize, i: usize) -> Address {
    buf.keys[buf.calls[call].accounts[i] as usize]
}

/// The one leg of `buf`, read with no call undecoded.
fn one_leg(buf: &TxBuf) -> Leg {
    let mut leg = None;
    decoded(buf, |d, _| {
        assert_eq!(d.undecoded(), [], "every call read");
        let [l] = d.legs() else {
            panic!("one leg, read {:?}", d.legs());
        };
        leg = Some(*l);
    });
    leg.expect("a leg")
}

fn fees(leg: &Leg) -> Vec<(FeeKind, Address, u64, Option<Address>)> {
    leg.fees
        .iter()
        .map(|f| (f.kind, f.mint, f.atoms, f.recipient))
        .collect()
}

/// **The decoder is the module's venue**: its names and program are the
/// module's `Info`'s, and the program's event authority never trades.
#[test]
fn the_decoder_is_the_modules_venue() {
    let (identity, info) = (DECODER.identity(), MODULE.info());
    assert_eq!(
        (identity.name, identity.label, identity.aliases),
        (info.name, info.label, info.aliases)
    );
    assert_eq!(identity.programs, [info.program]);
    assert_eq!(identity.kind, Kind::Venue);
    assert_eq!(identity.never_traders, [EVENT_AUTHORITY]);
    assert_eq!(DECODER.needs(), Needs::TOKENS);
}

fn sighash(namespace: &str, name: &str) -> [u8; 8] {
    let digest = dad_wire::pda::sha256v(&[namespace.as_bytes(), b":", name.as_bytes()]);
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest[..8]);
    out
}

/// **Every discriminator the decoder reads is the hash of its name**, the
/// six swaps are swaps, and the program's other instructions are not.
#[test]
fn the_discriminators_are_the_hashes_of_their_names() {
    assert_eq!(
        discriminator::SWAP_WITH_PRICE_IMPACT,
        sighash("global", "swap_with_price_impact")
    );
    assert_eq!(
        discriminator::SWAP_WITH_PRICE_IMPACT2,
        sighash("global", "swap_with_price_impact2")
    );
    assert_eq!(SWAP_EVENT, sighash("event", "Swap"));
    assert_eq!(discriminator::SWAP2_EVT, sighash("event", "Swap2Evt"));
    for name in [
        "swap",
        "swap2",
        "swap_exact_out",
        "swap_exact_out2",
        "swap_with_price_impact",
        "swap_with_price_impact2",
    ] {
        assert!(is_swap(&sighash("global", name)), "{name}");
    }
    assert!(is_swap(&instruction::SWAP2));
    for name in [
        "add_liquidity2",
        "remove_liquidity_by_range2",
        "claim_fee2",
        "rebalance_liquidity",
        "place_limit_order",
        "initialize_bin_array",
    ] {
        assert!(!is_swap(&sighash("global", name)), "{name}");
    }
    assert!(!is_swap(&instruction::SWAP2[..7]));
}

/// **Each swap of every recorded transaction is one leg of its event**:
/// on the instruction's pair, by its `user`, X its base, its input what
/// the event says came in from the trader's input account, its output what
/// the event says went out into its output account (less what the mint
/// withheld, on the one file whose output withholds), each with the
/// account the instruction names; one leg a swap, in the order they ran,
/// and nothing undecoded.
#[test]
fn every_swap_is_one_leg_of_its_event() {
    let mut swaps = 0;
    for name in every_file() {
        if name == tx::TWO_INTO_ONE {
            continue;
        }
        let buf = read(&name);
        let calls = swap_calls(&buf);
        decoded(&buf, |d, _| {
            assert_eq!(d.undecoded(), [], "{name}");
            assert_eq!(d.legs().len(), calls.len(), "{name}");
            for (k, (leg, &call)) in d.legs().iter().zip(&calls).enumerate() {
                let e = event(&buf, k);
                let what = format!("{name} swap {k}");
                assert_eq!(leg.at, at_of(&buf, call), "{what}");
                assert_eq!(leg.program, PROGRAM, "{what}");
                assert_eq!(leg.pool, Some(account(&buf, call, at::PAIR)), "{what}");
                assert_eq!(leg.trader, account(&buf, call, at::USER), "{what}");
                assert_eq!(leg.base, Some(account(&buf, call, at::MINT_X)), "{what}");
                let (x, y) = (
                    account(&buf, call, at::MINT_X),
                    account(&buf, call, at::MINT_Y),
                );
                let (i, o) = if e.swap_for_y { (x, y) } else { (y, x) };
                assert_eq!((leg.input.mint, leg.output.mint), (i, o), "{what}");
                assert_eq!(leg.input.atoms, e.amount_in, "{what}");
                let kept = if name == tx::WITHHELD { 456_241 } else { 0 };
                assert_eq!(leg.output.atoms, e.amount_out - kept, "{what}");
                assert_eq!(
                    leg.input.account,
                    Some(account(&buf, call, at::USER_IN)),
                    "{what}"
                );
                assert_eq!(
                    leg.output.account,
                    Some(account(&buf, call, at::USER_OUT)),
                    "{what}"
                );
                assert_eq!(leg.reserves_after, None, "{what}");
                swaps += 1;
            }
        });
    }
    assert_eq!(swaps, 9);
    // The output pinned is read as the others are.
    let buf = read(tx::EXACT_OUT2);
    let [call] = swap_calls(&buf)[..] else {
        panic!("one swap");
    };
    assert_eq!(buf.calls[call].data[..8], instruction::SWAP_EXACT_OUT2);
}

/// **A host's fee is a fee, wherever it is paid**: into the trader's own
/// account of the input it is no smaller input, into its account of the
/// output no larger output, and into a third account the same; its mint
/// is the one the host was paid in, the whole fee less the protocol's and
/// the host's the liquidity providers'.
#[test]
fn a_hosts_fee_is_a_fee_wherever_it_is_paid() {
    let wsol = NATIVE_MINT;
    let buf = read(tx::HOST_INTO_INPUT);
    let leg = one_leg(&buf);
    let call = swap_calls(&buf)[0];
    assert_eq!(leg.input.mint, wsol);
    assert_eq!(leg.input.atoms, 22_602_005_668);
    assert_eq!(leg.output.atoms, 1_033_673_058);
    let host = account(&buf, call, at::HOST);
    assert_eq!(host, account(&buf, call, at::USER_IN));
    assert_eq!(
        fees(&leg),
        [
            (FeeKind::Lp, wsol, 45_204_057 - 3_616_324 - 904_081, None),
            (FeeKind::Protocol, wsol, 3_616_324, None),
            (FeeKind::Referral, wsol, 904_081, Some(host)),
        ]
    );

    let buf = read(tx::HOST_INTO_OUTPUT);
    let leg = one_leg(&buf);
    let call = swap_calls(&buf)[0];
    let host = account(&buf, call, at::HOST);
    assert_eq!(host, account(&buf, call, at::USER_OUT));
    assert_eq!(leg.output.mint, wsol);
    assert_eq!(leg.input.atoms, 9_653_555_012);
    assert_eq!(leg.output.atoms, 437_183_431);
    assert_eq!(
        fees(&leg),
        [
            (FeeKind::Lp, wsol, 4_449_452 - 355_956 - 88_989, None),
            (FeeKind::Protocol, wsol, 355_956, None),
            (FeeKind::Referral, wsol, 88_989, Some(host)),
        ]
    );

    let buf = read(tx::HOST_ELSEWHERE);
    let leg = one_leg(&buf);
    let call = swap_calls(&buf)[0];
    let host = account(&buf, call, at::HOST);
    assert_ne!(host, account(&buf, call, at::USER_IN));
    assert_ne!(host, account(&buf, call, at::USER_OUT));
    assert_eq!(
        (leg.input.mint, leg.input.atoms, leg.output.atoms),
        (wsol, 29_700_000, 10_536)
    );
    assert_eq!(
        fees(&leg),
        [
            (FeeKind::Lp, wsol, 29_700 - 2_376 - 594, None),
            (FeeKind::Protocol, wsol, 2_376, None),
            (FeeKind::Referral, wsol, 594, Some(host)),
        ]
    );
}

/// **The fee is in the mint the program says**: of the input on a pair
/// that takes it there (X in, `SWAP2_X_IN`; Y in, `SWAP_Y_IN_ROUTED`), in Y
/// with X in on a pair that takes it always in Y (`HOST_INTO_OUTPUT`,
/// above); and with no `Swap2Evt` the leg states none.
#[test]
fn the_fee_is_in_the_mint_the_program_says() {
    let buf = read(tx::SWAP2_X_IN);
    let leg = one_leg(&buf);
    assert!(event(&buf, 0).swap_for_y);
    assert_eq!(fees(&leg), [(FeeKind::Lp, leg.input.mint, 2, None)]);
    let buf = read(tx::SWAP_Y_IN_ROUTED);
    let leg = one_leg(&buf);
    assert!(!event(&buf, 0).swap_for_y);
    assert_eq!(
        fees(&leg),
        [
            (FeeKind::Lp, leg.input.mint, 103, None),
            (FeeKind::Protocol, leg.input.mint, 11, None),
        ]
    );
    let (legs, undecoded) = changed(tx::SWAP_Y_IN_ROUTED, |b| {
        let i = split_events(b)[0];
        b.calls[i].data[8] ^= 0xff;
    });
    assert_eq!((legs, undecoded), (1, vec![]));
    let buf = {
        let mut b = read(tx::SWAP_Y_IN_ROUTED);
        let i = split_events(&b)[0];
        b.calls[i].data[8] ^= 0xff;
        b
    };
    assert!(one_leg(&buf).fees.is_empty());
}

/// **What a Token-2022 mint withheld of the output is not the trader's**:
/// the account it reached gained 0.2% less than the reserve sent.
#[test]
fn what_a_mint_withheld_of_the_output_did_not_reach_the_trader() {
    let buf = read(tx::WITHHELD);
    let leg = one_leg(&buf);
    let e = event(&buf, 0);
    assert_eq!(e.amount_out, 228_120_256);
    assert_eq!(leg.output.atoms, 228_120_256 - 456_241);
}

/// The liquidity records of `name`, each `(change, owner, [atoms of X, of
/// Y])`, a side the record does not have `None`; and what was undecoded.
type Records = Vec<(Change, Address, [Option<u64>; 2])>;

fn liquidity(name: &str) -> (Records, Vec<Undecoded>) {
    let mut out = (Vec::new(), Vec::new());
    decoded(&read(name), |d, _| {
        assert!(d.legs().is_empty(), "{name}: no swap");
        out = (
            d.liquidities()
                .iter()
                .map(|l| (l.change, l.owner, l.sides.map(|s| s.map(|s| s.atoms))))
                .collect(),
            d.undecoded().iter().map(|(_, u)| *u).collect(),
        );
    });
    out
}

/// **Liquidity is what its event says moved, held to the reserves**: a
/// bot's two removals then two additions on one pair, each the
/// `RemoveLiquidity` or `AddLiquidity` event of its call, of the event's
/// owner, X and Y the pair's mints; liquidity put in of one mint, the side
/// its event's one amount says (X here), the other none; a rebalance,
/// which logs neither event, what moved into the reserves. Each the
/// position's, with no share of a mint. Seen red on the event's amounts
/// read in the other order.
#[test]
fn liquidity_is_what_its_event_says_moved() {
    let bot = addr("JAsohesrwsTHYJNFk7quuW7zkL2xUcfrXGNNFdhDFVRD");
    assert_eq!(
        liquidity(tx::ADD_LIQUIDITY),
        (
            vec![
                (Change::Remove, bot, [Some(18_827_823), Some(0)]),
                (Change::Remove, bot, [Some(93_903_705), Some(0)]),
                (Change::Add, bot, [Some(0), Some(1_392_740)]),
                (Change::Add, bot, [Some(93_903_700), Some(0)]),
            ],
            vec![]
        )
    );
    let owner = addr("6iUms8D5nerqg2SMxsALJ52facnUHjJpQgNG8pvjPiG5");
    assert_eq!(
        liquidity(tx::ONE_SIDE),
        (
            vec![(Change::Add, owner, [Some(487_608_747), None])],
            vec![]
        )
    );
    // The same, had its one amount been Y's: the side is Y.
    let mut buf = read(tx::ONE_SIDE);
    let i = liquidity_events(&buf)[0];
    let x: [u8; 8] = buf.calls[i].data[16 + 96..16 + 104]
        .try_into()
        .expect("X's amount");
    buf.calls[i].data[16 + 96..16 + 104].copy_from_slice(&[0; 8]);
    buf.calls[i].data[16 + 104..16 + 112].copy_from_slice(&x);
    decoded(&buf, |d, _| {
        let sides: Vec<_> = d
            .liquidities()
            .iter()
            .map(|l| l.sides.map(|s| s.map(|s| s.atoms)))
            .collect();
        assert_eq!(sides, [[None, Some(487_608_747)]]);
    });
    let owner = addr("BHkd8xD5jBM9nSHgcNcfj3hbHs5kHANzjVcDiiefsaPQ");
    assert_eq!(
        liquidity(tx::REBALANCE),
        (
            vec![(
                Change::Add,
                owner,
                [Some(20_949_075_897), Some(222_896_262)]
            )],
            vec![]
        )
    );
    decoded(&read(tx::ADD_LIQUIDITY), |d, tx| {
        for l in d.liquidities() {
            assert_eq!(l.lp, None);
            assert_eq!(l.pool, addr("5rCf1DM8LjKTw4YqhnoLcngyZYeNnQqztScTogYHAS6"));
            let mints = l.sides.map(|s| s.map(|s| s.mint));
            assert_eq!(
                mints,
                [
                    Some(NATIVE_MINT),
                    Some(addr("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"))
                ]
            );
            let _ = tx;
        }
    });
}

/// The places of the program's liquidity events.
fn liquidity_events(buf: &TxBuf) -> Vec<usize> {
    let program = program_key(buf);
    (0..buf.calls.len())
        .filter(|&i| {
            let c = &buf.calls[i];
            c.program == program
                && c.data.get(..8) == Some(&EVENT_TAG[..])
                && [
                    discriminator::ADD_LIQUIDITY_EVENT,
                    discriminator::REMOVE_LIQUIDITY_EVENT,
                ]
                .iter()
                .any(|d| c.data.get(8..16) == Some(&d[..]))
        })
        .collect()
}

/// **A liquidity event that does not agree with what moved is not read**:
/// one atom more of X or of Y than the reserve moved is `Unbalanced` (of
/// liquidity put in of one mint, an amount of the other `Layout`), another
/// pair `Layout`, an event cut short `Layout`; nothing of the call
/// is kept, and the other calls' records stand. Seen red on a decoder that
/// reads the event alone.
#[test]
fn a_liquidity_event_that_does_not_agree_is_not_read() {
    // The event's call data: its tag, its discriminator, the pair, the
    // owner, the position, then X's amount and Y's.
    const PAIR: usize = 16;
    const X: usize = 16 + 96;
    const Y: usize = 16 + 104;
    for name in [tx::ADD_LIQUIDITY, tx::ONE_SIDE] {
        let n = liquidity(name).0.len();
        // Of one mint, an amount of the other is no layout of its.
        let other = if name == tx::ONE_SIDE {
            Undecoded::Layout
        } else {
            Undecoded::Unbalanced
        };
        for (what, at, why) in [
            ("X", X, Undecoded::Unbalanced),
            ("Y", Y, other),
            ("pair", PAIR, Undecoded::Layout),
        ] {
            let mut buf = read(name);
            let i = liquidity_events(&buf)[0];
            buf.calls[i].data[at] ^= 1;
            decoded(&buf, |d, _| {
                assert_eq!(
                    d.undecoded().iter().map(|(_, u)| *u).collect::<Vec<_>>(),
                    [why],
                    "{name}: {what}"
                );
                assert_eq!(d.liquidities().len(), n - 1, "{name}: {what}");
            });
        }
        let mut buf = read(name);
        let i = liquidity_events(&buf)[0];
        buf.calls[i].data.truncate(Y);
        decoded(&buf, |d, _| {
            let undecoded: Vec<_> = d.undecoded().iter().map(|(_, u)| *u).collect();
            assert_eq!(undecoded, [Undecoded::Layout], "{name}: cut short");
        });
    }
}

/// **A coin's account the transaction opened and closed held nothing
/// back**: the output reached an account no balance names, which sent it
/// all on, so the mint withheld nothing of the swap (24,094,503,039 sent,
/// all of it the trader's). Where some was withheld in an account no
/// balance names, of a transaction that lists its balances, that account
/// held nothing before or after (it was opened and closed there): what is
/// left of what reached it is what the mint withheld, as the concentrated
/// pools' decoder reads it. Where an account of a coin that
/// withholds took that swap's output and another swap's, the mint's rate
/// is the one whose fee on each, rounded up, adds up to what it withheld,
/// and the swap's is its fee at that rate (seen red on the guard that read
/// it as `Unbalanced`). Without the balances
/// every call is `needs` of them. Seen red on an account no balance names
/// read as `Unbalanced`, and on one of a transaction that lists balances
/// read as `needs` of them.
#[test]
fn what_was_withheld_is_read_where_the_balances_say_it() {
    let leg = one_leg(&read(tx::OPENED_AND_CLOSED));
    assert_eq!(leg.output.atoms, 24_094_503_039);
    assert_eq!(
        (leg.input.atoms, fees(&leg)[2].2),
        (101_151_647, 135_290),
        "the host's fee into the trader's account of the input"
    );
    // Two moves into one account (83,670,442,178 from this pair and
    // 215,666,124,763 from another), 8,980,097,009 withheld: 3% of each,
    // rounded up, and this swap's 2,510,113,266 of it.
    let leg = one_leg(&read(tx::TWO_INTO_ONE));
    assert_eq!(leg.output.atoms, 83_670_442_178 - 2_510_113_266);
    // Withheld in an account no balance names, of a transaction that lists
    // balances: the account held nothing before or after, and what is left
    // of what reached it is what was withheld.
    let mut closed = read(tx::WITHHELD);
    let out = account(&closed, swap_calls(&closed)[0], at::USER_OUT);
    let kept = closed
        .tokens
        .as_ref()
        .expect("balances")
        .iter()
        .find(|t| closed.keys[t.account as usize] == out)
        .map(|t| t.after.unwrap_or(0) - t.before.unwrap_or(0))
        .expect("the output account's balance");
    let read_whole = one_leg(&closed).output.atoms;
    closed
        .tokens
        .as_mut()
        .expect("balances")
        .retain(|t| closed.keys[t.account as usize] != out);
    decoded(&closed, |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?} {:?}", d.legs(), d.undecoded());
        };
        // What the account kept is now read as withheld too.
        assert_eq!(leg.output.atoms, read_whole - kept);
    });
    for name in [tx::WITHHELD, tx::SWAP2_X_IN, tx::ADD_LIQUIDITY] {
        let (legs, undecoded) = changed(name, |b| b.tokens = None);
        assert_eq!(legs, 0, "{name}");
        assert!(!undecoded.is_empty(), "{name}");
        for why in undecoded {
            assert_eq!(why, Undecoded::Needs(Needs::TOKENS), "{name}");
        }
    }
}

/// Reads `buf` changed by `change`, and what was undecoded of the swap.
fn changed(name: &str, change: impl FnOnce(&mut TxBuf)) -> (usize, Vec<Undecoded>) {
    let mut buf = read(name);
    change(&mut buf);
    let mut out = (0, Vec::new());
    decoded(&buf, |d, _| {
        out = (
            d.legs().len(),
            d.undecoded().iter().map(|(_, u)| *u).collect(),
        );
    });
    out
}

/// Where the fields of a `Swap` event's call data are: its tag, its
/// discriminator, then the pair, the trader, two bins, the two amounts,
/// the way.
mod field {
    pub const PAIR: usize = 16;
    pub const FROM: usize = 48;
    pub const AMOUNT_IN: usize = 88;
    pub const AMOUNT_OUT: usize = 96;
    pub const SWAP_FOR_Y: usize = 104;
    pub const END: usize = 16 + 129;
}

/// **An event that does not agree with its swap is not read**: another
/// pair or trader, a way that is neither 0 nor 1, an event cut short or
/// gone, are `Layout`; another amount in or out, or the other way, are
/// `Unbalanced`; each with no leg kept. Changed bytes past the event's
/// last field read the same.
#[test]
fn an_event_that_does_not_agree_is_not_read() {
    let name = tx::SWAP_Y_IN_ROUTED;
    let ev = |b: &TxBuf| swap_events(b)[0];
    let flip = |at: usize| {
        move |b: &mut TxBuf| {
            let i = ev(b);
            b.calls[i].data[at] ^= 1;
        }
    };
    for (what, at, why) in [
        ("pair", field::PAIR, Undecoded::Layout),
        ("trader", field::FROM, Undecoded::Layout),
        ("amount in", field::AMOUNT_IN, Undecoded::Unbalanced),
        ("amount out", field::AMOUNT_OUT, Undecoded::Unbalanced),
        ("the way", field::SWAP_FOR_Y, Undecoded::Unbalanced),
    ] {
        assert_eq!(changed(name, flip(at)), (0, vec![why]), "{what}");
    }
    let way_two = |b: &mut TxBuf| {
        let i = ev(b);
        b.calls[i].data[field::SWAP_FOR_Y] = 2;
    };
    assert_eq!(changed(name, way_two), (0, vec![Undecoded::Layout]));
    let cut = |b: &mut TxBuf| {
        let i = ev(b);
        b.calls[i].data.truncate(field::END - 1);
    };
    assert_eq!(changed(name, cut), (0, vec![Undecoded::Layout]));
    let longer = |b: &mut TxBuf| {
        let i = ev(b);
        b.calls[i].data.extend_from_slice(&[7; 9]);
    };
    assert_eq!(changed(name, longer), (1, vec![]));
    // The fee's parts that do not add up to its whole, another host's
    // fee, another pair: `Layout`.
    for at in [129usize, 153, 16] {
        let off = move |b: &mut TxBuf| {
            let i = split_events(b)[0];
            b.calls[i].data[at] ^= 1;
        };
        assert_eq!(changed(name, off), (0, vec![Undecoded::Layout]), "{at}");
    }
    // The host's fee said to be in the other mint than it was paid in.
    let other_mint = |b: &mut TxBuf| {
        let i = split_events(b)[0];
        b.calls[i].data[162] ^= 1;
    };
    assert_eq!(
        changed(tx::HOST_INTO_OUTPUT, other_mint),
        (0, vec![Undecoded::Unbalanced])
    );
    // The event made another event: the swap logged none.
    let gone = |b: &mut TxBuf| {
        let i = ev(b);
        b.calls[i].data[8] ^= 0xff;
    };
    assert_eq!(changed(name, gone), (0, vec![Undecoded::Layout]));
}

/// **No change of a byte of the program's calls makes the decoder
/// panic**, and what it reads of a changed transaction is a leg a swap
/// at most.
#[test]
fn no_changed_byte_panics() {
    let mut runs = 0;
    for name in every_file() {
        let buf = read(&name);
        let program = program_key(&buf);
        let swaps = swap_calls(&buf).len();
        for i in (0..buf.calls.len()).filter(|&i| buf.calls[i].program == program) {
            for at in 0..buf.calls[i].data.len().min(200) {
                for v in [0u8, 1, 0xff] {
                    let mut b = buf.clone();
                    b.calls[i].data[at] = v;
                    let view = b.view();
                    let tx = view.tx();
                    let mut scratch = Scratch::default();
                    let d = decoders().decode(&tx, &mut scratch);
                    assert!(d.legs().len() <= swaps + 1, "{name} {i} {at}");
                    runs += 1;
                }
            }
        }
    }
    assert!(runs > 1_000, "{runs}");
}
