//! **What the decoder reads of Raydium AMM v4's calls**, on transactions
//! mainnet ran (`tests/data/tx/` and `conformance/transactions/`, each a
//! `TxBuf` file named by its hash, with the transaction's log lines and
//! token balances), and on those transactions changed byte by byte where a
//! proof needs bytes the chain never wrote.

use std::path::{Path, PathBuf};

use dad_decode::walk::NATIVE_MINT;
use dad_decode::{
    Address, CallAt, Change, Decode, Decoded, Decoders, Kind, Needs, Part, Scratch, TxBuf,
    Undecoded,
};
use dad_venue::Venue;
use dad_venue_raydium_v4::decode::{direction, log_type, Layout, RayLog, DECODER, RAY_LOG};
use dad_venue_raydium_v4::program::{instruction, AUTHORITY, PROGRAM};
use dad_venue_raydium_v4::MODULE;

/// The files of the transactions read here: what each is.
mod tx {
    /// `swap_base_in` of the first form, without the pool's target orders
    /// (17 accounts), at the top level: a sale of a coin for SOL on a pool
    /// whose vaults hold far more than it prices on.
    pub const BASE_IN: &str = "019cda46c951d5e79ff50e6e5549d588e765954ea6f850216b2949f69b791ba2";
    /// `swap_base_in` with the pool's target orders (18 accounts), the
    /// transaction's one instruction.
    pub const BASE_IN_TARGET_ORDERS: &str =
        "145f39d5f195e484fe1db300772ae1e873ec928e6a9698dec4b7aa79230ddd4e";
    /// `swap_base_out`, 18 accounts: a buy that pins the tokens it takes,
    /// on a pool whose coin is SOL and which owes nothing out of its
    /// vaults.
    pub const BASE_OUT: &str = "54162d93628b063ef1f7745aeb7fc86ff2114b03f0b29b687eeec0c37e8a26f5";
    /// `swap_base_in_v2` and `swap_base_out_v2`, eight accounts, at the
    /// top level.
    pub const BASE_IN_V2: &str = "07440fe86d054ea6b590ecfd0ded7fca9de03f0ece0fe9a4d902eb2af405514e";
    pub const BASE_OUT_V2: &str =
        "0140cc6a5e61b7ab980cd4637a2b5ee7831920d9b4ad685d012864dc36618c69";
    /// `swap_base_in_v2` called by a router's program, for the wallet
    /// it names: a sale of a token for SOL.
    pub const ROUTED: &str = "0670723988b6b4bededcef83781744ef1239e6ebb8dcb9d5f99ebeb1d0f94cf5";
    /// Two `swap_base_in_v2` on one pool (SOL and USDC) in one route,
    /// beside other venues' swaps (`conformance/transactions/`).
    pub const TWO_ON_ONE_POOL: &str =
        "3746f123e9a138004c3d7f2c57c3accee536be4f71668c09d326e88e2d3b4072";
    /// `deposit` and `withdraw` (22 accounts).
    pub const DEPOSIT: &str = "b2f28662d229682ee4048cd1466b3c2e8981a3d6d4ba0c73ccab7068d9697884";
    pub const WITHDRAW: &str = "1889c66654f0af7cd6bcf6ebbc0406ffd1ff63e89dadcdcd14588c5ed59559f3";

    /// The swaps.
    pub const SWAPS: [&str; 6] = [
        BASE_IN,
        BASE_IN_TARGET_ORDERS,
        BASE_OUT,
        BASE_IN_V2,
        BASE_OUT_V2,
        ROUTED,
    ];
}

fn addr(s: &str) -> Address {
    s.parse().expect("an address")
}

fn transaction_dirs() -> [PathBuf; 2] {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    [
        root.join("tests/data/tx"),
        root.join("../../conformance/transactions/raydium-v4"),
    ]
}

