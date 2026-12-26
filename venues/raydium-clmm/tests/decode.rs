//! **What the decoder reads of Raydium CLMM's calls**, on transactions
//! mainnet ran (`tests/data/tx/`, each a `TxBuf` file named by its hash,
//! with the transaction's log lines, which hold the program's events), and
//! on those transactions changed where a proof needs what the chain never
//! wrote.

use std::path::Path;

use dad_decode::walk::NATIVE_MINT;
use dad_decode::{
    Address, CallAt, Change, Decode, Decoded, Decoders, FeeKind, Kind, Needs, Scratch, TxBuf,
    Undecoded,
};
use dad_venue::Venue;
use dad_venue_raydium_clmm::decode::{discriminator, Event, Layout, SwapEvent, DECODER};
use dad_venue_raydium_clmm::program::{instruction, PROGRAM};
use dad_venue_raydium_clmm::MODULE;

/// The files of the transactions read here: what each is.
mod tx {
    /// `swap`, under another program's call: a pool that takes its fee from
    /// the input.
    pub const SWAP: &str = "452e6995550b5e784299255e096e7864af77bd5729f1f9387db2409ffedb2ae4";
    /// `swap_v2` at the top level.
    pub const SWAP_V2: &str = "8d173f2eef505ac184a6f21469aaec6099dccd6e9e4bb3a7b95b9f25adae2b14";
    /// `swap_v2` on a pool that takes its fee in token 1 whichever way it
    /// swaps: of this swap, from its output.
    pub const FEE_ON_OUTPUT: &str =
        "6766c8e8de7591e7a04d6e1605c92d9ac6b198097b26fd0fe1e21b4700d1a98e";
    /// A sale of a Token-2022 coin that withholds a fee on its transfers.
    pub const WITHHELD_IN: &str =
        "def075191ef386dbf1ebdd5dd88b36674483e197c154f13d86433f466f3688c2";
    /// A buy of a Token-2022 coin that withholds a fee on its transfers.
    pub const WITHHELD_OUT: &str =
        "c163500c627122aadca3235a915d67c17a5b4033e0afa311cd68b2f6143e9766";
    /// A sale of a coin that withholds a fee, on a pool that takes its own
    /// fee from the output.
    pub const WITHHELD_IN_FEE_ON_OUTPUT: &str =
        "130fdc9cf99bfd52e567193095aec5f2b4d6bb85380072ca907f4b3b1142e9d8";
    /// `open_position_with_token22_nft`, `increase_liquidity_v2`, and
    /// `decrease_liquidity_v2` then `close_position`.
    pub const OPEN: &str = "fa2b19ed73e32cb7790834ed590f61f9a188cef94eb42a66e1d52a08de8c860d";
    pub const INCREASE: &str = "453aedb2a9687701339b3bc39241982891030beec5b04dea6f2427fa1f427ce1";
    pub const DECREASE: &str = "7d31a9de2e6259d01c024c2a5ea6d3a0bff982c3ec614e29d3c898df4f2f8598";
    /// `collect_protocol_fee`: the protocol's fees paid out of the vaults.
    pub const FEE_COLLECTION: &str =
        "6607e1d7a29b1e47bb56a638df2089f0fd09f26bcbee25265c04c682e91b8701";
    /// Two `swap_v2` on two pools of one pair under an aggregator's route.
    pub const TWO_POOLS: &str = "43d7f43f49a01163ee0b5144d99b3b60fdaa47060b7cf99ffcc65c26dab4ce5f";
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

/// The swap event `call` logged, as the decoder reads it.
fn event_at(d: &Decoded, tx: &dad_decode::Tx<'_>, call: CallAt) -> SwapEvent {
    let cx = d.cx(tx).expect("a read transaction");
    cx.log_data(call)
        .expect("the call's lines")
        .find_map(|p| match Event::read(p.bytes) {
            Some(Ok(Event::Swap(e))) => Some(e),
            _ => None,
        })
        .expect("a swap event")
}

/// The calls of the program, in the order they ran.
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

fn sighash(namespace: &str, name: &str) -> [u8; 8] {
    let digest = dad_wire::pda::sha256v(&[namespace.as_bytes(), b":", name.as_bytes()]);
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest[..8]);
    out
}

