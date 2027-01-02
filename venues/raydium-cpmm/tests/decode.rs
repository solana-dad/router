//! **What the decoder reads of Raydium CPMM's calls**, on transactions
//! mainnet ran (`tests/data/tx/`, each a `TxBuf` file named by its hash,
//! with the transaction's log lines, which hold the program's events), and
//! on those transactions changed byte by byte where a proof needs bytes the
//! chain never wrote.

use std::path::Path;

use dad_decode::walk::NATIVE_MINT;
use dad_decode::{
    Address, CallAt, Change, Decode, Decoded, Decoders, FeeKind, Kind, Move, Needs, Scratch,
    Source, TxBuf, Undecoded,
};
use dad_venue::Venue;
use dad_venue_raydium_cpmm::decode::{discriminator, Event, Layout, SwapEvent, DECODER};
use dad_venue_raydium_cpmm::program::{instruction, AUTHORITY, PROGRAM, SWAP_EVENT};
use dad_venue_raydium_cpmm::MODULE;

/// The files of the transactions read here: what each is.
mod tx {
    /// A buy of a Token-2022 coin that withholds a fee on its transfers,
    /// on a pool that takes its creator's fee from the input, beside a
    /// program no decoder reads whose own swap logs an event of the same
    /// first bytes as this program's.
    pub const BESIDE_ANOTHER_EVENT: &str =
        "03cabe77d4303142695e4e646a37ae3207b9025112d8ac7381b72bae79ba8b39";
    /// Two swaps on one pool in one transaction, a buy of a Token-2022
    /// coin that withholds a fee and its sale back; the pool takes its
    /// creator's fee in SOL, from the input of the buy and the output of
    /// the sale.
    pub const TWO_ON_ONE_POOL: &str =
        "41ae280b1a8d2d3a59607351ea6de87bcce260b728cf71a30ea168317c7b735a";
    /// `swap_base_output`: a buy that pins the coins it takes.
    pub const PINNED_BUY: &str = "1eebbb0612e5c5f6b082890c22d8cbc0ce9cb9d9bb52eed5026f9111674661dd";
    /// A buy on a pool that takes its creator's fee from the input.
    pub const CREATOR_ON_INPUT: &str =
        "0c898d24c508c3184583484ae3ed698366f9447b869258f2422471303457750e";
    /// `initialize`, `deposit`, and a `withdraw` of a Token-2022 coin that
    /// withholds a fee.
    pub const OPEN: &str = "61ebdafeda7d87fb9cc5e18b50dea03f0329de121730e3269160afc4337c0196";
    pub const DEPOSIT: &str = "dddb46ffa2eb4a778efcd46452e522f4de4358a0dc02dbb0a3be4cf526f4c7d0";
    pub const WITHDRAW: &str = "226381e5efec15545d4a7e0d78df72fb9ed4b631369998160fdee5cd8fb739bd";
    /// `collect_protocol_fee`: the pool's owed fees paid out of its vaults.
    pub const FEE_COLLECTION: &str =
        "3c9c71c32748cfb508b622a0efb9a41231f08351b2621a18c022051e815507b8";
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
/// module's `Info`'s, and the authority of the pools' vaults never trades.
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

fn sighash(namespace: &str, name: &str) -> [u8; 8] {
    let digest = dad_wire::pda::sha256v(&[namespace.as_bytes(), b":", name.as_bytes()]);
    let mut out = [0u8; 8];
    out.copy_from_slice(&digest[..8]);
    out
}

/// **Every discriminator the decoder reads is the hash of its name**, and
/// each instruction has the layout its accounts are read by; the program's
/// fee collections have none.
#[test]
fn the_discriminators_are_the_hashes_of_their_names() {
    for (bytes, name) in [
        (discriminator::INITIALIZE, "initialize"),
        (discriminator::DEPOSIT, "deposit"),
        (discriminator::WITHDRAW, "withdraw"),
    ] {
        assert_eq!(bytes, sighash("global", name), "{name}");
    }
    assert_eq!(
        discriminator::LP_CHANGE_EVENT,
        sighash("event", "LpChangeEvent")
    );
    for (data, layout) in [
        (
            instruction::SWAP_BASE_INPUT,
            Layout::Swap { exact_in: true },
        ),
        (
            instruction::SWAP_BASE_OUTPUT,
            Layout::Swap { exact_in: false },
        ),
        (discriminator::INITIALIZE, Layout::Initialize),
        (discriminator::DEPOSIT, Layout::Liquidity(Change::Add)),
        (discriminator::WITHDRAW, Layout::Liquidity(Change::Remove)),
    ] {
        assert_eq!(Layout::of(&data), Some(layout));
    }
    for name in [
        "collect_protocol_fee",
        "collect_fund_fee",
        "collect_creator_fee",
        "initialize_with_permission",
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

/// What Token-2022 held back in `account` over the transaction, as its
/// balances and transfers say.
fn withheld(d: &Decoded, tx: &dad_decode::Tx<'_>, account: &Address) -> u64 {
    d.withheld()
        .iter()
        .filter(|w| tx.key(w.account) == Some(account))
        .map(|w| w.atoms)
        .sum()
}

/// **Each swap's sides are what left the trader's account and what
/// reached it**: its input all that the token program took from the
/// account under the swap's call, its output what the program sent the
/// account less what the output's mint withheld of it, the fee the event
/// states. On every recorded swap; and on the two swaps of one pool, the
/// buy's coin withholds 4,368,175 of the 145,605,821 the vault sent, the
/// fee Token-2022 held back in the trader's account as its balances say.
/// Seen red on a decoder that books the output as the vault sent it, and
/// on one that books the input as the vault received it.
#[test]
fn each_side_is_what_left_or_reached_the_traders_account() {
    let mut checked = 0;
    for name in every_file() {
        decoded(&read(&name), |d, tx| {
            assert_eq!(d.undecoded(), [], "{name}: every call read");
            for leg in d.legs() {
                let e = event_at(d, tx, leg.at);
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
    assert_eq!(checked, 5, "swaps checked");
    decoded(&read(tx::TWO_ON_ONE_POOL), |d, tx| {
        let buy = &d.legs()[0];
        let account = buy.output.account.expect("the trader's account");
        assert_eq!(
            (
                moved(d, tx, buy.at, &buy.output.mint, &account, false),
                buy.output.atoms,
                withheld(d, tx, &account)
            ),
            (145_605_821, 141_237_646, 4_368_175)
        );
        // The sale pays in what the trader holds: what the vault took
        // was what the trader sent less the mint's fee.
        let sale = &d.legs()[1];
        let e = event_at(d, tx, sale.at);
        assert_eq!(
            (sale.input.atoms, e.input_amount, e.input_transfer_fee),
            (72_812_370, 70_627_998, 2_184_372)
        );
    });
}

/// The fees of a leg as `(kind, mint, atoms)`.
fn fees(leg: &dad_decode::Leg) -> Vec<(FeeKind, Address, u64)> {
    leg.fees.iter().map(|f| (f.kind, f.mint, f.atoms)).collect()
}

/// **A swap's fees are its trade fee, in the input's mint, and the pool
/// creator's where it takes one, in the mint it took it in**: on the pool
/// that takes it in SOL, from the buy's input and the sale's output; on a
/// pool that takes it from every input, from the buy's; none on a pool
/// that takes none. Seen red on the creator's fee put in the input's mint
/// whatever side it was taken on.
#[test]
fn a_swaps_fees_are_its_trade_fee_and_the_creators() {
    let coin = addr("DiCKhrU3jpUXk1UvxtPGTCZTx91Pfy1H4UALXY8diLdo");
    decoded(&read(tx::TWO_ON_ONE_POOL), |d, _| {
        let [buy, sale] = d.legs() else {
            panic!("two legs: {:?}", d.legs());
        };
        assert_eq!(
            fees(buy),
            [
                (FeeKind::Lp, NATIVE_MINT, 250),
                (FeeKind::Creator, NATIVE_MINT, 50)
            ]
        );
        assert_eq!(
            fees(sale),
            [
                (FeeKind::Lp, coin, 176_570),
                (FeeKind::Creator, NATIVE_MINT, 25)
            ]
        );
    });
    decoded(&read(tx::CREATOR_ON_INPUT), |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        assert_eq!(
            fees(leg),
            [
                (FeeKind::Lp, NATIVE_MINT, 2_289),
                (FeeKind::Creator, NATIVE_MINT, 21_743)
            ]
        );
    });
    decoded(&read(tx::PINNED_BUY), |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        assert_eq!(fees(leg), [(FeeKind::Lp, NATIVE_MINT, 321_423)]);
        assert_eq!(
            (leg.input.atoms, leg.output.atoms),
            (107_140_745, 21_025_476_818)
        );
    });
}

/// The reserves after a swap as the event's numbers alone give them: the
/// input's before, plus what the vault received, less the creator's fee
/// taken there; the output's before, less what the vault sent and the
/// creator's fee taken there.
fn before_plus_moved(e: &SwapEvent) -> [u64; 2] {
    let (on_input, on_output) = if e.creator_fee_on_input {
        (e.creator_fee, 0)
    } else {
        (0, e.creator_fee)
    };
    [
        e.input_vault_before + e.input_amount - on_input,
        e.output_vault_before - e.output_amount - on_output,
    ]
}

/// **The reserves after a swap are those the next swap on its pool was
/// priced on**, where the transaction has that swap: of the buy of the two
/// on one pool, the reserves the sale's event states it was priced on, of
/// the SOL the buy's input and of the coin its output. They are not the
/// buy's own numbers: its input's reserve is the protocol's and the
/// fund's shares of its trade fee under them, 30 and 10 of its 250 at its
/// config's rates (120,000 and 40,000 per million, the config's account
/// as the program reads it), which the transaction does not carry. The
/// last swap on a pool says none, as does a swap alone on its pool. Seen
/// red on a decoder that says the swap's own numbers as its reserves after
/// (the two shares left in).
#[test]
fn the_reserves_after_a_swap_are_those_the_next_swap_on_its_pool_was_priced_on() {
    decoded(&read(tx::TWO_ON_ONE_POOL), |d, tx| {
        let [buy, sale] = d.legs() else {
            panic!("two legs: {:?}", d.legs());
        };
        let (b, s) = (event_at(d, tx, buy.at), event_at(d, tx, sale.at));
        // The sale goes the other way: its output's reserve is the buy's
        // input's.
        assert_eq!(
            buy.reserves_after,
            Some([s.output_vault_before, s.input_vault_before])
        );
        assert_eq!(
            buy.reserves_after,
            Some([109_382_591_263, 159_746_514_176_594])
        );
        let own = before_plus_moved(&b);
        let shares = b.trade_fee * 120_000 / 1_000_000 + b.trade_fee * 40_000 / 1_000_000;
        assert_eq!((b.trade_fee, shares), (250, 40));
        assert_eq!(own, [109_382_591_303, 159_746_514_176_594]);
        assert_eq!(own[0] - shares, s.output_vault_before);
        assert_eq!(sale.reserves_after, None, "the last swap on its pool");
    });
    decoded(&read(tx::BESIDE_ANOTHER_EVENT), |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        assert_eq!(leg.reserves_after, None, "a swap alone on its pool");
    });
}

/// `buf` with its `i`-th call changed by `change`.
fn with_call(buf: &TxBuf, i: usize, change: impl FnOnce(&mut dad_decode::CallBuf)) -> TxBuf {
    let mut b = buf.clone();
    change(&mut b.calls[i]);
    b
}

/// The place of `key` among the keys of `buf`.
fn key_of(buf: &TxBuf, key: &Address) -> u8 {
    buf.keys
        .iter()
        .position(|k| k == key)
        .expect("a key of the transaction") as u8
}

/// **The reserves after a swap are the next swap's only where nothing
/// else came between on the pool**: with the sale's call made a deposit,
/// or a call of the program that names the pool put between the two, the
/// next call of the program on the pool is no swap; with a transfer into
/// the pool's SOL vault put between them, the vault holds what neither
/// swap moved: each way the buy says none. Seen red on a decoder that
/// takes the next swap on the pool whatever call of the program came
/// between, and on one that does not look at what moved between.
#[test]
fn the_reserves_after_a_swap_need_nothing_between_it_and_the_next() {
    let buf = read(tx::TWO_ON_ONE_POOL);
    let calls = program_calls(&buf);
    let deposit = with_call(&buf, calls[1], |c| {
        c.data[..8].copy_from_slice(&discriminator::DEPOSIT)
    });
    decoded(&deposit, |d, _| {
        let buy = d.legs().first().expect("the buy");
        assert_eq!(buy.reserves_after, None);
    });
    // The account closed between the two swaps sends a token to the SOL
    // vault instead.
    let pool_vault = addr("9LEqKv9ToWarBQczjcC68qTxQvMGKkdCyRaGdDxti5cY");
    let between = calls[0] + 3;
    let topped_up = with_call(&buf, between, |c| {
        assert_eq!(c.data, [9], "the account closed between the two");
        c.data = [3u8].into_iter().chain(1u64.to_le_bytes()).collect();
        c.accounts = vec![c.accounts[0], key_of(&buf, &pool_vault), c.accounts[2]];
    });
    decoded(&topped_up, |d, tx| {
        assert!(
            d.transfers().iter().any(|t| t.kind == Move::Transfer
                && t.destination.and_then(|k| tx.key(k)) == Some(&pool_vault)),
            "the transfer into the vault"
        );
        let buy = d.legs().first().expect("the buy");
        assert_eq!(buy.reserves_after, None);
    });
    // The account closed between the two swaps made a call of the program
    // that names the pool, its lines the program's: the next call of the
    // program on the pool is no swap.
    let pool = addr("GFktaGWuMHKwpZLWJVyFpRBFktnrwJGjwfBMbxUeFdhh");
    let mut on_the_pool = with_call(&buf, between, |c| {
        c.program = key_of(&buf, &PROGRAM);
        c.accounts = vec![c.accounts[0], c.accounts[0], key_of(&buf, &pool)];
        c.data = discriminator::DEPOSIT.to_vec();
    });
    let token = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
    let logs = on_the_pool.logs.as_mut().expect("the logs");
    let at = logs
        .iter()
        .enumerate()
        .filter(|(_, l)| l.ends_with("invoke [1]"))
        .nth(usize::from(buf.calls[between].outer))
        .map(|(i, _)| i)
        .expect("the closing call's first line");
    for line in &mut logs[at..at + 3] {
        assert!(line.contains(token), "{line}");
        *line = line.replace(token, &PROGRAM.to_string());
    }
    decoded(&on_the_pool, |d, _| {
        let buy = d.legs().first().expect("the buy");
        assert_eq!(buy.at, CallAt::top(2));
        assert_eq!(buy.reserves_after, None);
        assert_eq!(d.legs().len(), 2, "both swaps read: {:?}", d.undecoded());
    });
    decoded(&buf, |d, _| {
        assert!(d.legs()[0].reserves_after.is_some(), "as it ran");
    });
}

/// **An event is held to the instruction it was logged under**: a swap
/// whose instruction names another pool, another input or output mint, or
/// the other way than its event, a deposit that names another pool or is
/// a withdrawal, a swap whose lines hold none of its event or two of them,
/// and an event whose way is a byte of 2, are each `Layout`, with nothing
/// of the call kept. Seen red on each check taken away, and on a flag read
/// as set whatever its byte.
#[test]
fn every_event_is_held_to_its_instruction() {
    let buf = read(tx::TWO_ON_ONE_POOL);
    let first = program_calls(&buf)[0];
    // The trader's key, which is no pool and no mint.
    let other = buf.calls[first].accounts[0];
    let mut cases: Vec<(&str, TxBuf)> = Vec::new();
    for (what, i) in [("pool", 3), ("input mint", 10), ("output mint", 11)] {
        cases.push((what, with_call(&buf, first, |c| c.accounts[i] = other)));
    }
    cases.push((
        "the way",
        with_call(&buf, first, |c| {
            c.data[..8].copy_from_slice(&instruction::SWAP_BASE_OUTPUT)
        }),
    ));
    // The swap's own line of its event taken out, or written twice.
    let line = buf
        .logs
        .as_ref()
        .expect("the logs")
        .iter()
        .position(|l| l.starts_with("Program data: "))
        .expect("the first event's line");
    let mut none = buf.clone();
    none.logs.as_mut().expect("the logs").remove(line);
    cases.push(("no event", none));
    let mut two = buf.clone();
    let logs = two.logs.as_mut().expect("the logs");
    let again = logs[line].clone();
    logs.insert(line, again);
    cases.push(("two events", two));
    // The event's way written 2, which is neither `false` nor `true`.
    let mut flag = buf;
    let logs = flag.logs.as_mut().expect("the logs");
    let mut bytes = unbase64(&logs[line]["Program data: ".len()..]).expect("the event's bytes");
    assert_eq!(bytes[88], 1, "the way, read where the program writes it");
    bytes[88] = 2;
    logs[line] = format!("Program data: {}", base64(&bytes));
    cases.push(("a flag of 2", flag));
    for (what, case) in &cases {
        decoded(case, |d, _| {
            let at = CallAt::top(case.calls[first].outer);
            assert_eq!(
                d.undecoded().first(),
                Some(&(at, Undecoded::Layout)),
                "{what}"
            );
            assert!(d.legs().iter().all(|l| l.at != at), "{what}: nothing kept");
        });
    }
    let deposit = read(tx::DEPOSIT);
    let call = program_calls(&deposit)[0];
    let other = deposit.calls[call].accounts[0];
    for (what, case) in [
        ("pool", with_call(&deposit, call, |c| c.accounts[2] = other)),
        (
            "a withdrawal",
            with_call(&deposit, call, |c| {
                c.data[..8].copy_from_slice(&discriminator::WITHDRAW)
            }),
        ),
    ] {
        decoded(&case, |d, _| {
            assert_eq!(
                d.undecoded(),
                [(CallAt::top(case.calls[call].outer), Undecoded::Layout)],
                "{what}"
            );
            assert!(d.liquidities().is_empty(), "{what}: nothing kept");
        });
    }
}

/// `leg` as a swap's transfers say it: no fee and no reserves.
fn bare(leg: &dad_decode::Leg) -> dad_decode::Leg {
    let mut leg = *leg;
    leg.fees = dad_decode::FeeList::new();
    leg.reserves_after = None;
    leg
}

/// **A swap whose lines are not all there is read from its transfers**:
/// without the transaction's logs, on every recorded swap, and with them
/// cut short inside the first of two swaps on one pool, each swap is the
/// leg its event gives, on its pool, with no fee and no reserves: what
/// left the trader's account, and what reached the other, the buy of the
/// coin that withholds a fee 141,237,646 of the 145,605,821 the vault
/// sent, Token-2022 holding 4,368,175 back as the balances say. A deposit
/// and a withdrawal without logs are `Needs` of the logs, and no trade of
/// the program; a pool's creation reads without them. Seen red on a
/// decoder that gives no leg without the lines, and on one that books the
/// output as the vault sent it.
#[test]
fn a_swap_whose_lines_are_not_all_there_is_read_from_its_transfers() {
    let mut checked = 0;
    for name in every_file() {
        let buf = read(&name);
        let (mut whole, mut liquidities) = (Vec::new(), 0);
        decoded(&buf, |d, _| {
            whole = d.legs().iter().map(bare).collect::<Vec<_>>();
            liquidities = d
                .liquidities()
                .iter()
                .filter(|l| l.change != Change::Open)
                .count();
        });
        let mut no_logs = buf.clone();
        no_logs.logs = None;
        decoded(&no_logs, |d, _| {
            assert_eq!(d.legs(), whole, "{name}");
            assert_eq!(d.undecoded().len(), liquidities, "{name}");
            assert!(
                d.undecoded()
                    .iter()
                    .all(|(_, why)| *why == Undecoded::Needs(Needs::LOGS)),
                "{name}: {:?}",
                d.undecoded()
            );
            assert_eq!(d.liquidities().len() + liquidities, {
                let mut n = 0;
                decoded(&buf, |d, _| n = d.liquidities().len());
                n
            });
            let ours: Vec<_> = d
                .trade_legs()
                .iter()
                .filter(|l| l.leg.program == PROGRAM)
                .map(|l| (l.source, l.leg))
                .collect();
            let want: Vec<_> = whole
                .iter()
                .map(|l| (Source::Decoder(Kind::Venue), *l))
                .collect();
            assert_eq!(ours, want, "{name}: the trades");
        });
        checked += whole.len();
    }
    assert_eq!(checked, 5, "swaps checked");
    let buf = read(tx::TWO_ON_ONE_POOL);
    let mut cut = buf.clone();
    let logs = cut.logs.as_mut().expect("the logs");
    let line = logs
        .iter()
        .position(|l| l.starts_with("Program data: "))
        .expect("the first event's line");
    logs.truncate(line + 1);
    logs.push("Log truncated".into());
    let mut whole = Vec::new();
    decoded(&buf, |d, _| whole = d.legs().iter().map(bare).collect());
    decoded(&cut, |d, _| {
        assert_eq!(d.undecoded(), []);
        assert_eq!(d.legs(), whole, "cut short");
        let buy = &d.legs()[0];
        assert_eq!(
            (buy.output.atoms, buy.fees.is_empty(), buy.reserves_after),
            (141_237_646, true, None)
        );
    });
}

/// **What a coin withholds is read from the balances, or not at all**:
/// without the logs, the buy of the coin that withholds a fee needs the
/// balance of the trader's account of it (`Needs` of the balances, the
/// sale beside it read); where a second transfer reached that account
/// (the sale's turned round), what the coin held back is no longer the
/// buy's alone: the buy's part is what the one rate that takes it of the two
/// takes of the buy, `Needs` of the logs where there is none, and none where
/// the balance says nothing was held back there. A balance that
/// gained more than was moved into the account, or that says more was
/// held back than the vault sent, is `Unbalanced`. A
/// transaction without the balances is not handed to the decoder. Seen
/// red on each check taken away.
#[test]
fn what_a_coin_withholds_is_read_from_the_balances() {
    let mut buf = read(tx::TWO_ON_ONE_POOL);
    buf.logs = None;
    let account = addr("EgVdyFMMyALoivhP8p9vpcbsuaxDBJPAR6WmyKjjjxwN");
    let k = key_of(&buf, &account);
    let (buy, sale) = (CallAt::top(2), CallAt::top(6));
    let mut unknown = buf.clone();
    unknown
        .tokens
        .as_mut()
        .expect("the balances")
        .retain(|b| b.account != k);
    decoded(&unknown, |d, _| {
        assert_eq!(d.undecoded(), [(buy, Undecoded::Needs(Needs::TOKENS))]);
        assert_eq!(d.legs().len(), 1);
        assert_eq!(d.legs()[0].at, sale);
    });
    let mut gained = buf.clone();
    let b = gained
        .tokens
        .as_mut()
        .expect("the balances")
        .iter_mut()
        .find(|b| b.account == k)
        .expect("the account's balance");
    b.after = Some(b.after.unwrap_or(0) + 4_368_176);
    decoded(&gained, |d, _| {
        assert_eq!(d.undecoded(), [(buy, Undecoded::Unbalanced)]);
    });
    // And one that lost more than the vault sent less what left it.
    let mut lost = buf.clone();
    let b = lost
        .tokens
        .as_mut()
        .expect("the balances")
        .iter_mut()
        .find(|b| b.account == k)
        .expect("the account's balance");
    (b.before, b.after) = (Some(200_000_000), Some(0));
    decoded(&lost, |d, _| {
        assert_eq!(d.undecoded(), [(buy, Undecoded::Unbalanced)]);
    });
    let mint = key_of(&buf, &addr("DiCKhrU3jpUXk1UvxtPGTCZTx91Pfy1H4UALXY8diLdo"));
    let paid = buf
        .calls
        .iter()
        .position(|c| {
            c.outer == sale.outer
                && c.inner.is_some()
                && c.accounts.first() == Some(&k)
                && c.accounts.get(1) == Some(&mint)
        })
        .expect("the sale's transfer out of the account");
    let round = with_call(&buf, paid, |c| c.accounts.swap(0, 2));
    decoded(&round, |d, _| {
        assert_eq!(
            d.undecoded(),
            [
                (buy, Undecoded::Needs(Needs::LOGS)),
                (sale, Undecoded::Unbalanced)
            ]
        );
    });
    // Each less the coin's 3%, rounded up: the buy's part is its own.
    let mut both = round.clone();
    let b = both
        .tokens
        .as_mut()
        .expect("the balances")
        .iter_mut()
        .find(|b| b.account == k)
        .expect("the account's balance");
    b.after = Some(b.before.unwrap_or(0) + 145_605_821 + 72_812_370 - 4_368_175 - 2_184_372);
    decoded(&both, |d, _| {
        assert_eq!(d.undecoded(), [(sale, Undecoded::Unbalanced)]);
        assert_eq!(d.legs()[0].output.atoms, 141_237_646);
    });
    // Both reached the account whole.
    let mut kept = round;
    let b = kept
        .tokens
        .as_mut()
        .expect("the balances")
        .iter_mut()
        .find(|b| b.account == k)
        .expect("the account's balance");
    b.after = Some(b.before.unwrap_or(0) + 145_605_821 + 72_812_370);
    decoded(&kept, |d, _| {
        assert_eq!(d.undecoded(), [(sale, Undecoded::Unbalanced)]);
        assert_eq!(d.legs()[0].output.atoms, 145_605_821);
    });
    let mut none = buf;
    none.tokens = None;
    decoded(&none, |d, _| {
        assert_eq!(d.legs(), []);
        assert_eq!(
            d.undecoded(),
            [
                (buy, Undecoded::Needs(Needs::TOKENS)),
                (sale, Undecoded::Needs(Needs::TOKENS))
            ]
        );
    });
}

/// **Only the call's own lines are its events**: beside the buy, a program
/// no decoder reads swaps and logs an event whose first bytes are this
/// program's `SwapEvent`'s, after the program's call; the leg is read from
/// the event of the program's own call alone, on its pool, its output what
/// reached the buyer of the 12,973,501,959 the vault sent, the mint having
/// withheld 389,205,059. Today's `only_events_inside_a_cpmm_frame_are_decoded`,
/// on a transaction of the same shape. Seen red on a decoder that reads
/// every payload of those bytes in the transaction as the call's (two
/// events: `Layout`).
#[test]
fn only_the_calls_own_lines_are_its_events() {
    decoded(&read(tx::BESIDE_ANOTHER_EVENT), |d, tx| {
        let cx = d.cx(tx).expect("a read transaction");
        let others: Vec<CallAt> = tx
            .calls
            .iter()
            .map(|c| c.at())
            .filter(|&at| cx.program(at) != Some(&PROGRAM))
            .filter(|&at| {
                cx.log_data(at)
                    .is_some_and(|mut p| p.any(|p| p.bytes.starts_with(&SWAP_EVENT)))
            })
            .collect();
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        assert_eq!(
            others,
            [CallAt::top(2)],
            "another program's event of the same first bytes"
        );
        assert!(leg.at < others[0], "after the program's call");
        assert_eq!(
            leg.pool,
            Some(addr("9MUPm3gpptBNqiBGyhwWnJdfekei2anpaUyTfzsB193P"))
        );
        let coin = addr("7QAn5wqkBcGuvfLLC16iLvX8fPyqXrzkMqnzHLS9NNna");
        assert_eq!(
            (
                leg.input.mint,
                leg.input.atoms,
                leg.output.mint,
                leg.output.atoms
            ),
            (NATIVE_MINT, 85_832_658, coin, 12_584_296_900)
        );
        assert_eq!(
            fees(leg),
            [
                (FeeKind::Lp, NATIVE_MINT, 214_582),
                (FeeKind::Creator, NATIVE_MINT, 858_327)
            ]
        );
    });
}

/// **Liquidity is what moved between the owner and the pool**: a pool
/// created with what its creator put in of each mint, as the instruction
/// says and the token program took from the creator, and the shares
/// minted to it; a deposit with what the owner sent of each, as its event
/// says (what the vaults got and what the mints withheld), and the shares
/// the instruction names, as minted; a withdrawal of a coin that withholds
/// a fee with what reached the owner, 4,499,183,064 of the 4,638,333,056
/// the vault sent, Token-2022 holding 139,149,992 back in the owner's
/// account, and the shares burnt. Seen red on a withdrawal's side read as
/// its event's amount less the mint's fee.
#[test]
fn liquidity_is_what_moved_between_the_owner_and_the_pool() {
    for (name, change) in [
        (tx::OPEN, Change::Open),
        (tx::DEPOSIT, Change::Add),
        (tx::WITHDRAW, Change::Remove),
    ] {
        decoded(&read(name), |d, tx| {
            assert_eq!(d.undecoded(), [], "{name}");
            let [l] = d.liquidities() else {
                panic!("{name}: one liquidity, read {:?}", d.liquidities());
            };
            assert_eq!((l.program, l.change), (PROGRAM, change), "{name}");
            for side in l.sides.iter().flatten() {
                let account = side.account.expect("the owner's account");
                let out = change != Change::Remove;
                let by_token = moved(d, tx, l.at, &side.mint, &account, out);
                let held = if out { 0 } else { withheld(d, tx, &account) };
                assert_eq!(by_token - held, side.atoms, "{name}: {}", side.mint);
            }
            let lp = l.lp.expect("the shares");
            let shares: u64 = d
                .transfers()
                .iter()
                .filter(|t| t.by == Some(l.at) && t.mint == Some(lp.mint))
                .filter(|t| matches!(t.kind, Move::MintTo | Move::Burn))
                .map(|t| t.atoms)
                .sum();
            assert_eq!(shares, lp.atoms, "{name}: the shares");
        });
    }
    decoded(&read(tx::WITHDRAW), |d, tx| {
        let l = &d.liquidities()[0];
        let side = l.sides[0].expect("token 0");
        let account = side.account.expect("the owner's account");
        assert_eq!(
            (
                moved(d, tx, l.at, &side.mint, &account, false),
                side.atoms,
                withheld(d, tx, &account)
            ),
            (4_638_333_056, 4_499_183_064, 139_149_992)
        );
    });
}

/// **A fee collection is no trade and makes no holder edge**: on
/// `collect_protocol_fee` the program pays the pool's owed fees out of its
/// two vaults, whose owner is the authority of every pool's vaults; the
/// decoder reads no record of it, and the trades layer gives no holder
/// edge, the authority being an account that never trades. Seen red on an
/// identity that names no account that never trades (two holder edges).
#[test]
fn a_fee_collection_is_no_trade_and_no_holder_edge() {
    decoded(&read(tx::FEE_COLLECTION), |d, tx| {
        assert_eq!(d.undecoded(), []);
        assert!(d.legs().is_empty() && d.liquidities().is_empty());
        let collected: Vec<&dad_decode::Transfer> = d
            .transfers()
            .iter()
            .filter(|t| t.source_owner == Some(AUTHORITY))
            .collect();
        assert_eq!(collected.len(), 2, "the two vaults paid out");
        let cx = d.cx(tx).expect("a read transaction");
        assert!(collected
            .iter()
            .all(|t| t.by.and_then(|at| cx.program(at)) == Some(&PROGRAM)));
        assert_eq!(d.holder_edges().count(), 0);
    });
}

/// The bytes of a `Program data:` field.
fn unbase64(text: &str) -> Option<Vec<u8>> {
    let n = dad_decode::base64::decoded_len(text.as_bytes())?;
    let mut out = vec![0u8; n];
    let wrote = dad_decode::base64::decode(text.as_bytes(), &mut out)?;
    out.truncate(wrote);
    Some(out)
}

/// `bytes` as a `Program data:` field writes them: standard base64, padded.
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

/// **No input makes the decoder panic**: every byte of each call of the
/// program's data and of its accounts' places changed, its data cut at
/// every length, and every byte of each of its events changed, on every
/// recorded transaction; each reads as records, `Layout`, `Unbalanced` or
/// `Needs`.
#[test]
fn no_changed_input_panics() {
    let mut read_back = 0u64;
    for name in every_file() {
        let buf = read(&name);
        for i in program_calls(&buf) {
            let call = &buf.calls[i];
            let mut cases: Vec<TxBuf> = Vec::new();
            for j in 0..call.data.len() {
                for x in [0x01u8, 0x80, 0xff] {
                    cases.push(with_call(&buf, i, |c| c.data[j] ^= x));
                }
                cases.push(with_call(&buf, i, |c| c.data.truncate(j)));
            }
            for j in 0..call.accounts.len() {
                cases.push(with_call(&buf, i, |c| c.accounts[j] = 0));
            }
            for (k, line) in buf.logs.iter().flatten().enumerate() {
                let Some(text) = line.strip_prefix("Program data: ") else {
                    continue;
                };
                let Some(bytes) = unbase64(text) else {
                    continue;
                };
                for j in (0..bytes.len()).step_by(3) {
                    let mut changed = bytes.clone();
                    changed[j] ^= 0xff;
                    let mut b = buf.clone();
                    b.logs.as_mut().expect("the logs")[k] =
                        format!("Program data: {}", base64(&changed));
                    cases.push(b);
                }
                let mut b = buf.clone();
                b.logs.as_mut().expect("the logs")[k] =
                    format!("Program data: {}", base64(&bytes[..bytes.len() / 2]));
                cases.push(b);
            }
            for case in &cases {
                decoded(case, |d, _| {
                    for (_, why) in d.undecoded() {
                        assert!(matches!(
                            why,
                            Undecoded::Layout | Undecoded::Unbalanced | Undecoded::Needs(_)
                        ));
                    }
                });
                read_back += 1;
            }
        }
    }
    assert_eq!(read_back, 1_616, "changed transactions read");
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