fn read(name: &str) -> TxBuf {
    let file = format!("{name}.dadtx");
    let path = transaction_dirs()
        .into_iter()
        .map(|dir| dir.join(&file))
        .find(|path| path.is_file())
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
fn decoded<T>(buf: &TxBuf, check: impl FnOnce(&Decoded, &dad_decode::Tx<'_>) -> T) -> T {
    let view = buf.view();
    let tx = view.tx();
    let mut scratch = Scratch::default();
    let d = decoders().decode(&tx, &mut scratch);
    check(d, &tx)
}

/// The calls of the program, in the order they ran.
fn program_calls(buf: &TxBuf) -> Vec<usize> {
    let program = key_of(buf, &PROGRAM);
    (0..buf.calls.len())
        .filter(|&i| buf.calls[i].program == program)
        .collect()
}

/// The place of `key` among the keys of `buf`.
fn key_of(buf: &TxBuf, key: &Address) -> u8 {
    buf.keys
        .iter()
        .position(|k| k == key)
        .expect("a key of the transaction") as u8
}

fn with_call(buf: &TxBuf, i: usize, change: impl FnOnce(&mut dad_decode::CallBuf)) -> TxBuf {
    let mut b = buf.clone();
    change(&mut b.calls[i]);
    b
}

/// The key of the `i`-th account the call `call` of `buf` names.
fn account(buf: &TxBuf, call: usize, i: usize) -> Address {
    buf.keys[usize::from(buf.calls[call].accounts[i])]
}

/// What the token account `account` gained over the transaction (lost,
/// `< 0`), as its balances say.
fn gained(buf: &TxBuf, account: &Address) -> i128 {
    buf.tokens
        .as_ref()
        .expect("the balances")
        .iter()
        .filter(|b| buf.keys[usize::from(b.account)] == *account)
        .map(|b| i128::from(b.after.unwrap_or(0)) - i128::from(b.before.unwrap_or(0)))
        .sum()
}

/// The balance of `account` after the transaction.
fn after(buf: &TxBuf, account: &Address) -> u64 {
    buf.tokens
        .as_ref()
        .expect("the balances")
        .iter()
        .find(|b| buf.keys[usize::from(b.account)] == *account)
        .and_then(|b| b.after)
        .expect("a balance after")
}

/// The pool's vaults a call names, coin's first: the token accounts among
/// its accounts the pools' authority owns, in the order the call names
/// them.
fn vaults(buf: &TxBuf, call: usize) -> Vec<Address> {
    let tokens = buf.tokens.as_ref().expect("the balances");
    let mut out: Vec<Address> = Vec::new();
    for &k in &buf.calls[call].accounts {
        let key = buf.keys[usize::from(k)];
        let owned = tokens
            .iter()
            .any(|b| b.account == k && b.owner == Some(AUTHORITY));
        if owned && !out.contains(&key) {
            out.push(key);
        }
    }
    out
}

/// The mint of the token account `account`, as its balances say.
fn mint(buf: &TxBuf, account: &Address) -> Address {
    buf.tokens
        .as_ref()
        .expect("the balances")
        .iter()
        .find(|b| buf.keys[usize::from(b.account)] == *account)
        .map(|b| b.mint)
        .expect("a token account")
}

/// The lines `ray_log: ` the transaction logged, decoded.
fn ray_logs(buf: &TxBuf) -> Vec<Vec<u8>> {
    buf.logs
        .as_ref()
        .expect("the logs")
        .iter()
        .filter_map(|l| l.strip_prefix("Program log: ")?.strip_prefix(RAY_LOG))
        .map(|text| unbase64(text).expect("a line's bytes"))
        .collect()
}

/// The place in the logs of the first line `ray_log: `.
fn first_ray_log(buf: &TxBuf) -> usize {
    buf.logs
        .as_ref()
        .expect("the logs")
        .iter()
        .position(|l| l.starts_with("Program log: ray_log: "))
        .expect("a line of the program")
}

/// `buf` with the bytes of its first `ray_log: ` line changed by `change`.
fn with_line(buf: &TxBuf, change: impl FnOnce(&mut Vec<u8>)) -> TxBuf {
    let mut b = buf.clone();
    let at = first_ray_log(&b);
    let logs = b.logs.as_mut().expect("the logs");
    let mut bytes = unbase64(&logs[at]["Program log: ray_log: ".len()..]).expect("the bytes");
    change(&mut bytes);
    logs[at] = format!("Program log: ray_log: {}", base64(&bytes));
    b
}

fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().expect("eight bytes"))
}