/// **Every discriminator the decoder reads is the hash of its name**, and
/// each instruction has the layout its accounts are read by; the program's
/// collections of fees and rewards, a pool's creation and a position's
/// closing have none.
#[test]
fn the_discriminators_are_the_hashes_of_their_names() {
    for (bytes, name) in [
        (discriminator::SWAP_ROUTER_BASE_IN, "swap_router_base_in"),
        (discriminator::OPEN_POSITION, "open_position"),
        (discriminator::OPEN_POSITION_V2, "open_position_v2"),
        (
            discriminator::OPEN_POSITION_WITH_TOKEN22_NFT,
            "open_position_with_token22_nft",
        ),
        (discriminator::INCREASE_LIQUIDITY, "increase_liquidity"),
        (
            discriminator::INCREASE_LIQUIDITY_V2,
            "increase_liquidity_v2",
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
        (discriminator::SWAP_EVENT, "SwapEvent"),
        (
            discriminator::CREATE_PERSONAL_POSITION_EVENT,
            "CreatePersonalPositionEvent",
        ),
        (
            discriminator::INCREASE_LIQUIDITY_EVENT,
            "IncreaseLiquidityEvent",
        ),
        (
            discriminator::DECREASE_LIQUIDITY_EVENT,
            "DecreaseLiquidityEvent",
        ),
        (
            discriminator::LIQUIDITY_CHANGE_EVENT,
            "LiquidityChangeEvent",
        ),
    ] {
        assert_eq!(bytes, sighash("event", name), "{name}");
    }
    for (data, layout) in [
        (instruction::SWAP, Layout::Swap { v2: false }),
        (instruction::SWAP_V2, Layout::Swap { v2: true }),
        (discriminator::SWAP_ROUTER_BASE_IN, Layout::Router),
        (
            discriminator::OPEN_POSITION,
            Layout::Open {
                pool: 5,
                mints: None,
            },
        ),
        (
            discriminator::OPEN_POSITION_V2,
            Layout::Open {
                pool: 5,
                mints: Some(20),
            },
        ),
        (
            discriminator::OPEN_POSITION_WITH_TOKEN22_NFT,
            Layout::Open {
                pool: 4,
                mints: Some(18),
            },
        ),
        (
            discriminator::INCREASE_LIQUIDITY,
            Layout::Increase { v2: false },
        ),
        (
            discriminator::INCREASE_LIQUIDITY_V2,
            Layout::Increase { v2: true },
        ),
        (
            discriminator::DECREASE_LIQUIDITY,
            Layout::Decrease { v2: false },
        ),
        (
            discriminator::DECREASE_LIQUIDITY_V2,
            Layout::Decrease { v2: true },
        ),
    ] {
        assert_eq!(Layout::of(&data), Some(layout));
    }
    for name in [
        "create_pool",
        "close_position",
        "collect_protocol_fee",
        "collect_fund_fee",
        "collect_remaining_rewards",
        "update_reward_infos",
    ] {
        assert_eq!(Layout::of(&sighash("global", name)), None, "{name}");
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

/// What `account` gained (`> 0`) or lost over the transaction, as its
/// token balances say; `None` where they list it on neither side.
fn change(tx: &dad_decode::Tx<'_>, account: &Address) -> Option<i128> {
    let b = tx
        .tokens?
        .iter()
        .find(|b| tx.key(b.account) == Some(account))?;
    Some(i128::from(b.after.unwrap_or(0)) - i128::from(b.before.unwrap_or(0)))
}

/// **Each swap's sides are what left the trader's account and what
/// reached it**: its input all that the token program took from the
/// account under the swap's call, its output what the program sent the
/// account less what the output's mint withheld of it, and, where the
/// account moved under no other call, each the account's own change over
/// the transaction. On every recorded swap: the sale of a coin that
/// withholds 687,652 of what left the trader, the buy of one that
/// withholds 6,723,899,946,771 of what the vault sent. Seen red on a
/// decoder that books the input as the vault received it, and on one that
/// books the output as the vault sent it.
#[test]
fn each_side_is_what_left_or_reached_the_traders_account() {
    let mut checked = 0;
    for name in every_file() {
        decoded(&read(&name), |d, tx| {
            assert_eq!(d.undecoded(), [], "{name}: every call read");
            let legs = d.legs();
            for leg in legs {
                let e = event_at(d, tx, leg.at);
                let (paid, got) = (&leg.input, &leg.output);
                let paid_from = paid.account.expect("the trader's account of the input");
                let got_into = got.account.expect("the trader's account of the output");
                assert_eq!(
                    moved(d, tx, leg.at, &paid.mint, &paid_from, true),
                    paid.atoms,
                    "{name}: paid"
                );
                let withheld = if e.zero_for_one {
                    e.transfer_fee_1
                } else {
                    e.transfer_fee_0
                };
                assert_eq!(
                    moved(d, tx, leg.at, &got.mint, &got_into, false) - withheld,
                    got.atoms,
                    "{name}: got"
                );
                // An account no other leg names moved by the leg alone.
                let alone = |a: &Address| {
                    legs.iter()
                        .filter(|l| l.input.account == Some(*a) || l.output.account == Some(*a))
                        .count()
                        == 1
                };
                if alone(&paid_from) {
                    if let Some(c) = change(tx, &paid_from) {
                        assert_eq!(c, -i128::from(paid.atoms), "{name}: the input's account");
                    }
                }
                if alone(&got_into) {
                    if let Some(c) = change(tx, &got_into) {
                        assert_eq!(c, i128::from(got.atoms), "{name}: the output's account");
                    }
                }
                checked += 1;
            }
        });
    }
    assert_eq!(checked, 9, "swaps checked");
    decoded(&read(tx::WITHHELD_IN), |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        assert_eq!(
            (leg.input.atoms, leg.output.atoms),
            (137_530_243, 1_885_537_605)
        );
        assert_eq!(leg.output.mint, NATIVE_MINT);
    });
    decoded(&read(tx::WITHHELD_OUT), |d, tx| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        let account = leg.output.account.expect("the trader's account");
        assert_eq!(
            (
                moved(d, tx, leg.at, &leg.output.mint, &account, false),
                leg.output.atoms
            ),
            (224_129_998_225_673, 217_406_098_278_902)
        );
    });
}

/// The fees of a leg as `(kind, mint, atoms)`.
fn fees(leg: &dad_decode::Leg) -> Vec<(FeeKind, Address, u64)> {
    leg.fees.iter().map(|f| (f.kind, f.mint, f.atoms)).collect()
}

/// **A swap's fee is its trade fee, in the mint the pool takes it in**:
/// the input's on a pool that takes it from every input, the output's on
/// one that takes it in token 1 whichever way, and in token 0 a sale of a
/// coin that withholds a fee. Seen red on the fee put in the input's mint
/// whatever mint the event states it in.
#[test]
fn a_swaps_fee_is_in_the_mint_the_pool_takes_it_in() {
    let usdc = addr("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
    let one = |name: &str| {
        let mut out = Vec::new();
        decoded(&read(name), |d, _| {
            let [leg] = d.legs() else {
                panic!("{name}: one leg: {:?}", d.legs());
            };
            out = fees(leg);
            out.push((FeeKind::Other, leg.input.mint, 0));
            out.push((FeeKind::Other, leg.output.mint, 0));
        });
        out
    };
    assert_eq!(
        one(tx::SWAP_V2)[..2],
        [(FeeKind::Lp, usdc, 800_300), (FeeKind::Other, usdc, 0)]
    );
    let f = one(tx::FEE_ON_OUTPUT);
    assert_eq!(f[0], (FeeKind::Lp, f[2].1, 2_448_143), "the output's mint");
    assert_eq!(f[2].1, usdc);
    let f = one(tx::WITHHELD_IN_FEE_ON_OUTPUT);
    assert_eq!(f[0], (FeeKind::Lp, f[2].1, 94_544), "the output's mint");
}

/// **A swap reads the same through either form, and the pool is the
/// event's**: `swap`, whose accounts name no mint, takes its mints from
/// the vaults' balances; a route split over two pools of one pair is two
/// legs, each on the pool its call names, whose outputs are what the
/// account received.
#[test]
fn every_swap_is_a_leg_on_its_pool() {
    decoded(&read(tx::SWAP), |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        assert_eq!(
            (leg.input.atoms, leg.output.atoms, leg.input.mint),
            (
                236_264_552,
                233_146_591_276,
                addr("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v")
            )
        );
        assert_eq!(leg.base, None);
        assert_eq!(leg.reserves_after, None);
    });
    decoded(&read(tx::TWO_POOLS), |d, tx| {
        let [a, b] = d.legs() else {
            panic!("two legs: {:?}", d.legs());
        };
        assert_ne!(a.pool, b.pool);
        for leg in [a, b] {
            let pool = tx
                .calls
                .iter()
                .find(|c| c.at() == leg.at)
                .and_then(|c| c.accounts.get(2))
                .and_then(|&k| tx.key(k))
                .copied();
            assert_eq!(leg.pool, pool);
        }
        assert_eq!((a.input.mint, a.output.mint), (b.input.mint, b.output.mint));
        assert_eq!((a.output.atoms + b.output.atoms), 3_488);
        let account = a.output.account.expect("an account");
        assert_eq!(change(tx, &account), Some(3_488));
    });
}

/// The liquidity records of `name` as `(change, [side atoms], owner)`.
fn liquidity(name: &str) -> Vec<(Change, [u64; 2], Address, Option<u64>)> {
    let mut out = Vec::new();
    decoded(&read(name), |d, _| {
        assert_eq!(d.undecoded(), [], "{name}: every call read");
        out = d
            .liquidities()
            .iter()
            .map(|l| {
                (
                    l.change,
                    l.sides.map(|s| s.expect("a side").atoms),
                    l.owner,
                    l.lp.map(|s| s.atoms),
                )
            })
            .collect();
    });
    out
}

/// **A position's liquidity is what moved of each mint**: opened, what
/// the payer's two accounts paid; increased, what the owner put in (the
/// account of the native mint it paid from closed, as the vault's change
/// says); decreased, what reached the owner, the position's earnings among
/// it, then the position closed with nothing more; and no record of the
/// protocol's fees collected. No record says a share of a mint. Seen red
/// on a decreased side that leaves out the earnings.
#[test]
fn a_positions_liquidity_is_what_moved_of_each_mint() {
    let open = liquidity(tx::OPEN);
    assert_eq!(open.len(), 1);
    assert_eq!(
        (open[0].0, open[0].1, open[0].3),
        (Change::Add, [0, 686_505_899], None)
    );
    let inc = liquidity(tx::INCREASE);
    assert_eq!((inc[0].0, inc[0].1), (Change::Add, [199_497, 19_261]));
    let dec = liquidity(tx::DECREASE);
    assert_eq!(dec.len(), 1);
    assert_eq!(
        (dec[0].0, dec[0].1),
        (Change::Remove, [0, 356_002_770 + 5_422_764])
    );
    assert_eq!(liquidity(tx::FEE_COLLECTION), []);
}

/// The lines of `buf` with the `n`-th `Program data:` line of the program
/// (counted from 0) replaced by `edit` of its payload.
fn edit_event(buf: &TxBuf, n: usize, mut edit: impl FnMut(&mut Vec<u8>)) -> TxBuf {
    use std::fmt::Write;
    let mut out = buf.clone();
    let logs = out.logs.as_mut().expect("lines");
    let mut seen = 0;
    for line in logs.iter_mut() {
        let Some(text) = line.strip_prefix("Program data: ") else {
            continue;
        };
        let mut bytes = decode64(text);
        let ours = [
            discriminator::SWAP_EVENT,
            discriminator::CREATE_PERSONAL_POSITION_EVENT,
            discriminator::INCREASE_LIQUIDITY_EVENT,
            discriminator::DECREASE_LIQUIDITY_EVENT,
        ]
        .iter()
        .any(|d| bytes.starts_with(d));
        if !ours {
            continue;
        }
        if seen == n {
            edit(&mut bytes);
            let mut text = String::from("Program data: ");
            let _ = write!(text, "{}", encode64(&bytes));
            *line = text;
        }
        seen += 1;
    }
    out
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn decode64(text: &str) -> Vec<u8> {
    let value = |c: u8| ALPHABET.iter().position(|&a| a == c).map(|v| v as u32);
    let mut out = Vec::new();
    let (mut acc, mut bits) = (0u32, 0);
    for c in text.bytes().filter(|&c| c != b'=') {
        acc = (acc << 6) | value(c).expect("base64");
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    out
}

fn encode64(bytes: &[u8]) -> String {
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
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The reasons `buf` gives for the program's calls it read nothing of.
fn refusals(buf: &TxBuf) -> Vec<Undecoded> {
    let mut out = Vec::new();
    decoded(buf, |d, _| {
        out = d.undecoded().iter().map(|(_, why)| *why).collect();
        assert!(d.legs().is_empty(), "nothing of a refused call is kept");
    });
    out
}

/// **An event that does not agree with its call is no record of it**: a
/// swap event that names another pool, another trader, or the other way;
/// one cut short; a call that logged none, or two. Each is `layout`, and
/// nothing of the call is kept. Seen red on a decoder that does not hold
/// the event's pool to the instruction's.
#[test]
fn an_event_that_does_not_agree_with_its_call_is_refused() {
    let buf = read(tx::SWAP_V2);
    let layout = vec![Undecoded::Layout];
    for (what, edit) in [
        ("another pool", 8usize),
        ("another trader", 8 + 32),
        ("another account", 8 + 64),
    ] {
        let b = edit_event(&buf, 0, |p| p[edit] ^= 1);
        assert_eq!(refusals(&b), layout, "{what}");
    }
    let b = edit_event(&buf, 0, |p| p[8 + 160] ^= 1);
    assert_eq!(refusals(&b), layout, "the other way");
    let b = edit_event(&buf, 0, |p| p.truncate(p.len() - 1));
    assert_eq!(refusals(&b), layout, "cut short");
    let b = edit_event(&buf, 0, |p| p[0] ^= 1);
    assert_eq!(refusals(&b), layout, "none");
    // Its line twice.
    let mut b = buf.clone();
    let logs = b.logs.as_mut().expect("lines");
    let at = logs
        .iter()
        .position(|l| l.starts_with("Program data: QMbN6C"))
        .expect("the swap's line");
    let line = logs[at].clone();
    logs.insert(at, line);
    assert_eq!(refusals(&b), layout, "two");
    let _ = program_calls(&buf);
}

/// **An event that ends at its tick is read, with no fee said**: what the
/// programs built from this one before it stated its fees write. One that
/// ends between the two is `layout`.
#[test]
fn an_event_that_states_no_fee_reads_without_one() {
    let buf = read(tx::SWAP_V2);
    let legs = |buf: &TxBuf| {
        let mut out = Vec::new();
        decoded(buf, |d, _| out = d.legs().to_vec());
        out
    };
    let [whole] = legs(&buf)[..] else {
        panic!("one leg");
    };
    assert!(!whole.fees.is_empty());
    let shorter = |by: usize| edit_event(&buf, 0, |p| p.truncate(205 + 16 - by));
    let [short] = legs(&shorter(16))[..] else {
        panic!("one leg");
    };
    assert!(short.fees.is_empty());
    let fees = whole.fees;
    assert_eq!(dad_decode::Leg { fees, ..short }, whole);
    for by in [1, 8, 15, 17] {
        assert_eq!(refusals(&shorter(by)), [Undecoded::Layout], "{by}");
    }
}

/// `buf` with the amount of the `n`-th token transfer under the program's
/// swap calls (counted from 0) changed by `by`.
fn edit_transfer(buf: &TxBuf, n: usize, by: i64) -> TxBuf {
    let mut out = buf.clone();
    let token = |k: u8| {
        let a = out.keys[k as usize].to_string();
        a == "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"
            || a == "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"
    };
    let i = (0..out.calls.len())
        .filter(|&i| out.calls[i].inner.is_some() && token(out.calls[i].program))
        .filter(|&i| matches!(out.calls[i].data.first(), Some(3 | 12)))
        .nth(n)
        .expect("a transfer");
    let data = &mut out.calls[i].data;
    let atoms = u64::from_le_bytes(data[1..9].try_into().expect("an amount"));
    data[1..9].copy_from_slice(&atoms.wrapping_add_signed(by).to_le_bytes());
    out
}

/// `buf` without its logs, the `n`-th token transfer under the program's
/// swap calls run twice.
fn twice(buf: &TxBuf, n: usize) -> TxBuf {
    let mut out = buf.clone();
    out.logs = None;
    let token = |k: u8| {
        let a = out.keys[k as usize].to_string();
        a == "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"
            || a == "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"
    };
    let i = (0..out.calls.len())
        .filter(|&i| out.calls[i].inner.is_some() && token(out.calls[i].program))
        .filter(|&i| matches!(out.calls[i].data.first(), Some(3 | 12)))
        .nth(n)
        .expect("a transfer");
    let copy = out.calls[i].clone();
    for c in out.calls[i + 1..].iter_mut() {
        if c.outer == copy.outer {
            c.inner = c.inner.map(|x| x + 1);
        }
    }
    let mut copy = copy;
    copy.inner = copy.inner.map(|x| x + 1);
    out.calls.insert(i + 1, copy);
    out
}

/// **A swap is held to what moved under its call**: what left the payer's
/// account is the event's input with what its mint withheld, what the
/// output's vault sent the event's output with what its mint withheld; one
/// atom more on either transfer is `unbalanced`, and nothing of the call
/// is kept. Without its lines, a third transfer under the call is
/// `unbalanced` too. Seen red on a decoder that reads the event alone, and
/// on one that passes a transfer it does not know over.
#[test]
fn a_swap_is_held_to_its_two_transfers() {
    for n in 0..2 {
        let b = twice(&read(tx::SWAP_V2), n);
        assert_eq!(
            refusals(&b),
            vec![Undecoded::Unbalanced],
            "transfer {n} twice"
        );
    }
    for name in [tx::SWAP_V2, tx::WITHHELD_IN, tx::WITHHELD_OUT] {
        let buf = read(name);
        for n in 0..2 {
            for by in [1, -1] {
                let b = edit_transfer(&buf, n, by);
                assert_eq!(
                    refusals(&b),
                    vec![Undecoded::Unbalanced],
                    "{name}: transfer {n} by {by}"
                );
            }
        }
    }
}

/// **A swap whose lines are not all there is read from its two
/// transfers**: on every recorded swap (top level, under another program,
/// both forms, the coins that withhold on either side, the route split
/// over two pools), without the logs and with them cut short, each leg is
/// the one its event gives, its fee left out: what left the payer, and
/// what reached it as the balances say the output's mint withheld. A route
/// of the program's own, a position opened, liquidity added or taken out
/// stay `needs` of the logs. Without the balances every call is `needs` of
/// them. Seen red on a swap without lines read as `needs` of the logs, and
/// on the output booked as the vault sent it.
#[test]
fn a_swap_without_its_lines_is_read_from_its_transfers() {
    let mut swaps = 0;
    for name in every_file() {
        let buf = read(&name);
        let mut with = Vec::new();
        decoded(&buf, |d, _| {
            with = d
                .legs()
                .iter()
                .map(|l| {
                    let mut l = *l;
                    l.fees = dad_decode::FeeList::new();
                    l
                })
                .collect();
        });
        let mut bare = buf.clone();
        bare.logs = None;
        let mut cut = buf.clone();
        if let Some(logs) = cut.logs.as_mut() {
            let first = logs
                .iter()
                .position(|l| l.starts_with(&format!("Program {PROGRAM} invoke")))
                .expect("the program's first line");
            logs.truncate(first + 1);
            logs.push("Log truncated".to_string());
        }
        for (what, b) in [("no logs", &bare), ("cut short", &cut)] {
            decoded(b, |d, _| {
                assert_eq!(d.legs(), &with[..], "{name}: {what}");
                let liquidity = d.liquidities().is_empty();
                assert!(liquidity, "{name}: {what}");
                for (_, why) in d.undecoded() {
                    assert_eq!(*why, Undecoded::Needs(Needs::LOGS), "{name}: {what}");
                }
            });
        }
        swaps += with.len();
        let mut none = buf.clone();
        none.tokens = None;
        decoded(&none, |d, _| {
            assert!(d.legs().is_empty(), "{name}");
            for (_, why) in d.undecoded() {
                assert_eq!(*why, Undecoded::Needs(Needs::TOKENS), "{name}");
            }
        });
    }
    assert_eq!(swaps, 9);
    let mut bare = read(tx::WITHHELD_OUT);
    bare.logs = None;
    decoded(&bare, |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        assert_eq!(leg.output.atoms, 217_406_098_278_902);
        assert!(leg.fees.is_empty());
    });
}

/// **No bytes make the decoder panic**: every recorded event, each byte
/// changed to every value and each length cut, reads or is refused.
#[test]
fn no_bytes_make_it_panic() {
    for name in every_file() {
        let buf = read(&name);
        let mut events = 0;
        while events < 4 {
            let mut len = 0;
            let _ = edit_event(&buf, events, |p| len = p.len());
            if len == 0 {
                break;
            }
            for at in (0..len).step_by(7) {
                for v in [0u8, 1, 2, 0x7f, 0xff] {
                    let b = edit_event(&buf, events, |p| p[at] = v);
                    decoded(&b, |_, _| {});
                }
                let b = edit_event(&buf, events, |p| p.truncate(at));
                decoded(&b, |_, _| {});
            }
            events += 1;
        }
    }
}

/// **A swap without its lines whose output reached an account the
/// transaction opened and closed is read**: no balance names that account,
/// so it held nothing before or after, and what is left of what reached it
/// is what the mint withheld (`5XTqdeHX…`, mainnet, its lines not kept: the
/// vault sent 35,757,924 of a Token-2022 coin that withholds 0.5% of a
/// transfer, 35,579,134 went on out of the account, to a launch curve and
/// its fees, and the account was closed: 178,790 withheld there). Without the
/// transaction's balances it stays `needs` of them. Seen red on the account
/// with no balance read as `needs` of the balances.
#[test]
fn an_output_into_an_account_opened_and_closed_is_what_reached_it() {
    let name = "2e82060ff4144fbcb9042a453e6ba6ca55d30073abe9da6c9de86e70dd7ac30e";
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/tx-closed");
    let bytes = std::fs::read(dir.join(format!("{name}.dadtx"))).expect("a recorded transaction");
    let buf = TxBuf::named(name, &bytes).expect("a file named by its hash");
    assert!(buf.logs.as_ref().is_none_or(|l| l.is_empty()));
    decoded(&buf, |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?} {:?}", d.legs(), d.undecoded());
        };
        assert_eq!(leg.input.mint, NATIVE_MINT);
        assert_eq!(leg.input.atoms, 495_000_000);
        assert_eq!(
            leg.output.mint,
            addr("GTA6ot7gjnojk8WwAoxKrqDkrLtCPtSfzAikk6zu2koH")
        );
        assert_eq!(leg.output.atoms, 35_579_134);
    });
    let mut none = buf;
    none.tokens = None;
    decoded(&none, |d, _| {
        assert!(d.legs().is_empty());
        for (_, why) in d.undecoded() {
            assert_eq!(*why, Undecoded::Needs(Needs::TOKENS));
        }
    });
}