/// **The decoder is the module's venue**: its names and program are the
/// module's `Info`'s, and the authority of the pools' vaults never trades.
/// It needs the token balances: a swap names its pool's vaults, and only
/// the balances say their mints.
#[test]
fn the_decoder_is_the_modules_venue() {
    let (identity, info) = (DECODER.identity(), MODULE.info());
    assert_eq!(
        (identity.name, identity.label, identity.aliases),
        (info.name, info.label, info.aliases)
    );
    assert_eq!(identity.programs, [info.program]);
    assert_eq!(identity.kind, Kind::Venue);
    assert_eq!(identity.never_traders, [AUTHORITY]);
    assert_eq!(DECODER.needs(), Needs::TOKENS);
}

/// **Each instruction is read by its first byte and how many accounts it
/// names**: the first form of a swap with the pool's target orders (18)
/// and without (17), the second form of eight or more; a swap of the
/// first form of any other count is `Layout`; the program's other
/// instructions (`withdrawpnl`, its administration) are none of the
/// decoder's.
#[test]
fn the_layouts_are_the_programs() {
    let swap = |exact_in, vaults, trader| {
        Some(Ok(Layout::Swap {
            exact_in,
            vaults,
            trader,
        }))
    };
    for (tag, accounts, layout) in [
        (instruction::SWAP_BASE_IN, 18, swap(true, [5, 6], 17)),
        (instruction::SWAP_BASE_IN, 17, swap(true, [4, 5], 16)),
        (instruction::SWAP_BASE_OUT, 18, swap(false, [5, 6], 17)),
        (instruction::SWAP_BASE_OUT, 17, swap(false, [4, 5], 16)),
        (instruction::SWAP_BASE_IN_V2, 8, swap(true, [3, 4], 7)),
        (instruction::SWAP_BASE_IN_V2, 10, swap(true, [3, 4], 7)),
        (instruction::SWAP_BASE_OUT_V2, 8, swap(false, [3, 4], 7)),
        (instruction::SWAP_BASE_IN, 16, Some(Err(Undecoded::Layout))),
        (instruction::SWAP_BASE_OUT, 19, Some(Err(Undecoded::Layout))),
        (
            instruction::SWAP_BASE_IN_V2,
            7,
            Some(Err(Undecoded::Layout)),
        ),
        (1, 21, Some(Ok(Layout::Initialize))),
        (3, 14, Some(Ok(Layout::Liquidity(Change::Add)))),
        (4, 22, Some(Ok(Layout::Liquidity(Change::Remove)))),
        // `withdrawpnl`, `set_params`, `monitor_step`.
        (7, 10, None),
        (6, 10, None),
        (2, 10, None),
    ] {
        assert_eq!(
            Layout::of(&[tag, 0, 0], accounts),
            layout,
            "{tag}, {accounts}"
        );
    }
    assert_eq!(Layout::of(&[], 18), None);
}

/// **Each swap's sides are what its pool's two vaults moved**, as the
/// token balances say: its input what the input's vault gained, its
/// output what the other vault lost; on the trader's two accounts the
/// call names, by the account the call names as the trader, its base the
/// pool's coin, no fee. On every recorded swap, each of the program's
/// four swaps of each form, top level and in a route. Seen red on a
/// decoder that swaps the two vaults' places in the second form.
#[test]
fn each_swap_is_what_its_vaults_moved() {
    let mut checked = 0;
    for name in tx::SWAPS {
        let buf = read(name);
        let calls = program_calls(&buf);
        let [call] = calls[..] else {
            panic!("{name}: one call of the program");
        };
        let c = &buf.calls[call];
        let (first_form, n) = (c.data[0] < 16, c.accounts.len());
        let (trader, source, destination) = match (first_form, n) {
            (true, 18) => (17, 15, 16),
            (true, 17) => (16, 14, 15),
            _ => (7, 5, 6),
        };
        decoded(&buf, |d, _| {
            assert_eq!(d.undecoded(), [], "{name}: every call read");
            let [leg] = d.legs() else {
                panic!("{name}: one leg, read {:?}", d.legs());
            };
            let [coin, pc] = vaults(&buf, call)[..] else {
                panic!("{name}: the two vaults");
            };
            let (into, out_of) = if leg.input.mint == mint(&buf, &coin) {
                (coin, pc)
            } else {
                (pc, coin)
            };
            assert_eq!(
                leg.at,
                CallAt {
                    outer: c.outer,
                    inner: c.inner,
                },
                "{name}"
            );
            assert_eq!(
                (leg.program, leg.pool, leg.trader, leg.base),
                (
                    PROGRAM,
                    Some(account(&buf, call, 1)),
                    account(&buf, call, trader),
                    Some(mint(&buf, &coin))
                ),
                "{name}"
            );
            assert_eq!(
                (leg.input.mint, leg.output.mint),
                (mint(&buf, &into), mint(&buf, &out_of)),
                "{name}"
            );
            assert_eq!(
                gained(&buf, &into),
                i128::from(leg.input.atoms),
                "{name}: paid"
            );
            assert_eq!(
                gained(&buf, &out_of),
                -i128::from(leg.output.atoms),
                "{name}: got"
            );
            assert_eq!(
                (leg.input.account, leg.output.account),
                (
                    Some(account(&buf, call, source)),
                    Some(account(&buf, call, destination))
                ),
                "{name}"
            );
            assert!(leg.fees.is_empty(), "{name}: the program states no fee");
            for side in [&leg.input, &leg.output] {
                let decimals = buf
                    .tokens
                    .as_ref()
                    .expect("the balances")
                    .iter()
                    .find(|b| b.mint == side.mint)
                    .map(|b| b.decimals);
                assert_eq!(side.decimals, decimals, "{name}");
            }
        });
        checked += 1;
    }
    assert_eq!(checked, 6, "swaps checked");
    // The second form's buy that pins its output, to the atom.
    decoded(&read(tx::BASE_OUT_V2), |d, _| {
        let leg = &d.legs()[0];
        assert_eq!(
            (leg.input.atoms, leg.output.atoms),
            (5_263_633_486, 33_039_653)
        );
    });
}

/// **What a swap's line states, read where the program writes it**: the
/// kind, the instruction's two amounts, the way, what the trader's
/// account held, the reserves the swap was priced on and what it paid or
/// took; on the two swaps of the first form, as read by hand from the
/// recorded lines.
#[test]
fn a_swaps_line_reads_as_the_program_writes_it() {
    for (name, kind, fields) in [
        (
            tx::BASE_IN,
            log_type::SWAP_BASE_IN,
            [
                317_026_996_138,
                50_000,
                direction::COIN_TO_PC,
                9_606_878_670_864,
                1_251_648_411_035,
                1_108_630,
                223_605,
            ],
        ),
        (
            tx::BASE_OUT,
            log_type::SWAP_BASE_OUT,
            [
                868_133_112,
                3_248_000_000,
                direction::COIN_TO_PC,
                1_754_302_250_157,
                23_805_623_724_716,
                89_331_883_169_647,
                867_744_726,
            ],
        ),
    ] {
        let [line] = &ray_logs(&read(name))[..] else {
            panic!("{name}: one line");
        };
        let Some(RayLog::Swap(log)) = RayLog::read(line) else {
            panic!("{name}: a swap's line");
        };
        assert_eq!(line[0], kind, "{name}");
        assert_eq!(
            [
                log.first,
                log.second,
                log.direction,
                log.user_source,
                log.pool_coin,
                log.pool_pc,
                log.result
            ],
            fields,
            "{name}"
        );
        for (at, field) in fields.iter().enumerate() {
            assert_eq!(u64_at(line, 1 + 8 * at), *field, "{name}: field {at}");
        }
    }
    // A line one byte short or long, or of a kind the program does not
    // write, does not read.
    let line = &ray_logs(&read(tx::BASE_IN))[0];
    assert_eq!(RayLog::read(&line[..line.len() - 1]), None);
    let mut long = line.clone();
    long.push(0);
    assert_eq!(RayLog::read(&long), None);
    let mut other = line.clone();
    other[0] = 5;
    assert_eq!(RayLog::read(&other), None);
}

/// **The reserves after a swap are those the next swap is priced on**:
/// of two swaps on one pool in one transaction, the first's reserves
/// after it are what the program's line of the second states it priced
/// on (8,083,737,112,012 USDC atoms and 107,743,070,111,490 lamports); on
/// a pool that owes nothing out of its vaults, they are its vaults as the
/// transaction left them; on one that owes, the line's reserves moved by
/// the swap, under its vaults. Seen red on the reserves the swap was
/// priced on.
#[test]
fn the_reserves_after_a_swap_are_those_the_next_is_priced_on() {
    let buf = read(tx::TWO_ON_ONE_POOL);
    let lines = ray_logs(&buf);
    let Some(RayLog::Swap(second)) = RayLog::read(&lines[1]) else {
        panic!("the second swap's line");
    };
    decoded(&buf, |d, _| {
        let legs: Vec<_> = d.legs().iter().filter(|l| l.program == PROGRAM).collect();
        let [first, next] = legs[..] else {
            panic!("two legs of the program: {legs:?}");
        };
        assert_eq!(first.pool, next.pool);
        assert_eq!(
            first.pool,
            Some(addr("58oQChx4yWmvKdwLLZzBi4ChoCc2fqCUWBkwMihLYQo2"))
        );
        // USDC in, SOL out, both times.
        assert_eq!(second.coin_in(), Some(false));
        assert_eq!(
            first.reserves_after,
            Some([second.pool_pc, second.pool_coin])
        );
        assert_eq!(
            first.reserves_after,
            Some([8_083_737_112_012, 107_743_070_111_490])
        );
    });
    let buf = read(tx::BASE_OUT);
    let call = program_calls(&buf)[0];
    let [coin, pc] = vaults(&buf, call)[..] else {
        panic!("the two vaults");
    };
    decoded(&buf, |d, _| {
        assert_eq!(
            d.legs()[0].reserves_after,
            Some([after(&buf, &coin), after(&buf, &pc)])
        );
        assert_eq!(
            d.legs()[0].reserves_after,
            Some([23_806_491_469_442, 89_328_635_169_647])
        );
    });
    let buf = read(tx::BASE_IN);
    let call = program_calls(&buf)[0];
    let [coin, pc] = vaults(&buf, call)[..] else {
        panic!("the two vaults");
    };
    decoded(&buf, |d, _| {
        let reserves = d.legs()[0].reserves_after.expect("the reserves");
        assert_eq!(
            reserves,
            [1_251_648_411_035 + 317_026_996_138, 1_108_630 - 223_605]
        );
        assert!(reserves[0] < after(&buf, &coin) && reserves[1] < after(&buf, &pc));
    });
}

/// **A swap whose lines are not all there is read from its transfers**:
/// without the transaction's logs, and with them cut short inside the
/// swap's call, the leg is the same, and says no reserves; nothing is
/// undecoded. Seen red on a decoder that asks for the logs.
#[test]
fn a_swap_whose_lines_are_not_all_there_is_read_from_its_transfers() {
    for name in tx::SWAPS {
        let buf = read(name);
        let whole = decoded(&buf, |d, _| d.legs().to_vec());
        let mut none = buf.clone();
        none.logs = None;
        let mut cut = buf.clone();
        let at = first_ray_log(&cut);
        let logs = cut.logs.as_mut().expect("the logs");
        logs.truncate(at);
        logs.push("Log truncated".into());
        for (what, case) in [("no logs", &none), ("cut short", &cut)] {
            decoded(case, |d, _| {
                assert_eq!(d.undecoded(), [], "{name}, {what}");
                let [leg] = d.legs() else {
                    panic!("{name}, {what}: one leg");
                };
                let mut expected = whole[0];
                expected.reserves_after = None;
                assert_eq!(*leg, expected, "{name}, {what}");
            });
        }
    }
}

/// **Without the token balances each call needs them**: nothing names
/// the vaults' mints.
#[test]
fn without_the_balances_each_call_needs_them() {
    for name in [tx::BASE_IN, tx::ROUTED, tx::DEPOSIT] {
        let mut buf = read(name);
        buf.tokens = None;
        let calls = program_calls(&buf);
        decoded(&buf, |d, _| {
            assert_eq!(d.legs(), [], "{name}");
            assert_eq!(d.liquidities(), [], "{name}");
            let at: Vec<_> = calls
                .iter()
                .map(|&i| {
                    let c = &buf.calls[i];
                    (
                        CallAt {
                            outer: c.outer,
                            inner: c.inner,
                        },
                        Undecoded::Needs(Needs::TOKENS),
                    )
                })
                .collect();
            assert_eq!(d.undecoded(), at, "{name}");
        });
    }
}

/// **A swap's line is held to its call and to what moved**: a line of the
/// other kind, of the other way, whose amounts are not the instruction's,
/// cut short, missing or said twice, or of a deposit, is `Layout`; a line
/// whose amounts moved are not what moved is `Unbalanced`; and so is a
/// call under which a third amount moves, or whose output leaves another
/// account than the pool's other vault (the trader's, or the vault the
/// input went into). Nothing of the call is kept.
/// Seen red on each check taken away.
#[test]
fn every_line_is_held_to_its_call_and_to_what_moved() {
    let buf = read(tx::BASE_IN);
    let call = program_calls(&buf)[0];
    let at = CallAt::top(buf.calls[call].outer);
    let line = first_ray_log(&buf);
    let mut cases: Vec<(&str, TxBuf, Undecoded)> = vec![
        (
            "the other kind",
            with_line(&buf, |b| b[0] = log_type::SWAP_BASE_OUT),
            Undecoded::Layout,
        ),
        (
            "the other way",
            with_line(&buf, |b| b[17] = direction::PC_TO_COIN as u8),
            Undecoded::Layout,
        ),
        (
            "not the instruction's input",
            with_line(&buf, |b| b[1] ^= 1),
            Undecoded::Layout,
        ),
        (
            "not the instruction's least output",
            with_line(&buf, |b| b[9] ^= 1),
            Undecoded::Layout,
        ),
        (
            "cut short",
            with_line(&buf, |b| b.truncate(b.len() - 1)),
            Undecoded::Layout,
        ),
        (
            "a deposit's",
            with_line(&buf, |b| b[0] = log_type::DEPOSIT),
            Undecoded::Layout,
        ),
        (
            "not what moved",
            with_line(&buf, |b| b[49] ^= 1),
            Undecoded::Unbalanced,
        ),
    ];
    let mut none = buf.clone();
    none.logs.as_mut().expect("the logs").remove(line);
    cases.push(("no line", none, Undecoded::Layout));
    let mut two = buf.clone();
    let logs = two.logs.as_mut().expect("the logs");
    let again = logs[line].clone();
    logs.insert(line, again);
    cases.push(("two lines", two, Undecoded::Layout));
    // The output sent from the trader's own account of the input, which
    // is no vault of the pool.
    let output = call + 2;
    let source = buf.calls[call].accounts[14];
    cases.push((
        "an output from no vault",
        with_call(&buf, output, |c| c.accounts[0] = source),
        Undecoded::Unbalanced,
    ));
    // The output sent from the vault the input went into.
    let into = buf.calls[output - 1].accounts[1];
    cases.push((
        "an output from the input's vault",
        with_call(&buf, output, |c| c.accounts[0] = into),
        Undecoded::Unbalanced,
    ));
    // A third transfer under the call: the input's sent twice.
    let mut three = buf.clone();
    let input = three.calls[call + 1].clone();
    three.calls.insert(call + 2, input);
    for (i, c) in three.calls.iter_mut().enumerate().skip(call + 1) {
        c.inner = Some(u16::try_from(i - call - 1).expect("a place"));
    }
    let logs = three.logs.as_mut().expect("the logs");
    let token = logs
        .iter()
        .position(|l| l.contains("invoke [2]"))
        .expect("the first transfer's lines");
    let lines: Vec<String> = logs[token..token + 3].to_vec();
    for (k, l) in lines.into_iter().enumerate() {
        logs.insert(token + 3 + k, l);
    }
    cases.push(("a third transfer", three, Undecoded::Unbalanced));
    for (what, case, why) in &cases {
        decoded(case, |d, _| {
            assert_eq!(d.undecoded(), [(at, *why)], "{what}");
            assert_eq!(d.legs(), [], "{what}: nothing kept");
        });
    }
    decoded(&buf, |d, _| assert_eq!(d.legs().len(), 1, "as it ran"));
}

/// **Liquidity put in and taken out is what moved between the owner and
/// the pool's vaults**, with the shares minted or burnt, each held to the
/// program's line: the deposit's coin and pc what its vaults gained, the
/// withdrawal's what they lost, the shares the line's; the owner the
/// one the shares are minted to, or burnt from. A line whose amounts are
/// not what moved is `Unbalanced`, with nothing kept. Seen red on the
/// line not held to what moved.
#[test]
fn liquidity_is_what_moved_between_the_owner_and_the_vaults() {
    for (name, change, coin, pc, shares) in [
        (
            tx::DEPOSIT,
            Change::Add,
            1_015_611_320_331u64,
            98_798_631u64,
            9_408_656_388u64,
        ),
        (
            tx::WITHDRAW,
            Change::Remove,
            1_240_404_850,
            91_762_796,
            874_299_759,
        ),
    ] {
        let buf = read(name);
        let call = program_calls(&buf)[0];
        let vaults = [account(&buf, call, 6), account(&buf, call, 7)];
        let sign = if change == Change::Add { 1 } else { -1 };
        assert_eq!(gained(&buf, &vaults[0]), sign * i128::from(coin), "{name}");
        assert_eq!(gained(&buf, &vaults[1]), sign * i128::from(pc), "{name}");
        decoded(&buf, |d, _| {
            assert_eq!(d.undecoded(), [], "{name}");
            let [l] = d.liquidities() else {
                panic!("{name}: one record, read {:?}", d.liquidities());
            };
            assert_eq!(
                (l.program, l.change, l.pool),
                (PROGRAM, change, account(&buf, call, 1)),
                "{name}"
            );
            let sides = l.sides.map(|s| s.map(|s| (s.mint, s.atoms)));
            assert_eq!(
                sides,
                [
                    Some((mint(&buf, &vaults[0]), coin)),
                    Some((mint(&buf, &vaults[1]), pc))
                ],
                "{name}"
            );
            let lp = l.lp.expect("the shares");
            assert_eq!(
                (lp.mint, lp.atoms),
                (account(&buf, call, 5), shares),
                "{name}"
            );
            let lp_account = lp.account.expect("the owner's account of the shares");
            let owner = buf
                .tokens
                .as_ref()
                .expect("the balances")
                .iter()
                .find(|b| buf.keys[usize::from(b.account)] == lp_account)
                .and_then(|b| b.owner);
            assert_eq!(Some(l.owner), owner, "{name}");
        });
        // The line's coin, one atom off what moved.
        let at = if change == Change::Add {
            1 + 8 * 6 + 32
        } else {
            1 + 8 * 5 + 32
        };
        let off = with_line(&buf, |b| b[at] ^= 1);
        decoded(&off, |d, _| {
            assert_eq!(
                d.undecoded(),
                [(CallAt::top(buf.calls[call].outer), Undecoded::Unbalanced)],
                "{name}"
            );
            assert_eq!(d.liquidities(), [], "{name}");
        });
    }
}

/// **A swap is its trader's trade**: the top-level sale of a coin for SOL
/// is one trade of the signer, whole, of the leg's two amounts; the
/// router's sale of a token for SOL is one trade of the wallet the router
/// named, its route the router's program.
#[test]
fn a_swap_is_its_traders_trade() {
    let buf = read(tx::BASE_IN);
    decoded(&buf, |d, _| {
        let leg = &d.legs()[0];
        let [t] = d.trades() else {
            panic!("one trade: {:?}", d.trades());
        };
        assert_eq!(
            (
                t.wallet,
                t.part,
                t.base.mint,
                t.base.atoms,
                t.quote.mint,
                t.quote.atoms
            ),
            (
                leg.trader,
                Part::Whole,
                leg.input.mint,
                317_026_996_138,
                NATIVE_MINT,
                223_605
            )
        );
        assert_eq!(t.route, None);
    });
    let buf = read(tx::ROUTED);
    let router = addr("3URuDiCXFYJ95YVeDW8MP3b7CKTnuqArY5GTZA2JnPWQ");
    decoded(&buf, |d, _| {
        let leg = &d.legs()[0];
        assert!(leg.at.inner.is_some(), "the router's call");
        let [t] = d.trades() else {
            panic!("one trade: {:?}", d.trades());
        };
        assert_eq!(
            (t.wallet, t.base.atoms, t.quote.mint, t.quote.atoms),
            (leg.trader, 61_678_298_977, NATIVE_MINT, 2_615_786_126)
        );
        assert_eq!(t.route, Some(router));
    });
}

fn unbase64(text: &str) -> Option<Vec<u8>> {
    let n = dad_decode::base64::decoded_len(text.as_bytes())?;
    let mut out = vec![0u8; n];
    let wrote = dad_decode::base64::decode(text.as_bytes(), &mut out)?;
    out.truncate(wrote);
    Some(out)
}

/// `bytes` as the program's line writes them: standard base64, padded.
fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.len();
        let word = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for k in 0..4 {
            if k <= n {
                out.push(ALPHABET[(word >> (18 - 6 * k) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}
