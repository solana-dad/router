//! **What the decoder reads of the bonding curve's calls**, on
//! transactions mainnet ran (`tests/data/tx/`, each a `TxBuf` file named
//! by its hash, written without the transactions' log lines, which the
//! decoder does not read), and on those transactions changed byte by byte
//! where a proof needs bytes the chain never wrote.

use std::path::Path;

use dad_decode::walk::NATIVE_MINT;
use dad_decode::{
    Address, CallAt, Decode, Decoded, Decoders, FeeKind, Kind, Launch, Scratch, TxBuf, Undecoded,
    EVENT_TAG,
};
use dad_venue::Venue;
use dad_venue_meteora_dbc::decode::{self, discriminator, Event, Form, Layout, DECODER};
use dad_venue_meteora_dbc::program::{instruction, migration, POOL_AUTHORITY, PROGRAM};
use dad_venue_meteora_dbc::MODULE;

/// The files of the transactions read here: what each is.
mod tx {
    /// A curve made (`initialize_virtual_pool_with_spl_token`), and two
    /// buys of it by two wallets (`swap`), events of the first two forms.
    pub const CREATE_TWO_BUYS: &str =
        "a7bd100525f44495d253671f39c2e371febc7ceabdef7541676c44fab6d7f352";
    /// A curve made, and its creator's buy that completes it, the fee
    /// taken in the coin.
    pub const CREATE_BUY_COMPLETES: &str =
        "9d1868144b7e8a661daf12fa2d2212af34783e3563c10fdda50ac28b7c2188ae";
    /// A curve made, and a partial fill (`swap2`, mode 1) that takes 440
    /// of the 462 lamports it was given and completes the curve.
    pub const PARTIAL_FILL_COMPLETES: &str =
        "4b9b9a8b184bbee1ed6d03b9473b7281e926402eb161afcd236acc2c27baf51b";
    /// A buy that completes a curve, logging the three forms.
    pub const BUY_COMPLETES: &str =
        "a4a71796ae65ae5affcab08e124e165bce2013d511a84744d1cde4282eb442b1";
    /// A curve made under Token-2022 (`initialize_virtual_pool_with_token2022`).
    pub const CREATE_TOKEN_2022: &str =
        "370fe49483354b293e0f6b092614c3ad5336316db5e44ce4128dd76eb9ada0b7";
    /// That curve's migration (`migration_damm_v2`).
    pub const MIGRATION_DAMM_V2: &str =
        "7b806ea3e250ef62dc340617a68937e7a29cbe60005ef998b7868e92ae2ed6e9";
    /// A curve made of a coin that withholds a fee on every transfer, and
    /// its creator's buy, which receives less than the curve sent.
    pub const TRANSFER_FEE_BUY: &str =
        "d60360e7641132712a65082c97e91ed98670e18c9932c70e8efef5fa6c60cdb4";
    /// A sale of a coin that withholds a fee on every transfer, which
    /// leaves the seller's account whole and reaches the curve's vault
    /// less the fee.
    pub const TRANSFER_FEE_SALE: &str =
        "2fde63bd98153f3f18f753d468c6427e0c11871c4db4a24771f364cdce764e79";
    /// A curve made, and a buy that pins the coins it wants (`swap2`,
    /// mode 2).
    pub const EXACT_OUT_BUY: &str =
        "38d2e58c4085cbd501d460671fbeb059b9151c9f95983e031bc428aad0fefcf6";
    /// A curve quoted in USDC made, and a buy that names a referral.
    pub const REFERRAL_BUY: &str =
        "ec784fce6be22c9737965336430c59957478e2f8c61496860971d46e383f8149";
    /// A sale of a coin under Token-2022 (`swap2`).
    pub const TOKEN_2022_SALE: &str =
        "89a284fe42c2213ad610b65d38ea6ae39b314c16de01ba5f80d05da9f8adeb79";
    /// A buy under a route on a curve quoted in a token, the program's
    /// build of two events.
    pub const ROUTED_TOKEN_QUOTE_BUY: &str =
        "669da8f6259e0dea33a9adccfb11d7a1cc412d7d86b53f472ce03836f8ee6bcf";
    /// A sale on a curve quoted in a token, routed on to SOL.
    pub const TOKEN_QUOTE_SALE: &str =
        "1a3159719b5ef0b6bbb68f2c1f80993e13cd47cd0e3611e79182aac9a0b3c0d0";
    /// A relayed sale on a curve whose coin calls a program on transfer
    /// (`swap2_with_transfer_hook`), its build's one event.
    pub const HOOK_SALE: &str = "66710c3222a8951d0ff9b6465816acd5253470975a992b568c938c9a1f963237";
    /// A routed buy on such a curve, two events of the hook forms.
    pub const HOOK_BUY: &str = "a4a97a32e05c75fd7efcc6e659ca28a142c845242ce046b1acc846b22695a1a3";
    /// A partner's claim of its trading fees (`claim_trading_fee2`), paid
    /// out of the curve's two vaults.
    pub const CLAIM: &str = "ff8131ef9511a9143b31cabba2a9b3c59635639a11dc0e5591d74f2be10cc558";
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
fn decoded<T>(buf: &TxBuf, check: impl FnOnce(&Decoded, &dad_decode::Tx<'_>) -> T) -> T {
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

/// The key of the program in `buf`.
fn program_key(buf: &TxBuf) -> u8 {
    buf.keys.iter().position(|k| *k == PROGRAM).unwrap() as u8
}

/// The places in `buf.calls` of the program's own calls, but its events.
fn own_calls(buf: &TxBuf) -> Vec<usize> {
    let program = program_key(buf);
    (0..buf.calls.len())
        .filter(|&i| buf.calls[i].program == program && !buf.calls[i].data.starts_with(&EVENT_TAG))
        .collect()
}

/// The places in `buf.calls` of the program's events of discriminator
/// `disc`.
fn events_of(buf: &TxBuf, disc: [u8; 8]) -> Vec<usize> {
    let program = program_key(buf);
    (0..buf.calls.len())
        .filter(|&i| {
            let c = &buf.calls[i];
            c.program == program
                && c.data.starts_with(&EVENT_TAG)
                && c.data.get(8..16) == Some(&disc[..])
        })
        .collect()
}

/// **The decoder is the module's venue**: its names and program are the
/// module's `Info`'s; it reads the calls alone; and the one authority of
/// every curve's vaults never trades.
#[test]
fn the_decoder_is_the_modules_venue() {
    let (identity, info) = (DECODER.identity(), MODULE.info());
    assert_eq!(
        (identity.name, identity.label, identity.aliases),
        (info.name, info.label, info.aliases)
    );
    assert_eq!(identity.programs, [info.program]);
    assert_eq!(identity.kind, Kind::Launch);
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
/// each instruction has the layout its accounts are read by.
#[test]
fn the_discriminators_are_the_hashes_of_their_names() {
    for (bytes, name) in [
        (
            discriminator::INITIALIZE_WITH_SPL_TOKEN,
            "initialize_virtual_pool_with_spl_token",
        ),
        (
            discriminator::INITIALIZE_WITH_TOKEN2022,
            "initialize_virtual_pool_with_token2022",
        ),
        (
            discriminator::INITIALIZE_WITH_TOKEN2022_TRANSFER_HOOK,
            "initialize_virtual_pool_with_token2022_transfer_hook",
        ),
        (discriminator::MIGRATE_METEORA_DAMM, "migrate_meteora_damm"),
        (discriminator::MIGRATION_DAMM_V2, "migration_damm_v2"),
    ] {
        assert_eq!(bytes, sighash("global", name), "{name}");
    }
    for (bytes, name) in [
        (discriminator::EVT_SWAP, "EvtSwap"),
        (discriminator::EVT_SWAP2, "EvtSwap2"),
        (discriminator::EVT_SWAP3, "EvtSwap3"),
        (
            discriminator::EVT_SWAP2_WITH_TRANSFER_HOOK,
            "EvtSwap2WithTransferHook",
        ),
        (
            discriminator::EVT_SWAP3_WITH_TRANSFER_HOOK,
            "EvtSwap3WithTransferHook",
        ),
        (discriminator::EVT_CURVE_COMPLETE, "EvtCurveComplete"),
        (
            discriminator::EVT_CURVE_COMPLETE_WITH_TRANSFER_HOOK,
            "EvtCurveCompleteWithTransferHook",
        ),
        (discriminator::EVT_INITIALIZE_POOL, "EvtInitializePool"),
        (
            discriminator::EVT_INITIALIZE_POOL_WITH_TRANSFER_HOOK,
            "EvtInitializePoolWithTransferHook",
        ),
    ] {
        assert_eq!(bytes, sighash("event", name), "{name}");
    }
    for (data, layout) in [
        (instruction::SWAP, Layout::Swap),
        (instruction::SWAP2, Layout::Swap),
        (instruction::SWAP2_WITH_TRANSFER_HOOK, Layout::Swap),
        (discriminator::INITIALIZE_WITH_SPL_TOKEN, Layout::Create),
        (discriminator::INITIALIZE_WITH_TOKEN2022, Layout::Create),
        (
            discriminator::INITIALIZE_WITH_TOKEN2022_TRANSFER_HOOK,
            Layout::Create,
        ),
        (discriminator::MIGRATE_METEORA_DAMM, Layout::MigrateV1),
        (discriminator::MIGRATION_DAMM_V2, Layout::MigrateV2),
    ] {
        assert_eq!(Layout::of(&data), Some(layout));
    }
    assert_eq!(Layout::of(&sighash("global", "claim_trading_fee")), None);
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

/// What Token-2022 withheld of `mint` in `account` as its fee on
/// transfer.
fn withheld(d: &Decoded, tx: &dad_decode::Tx<'_>, account: &Address, mint: &Address) -> u64 {
    d.withheld()
        .iter()
        .filter(|w| tx.key(w.account) == Some(account) && w.mint == *mint)
        .map(|w| w.atoms)
        .sum()
}

/// **Each leg's sides are what left the trader's account and what reached
/// it**: its input what the token program moved out of the account the
/// instruction names for it under the swap's call, its output what it
/// moved into the account it names for its output, less what Token-2022
/// withheld there (a coin that withholds a fee on transfer reaches it
/// less the fee). Its fees are the program's three parts, together
/// the swap's whole fee, in the coin where the curve took it from a buy's
/// output. On every recorded transaction, every leg. Seen red on a leg of
/// the event's second form (the output as the curve sent it), and on a
/// fee taken in the quote whatever the event says.
#[test]
fn each_side_is_what_left_or_reached_the_traders_account() {
    let mut checked = 0;
    for name in every_file() {
        decoded(&read(&name), |d, tx| {
            assert_eq!(d.undecoded(), [], "{name}: every call read");
            let cx = d.cx(tx).unwrap();
            for leg in d.legs() {
                let input = leg.input.account.expect("the input's account");
                let output = leg.output.account.expect("the output's account");
                assert_eq!(
                    moved(d, tx, leg.at, &leg.input.mint, &input, true),
                    leg.input.atoms,
                    "{name}: {:?} paid",
                    leg.at
                );
                let mint = leg.output.mint;
                let got =
                    moved(d, tx, leg.at, &mint, &output, false) - withheld(d, tx, &output, &mint);
                assert_eq!(got, leg.output.atoms, "{name}: {:?} got", leg.at);
                // The fees, against the latest form's whole fee and the
                // mint it was taken in.
                let e = cx
                    .events(leg.at)
                    .filter_map(|(_, data)| match Event::read(data) {
                        Some(Ok(Event::Swap(e))) => Some(e),
                        _ => None,
                    })
                    .max_by_key(|e| e.form)
                    .expect("a swap event");
                let fees: u64 = leg.fees.iter().map(|f| f.atoms).sum();
                assert_eq!(Some(fees), e.fee(), "{name}: the fees");
                let fee_mint = if e.fee_in_base {
                    leg.base.unwrap()
                } else if e.buy {
                    leg.input.mint
                } else {
                    leg.output.mint
                };
                assert!(
                    leg.fees.iter().all(|f| f.mint == fee_mint),
                    "{name}: the fees' mint"
                );
                assert_eq!(leg.reserves_after, None, "{name}: no reserves after");
                checked += 1;
            }
        });
    }
    assert_eq!(checked, 14, "legs checked");
}

/// **A coin that withholds a fee on transfer reaches the buyer less it**:
/// on its creator's buy the curve sent 71,954,123,557,919 atoms, the
/// buyer's account gained 70,694,926,395,655, and the leg is the latter,
/// the program's third event's; the trade is of what the buyer holds.
/// Seen red on the leg of the second form.
#[test]
fn a_coin_that_withholds_a_fee_reaches_the_buyer_less_it() {
    decoded(&read(tx::TRANSFER_FEE_BUY), |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        assert_eq!(
            (leg.input.atoms, leg.output.atoms),
            (1_500_000_000, 70_694_926_395_655)
        );
        let sent: u64 = d
            .transfers()
            .iter()
            .filter(|t| t.by == Some(leg.at) && t.mint == Some(leg.output.mint))
            .map(|t| t.atoms)
            .sum();
        assert_eq!(sent, 71_954_123_557_919, "what the curve sent");
        let [trade] = d.trades() else {
            panic!("one trade");
        };
        assert_eq!(trade.base.atoms, 70_694_926_395_655);
    });
}

/// **A coin that withholds a fee on transfer leaves the seller whole**:
/// on a sale of one, 5,195,662,767,545 atoms left the seller's account,
/// the curve's vault received 5,104,738,669,112 of them (Token-2022
/// withheld the rest in the vault), and the leg's input is what left the
/// seller, the program's third event's, not what the curve swapped; its
/// output the 260,228,042 lamports the seller got. Seen red on the input
/// read as what reached the vault.
#[test]
fn a_coin_that_withholds_a_fee_leaves_the_seller_whole() {
    decoded(&read(tx::TRANSFER_FEE_SALE), |d, tx| {
        let [leg] = d.legs() else {
            panic!("one leg: {:?}", d.legs());
        };
        assert_eq!(
            (leg.input.atoms, leg.output.atoms),
            (5_195_662_767_545, 260_228_042)
        );
        let (mint, seller) = (leg.input.mint, leg.input.account.unwrap());
        assert_eq!(
            moved(d, tx, leg.at, &mint, &seller, true),
            5_195_662_767_545
        );
        let paid = d
            .transfers()
            .iter()
            .find(|t| {
                t.by == Some(leg.at)
                    && t.mint == Some(mint)
                    && t.source.and_then(|k| tx.key(k)) == Some(&seller)
            })
            .expect("the seller's payment");
        let vault = *paid.destination.and_then(|k| tx.key(k)).unwrap();
        let reached = moved(d, tx, leg.at, &mint, &vault, false) - withheld(d, tx, &vault, &mint);
        assert_eq!(reached, 5_104_738_669_112, "what the curve's vault got");
    });
}

/// **The fee's mint is the one each form says, read off each form
/// alone**: a buy whose fee the curve takes from what it is given pays
/// it in the quote, one whose fee it takes from the coins it sends pays
/// it in the coin, whether the program logged the first form, the second
/// or the third: on two buys of one curve, 2,000,000 and 500,000 then
/// 8,000,000 and 2,000,000 lamports; on a creator's buy, 399,599,906,867
/// and 99,899,976,716 of its coin; on a buy of three forms,
/// 401,999,939,812 and 100,499,984,952 of its coin. Seen red on the first
/// form's and on the second form's fee taken in the quote whatever the
/// event says.
#[test]
fn the_fees_mint_is_read_off_each_form_alone() {
    let fees_of = |buf: &TxBuf| {
        decoded(buf, |d, _| {
            d.legs()
                .iter()
                .map(|l| l.fees.iter().map(|f| (f.mint, f.atoms)).collect::<Vec<_>>())
                .collect::<Vec<_>>()
        })
    };
    let forms = [
        discriminator::EVT_SWAP,
        discriminator::EVT_SWAP2,
        discriminator::EVT_SWAP3,
    ];
    let sol = NATIVE_MINT;
    let coin = addr("4DnUbqNoPn5u7XdmcriHtfxX8QM1vqnrNPfQWpQUA8zK");
    let three = addr("FF3Digo11hgKMCXHEuNkcy967dXRshLjSF4NPL9ipump");
    let mut read_off = 0;
    for (name, want) in [
        (
            tx::CREATE_TWO_BUYS,
            vec![
                vec![(sol, 2_000_000), (sol, 500_000)],
                vec![(sol, 8_000_000), (sol, 2_000_000)],
            ],
        ),
        (
            tx::CREATE_BUY_COMPLETES,
            vec![vec![(coin, 399_599_906_867), (coin, 99_899_976_716)]],
        ),
        (
            tx::BUY_COMPLETES,
            vec![vec![(three, 401_999_939_812), (three, 100_499_984_952)]],
        ),
    ] {
        let buf = read(name);
        assert_eq!(fees_of(&buf), want, "{name}");
        for keep in forms {
            if events_of(&buf, keep).is_empty() {
                continue;
            }
            let mut alone = buf.clone();
            for other in forms.iter().filter(|f| **f != keep) {
                for at in events_of(&alone, *other).into_iter().rev() {
                    remove(&mut alone, at);
                }
            }
            assert_eq!(fees_of(&alone), want, "{name}: {keep:?} alone");
            read_off += 1;
        }
    }
    assert_eq!(read_off, 7, "forms read alone");
}

/// **A swap's trader is the payer its instruction names**, its tenth
/// account, not the token account it pays from nor the transaction's fee
/// payer: on every recorded transaction, every leg; by value, the two
/// buyers of one curve, and a relayed sale's seller, whose fee another
/// wallet paid. Seen red on the trader read as the input's account.
#[test]
fn a_swaps_trader_is_the_payer_its_instruction_names() {
    let mut checked = 0;
    for name in every_file() {
        decoded(&read(&name), |d, tx| {
            for leg in d.legs() {
                let call = tx.calls.iter().find(|c| c.at() == leg.at).unwrap();
                let payer = call.accounts.get(9).and_then(|&k| tx.key(k));
                assert_eq!(payer, Some(&leg.trader), "{name}: {:?}", leg.at);
                assert_ne!(leg.input.account, Some(leg.trader), "{name}");
                checked += 1;
            }
        });
    }
    assert_eq!(checked, 14, "legs checked");
    let traders = |name: &str| {
        decoded(&read(name), |d, _| {
            d.legs().iter().map(|l| l.trader).collect::<Vec<_>>()
        })
    };
    assert_eq!(
        traders(tx::CREATE_TWO_BUYS),
        [
            addr("2fonfG5w5yJ4McSGDA3P99tiVy9u7H4jadi2f1wepHia"),
            addr("4Q8fdpFLm6qJnJzgPpmNuPVoVTuH3sbEvg2xKCryWaDE")
        ]
    );
    let seller = addr("FGZXRGfdegvFDy2nFCz6zs62jYSgnpHixs9iuwpZdQ3v");
    assert_eq!(traders(tx::HOOK_SALE), [seller]);
    assert_ne!(
        read(tx::HOOK_SALE).keys[0],
        seller,
        "another wallet paid the fee"
    );
}

/// **The swap that takes a curve to its threshold completes it**: its
/// `EvtCurveComplete` after its swap's events is a complete of the coin
/// the instruction names, on its curve, in its quote, at the swap's call;
/// a swap that leaves the curve open completes nothing. Seen red on a
/// decoder that reads no complete.
#[test]
fn the_swap_that_fills_the_curve_completes_it() {
    let completes = |name: &str| {
        decoded(&read(name), |d, _| {
            d.launches()
                .iter()
                .filter_map(|l| match l {
                    Launch::Complete(c) => Some((c.at, c.mint, c.curve, c.quote)),
                    _ => None,
                })
                .collect::<Vec<_>>()
        })
    };
    let sol = Some(NATIVE_MINT);
    for (name, at, mint, curve) in [
        (
            tx::CREATE_BUY_COMPLETES,
            5,
            "4DnUbqNoPn5u7XdmcriHtfxX8QM1vqnrNPfQWpQUA8zK",
            "Ez59UWZ6PxLvL3HH8cZAf2vPPBQAwZDpW4JGyPq435Yw",
        ),
        (
            tx::PARTIAL_FILL_COMPLETES,
            7,
            "Am9obWPZBF8ZgQ7Y1XAM3Yzznmkn8YG6uEhkoCbwA88T",
            "93XwxzGSye4QWdj6Ts3JeNrRxdvs9pW7R6do5diyeKm7",
        ),
        (
            tx::BUY_COMPLETES,
            1,
            "FF3Digo11hgKMCXHEuNkcy967dXRshLjSF4NPL9ipump",
            "9RAV1f85KGRWVGnL3WEwYPgbNmJ3oMNZdWJGHe4p174k",
        ),
    ] {
        assert_eq!(
            completes(name),
            [(CallAt::top(at), addr(mint), Some(addr(curve)), sol)],
            "{name}"
        );
    }
    for name in [tx::CREATE_TWO_BUYS, tx::TOKEN_2022_SALE, tx::EXACT_OUT_BUY] {
        assert_eq!(completes(name), [], "{name}");
    }
    // The hook pool's form of the event is a complete the same way.
    let mut hook = read(tx::BUY_COMPLETES);
    let at = events_of(&hook, discriminator::EVT_CURVE_COMPLETE)[0];
    hook.calls[at].data[8..16]
        .copy_from_slice(&discriminator::EVT_CURVE_COMPLETE_WITH_TRANSFER_HOOK);
    let read_back = decoded(&hook, |d, _| d.launches().to_vec());
    assert!(matches!(read_back.last(), Some(Launch::Complete(_))));
}

/// **A create is its event, held to its instruction**: the coin, the
/// curve and the creator its `EvtInitializePool` names, the quote the
/// instruction names, the name, symbol and address of its metadata from
/// the instruction's data, and the decimals its call gave the coin's mint.
/// Seen red on texts read one byte late.
#[test]
fn a_create_is_its_event_and_its_instruction() {
    for (name, mint, curve, creator, quote, texts) in [
        (
            tx::CREATE_BUY_COMPLETES,
            "4DnUbqNoPn5u7XdmcriHtfxX8QM1vqnrNPfQWpQUA8zK",
            "Ez59UWZ6PxLvL3HH8cZAf2vPPBQAwZDpW4JGyPq435Yw",
            "3vQYRom7GWSX3CByB92AV25L8r6orSnYCLtQmGkugyee",
            NATIVE_MINT,
            None,
        ),
        (
            tx::CREATE_TOKEN_2022,
            "FF3Digo11hgKMCXHEuNkcy967dXRshLjSF4NPL9ipump",
            "9RAV1f85KGRWVGnL3WEwYPgbNmJ3oMNZdWJGHe4p174k",
            "GGqtySzDTqHXjFvHGmxNSEray55kJpV1k2zK8owcpsUf",
            NATIVE_MINT,
            None,
        ),
        (
            tx::REFERRAL_BUY,
            "ptTNZDuvS948L9VoLBMH4hB7aK2aLpNCdBK7aFamoon",
            "DXyfR5dMLQT29CeHf8fxPM6AzUgxd11JMdApmeVTapmx",
            "14ZmvqkfaLktiWh2S7efeNpzQqQZ5RxxEae3ufepjiyp",
            addr("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
            None,
        ),
        (
            tx::CREATE_TWO_BUYS,
            "Huxt5NsDhCTecXYvinN5RktcK31PrDYoGujKSPvNgxKc",
            "EWhNGLgXzHpN8hDYaSh1Z4HXCuuVkVvdo6tRah64MHtw",
            "2fonfG5w5yJ4McSGDA3P99tiVy9u7H4jadi2f1wepHia",
            NATIVE_MINT,
            Some(texts_of(tx::CREATE_TWO_BUYS)),
        ),
    ] {
        let buf = read(name);
        decoded(&buf, |d, tx| {
            let creates: Vec<_> = d
                .launches()
                .iter()
                .filter_map(|l| match l {
                    Launch::Create(c) => Some(c),
                    _ => None,
                })
                .collect();
            let [c] = creates[..] else {
                panic!("{name}: one create: {creates:?}");
            };
            assert_eq!(
                (c.mint, c.curve, c.creator, c.quote, c.decimals),
                (
                    addr(mint),
                    Some(addr(curve)),
                    Some(addr(creator)),
                    Some(quote),
                    Some(6)
                ),
                "{name}"
            );
            assert_eq!((c.supply, c.reserves), (None, None), "{name}");
            let text = |s| d.text(tx, s).map(str::to_string);
            let read_back = (
                c.name.and_then(text).unwrap(),
                c.symbol.and_then(text).unwrap(),
                c.uri.and_then(text).unwrap(),
            );
            if let Some(want) = &texts {
                assert_eq!(&read_back, want, "{name}");
            }
            assert!(!read_back.0.is_empty() && !read_back.1.is_empty(), "{name}");
        });
    }
}

/// The three texts of the first create of `name`, read off its data by
/// hand: after the discriminator, each its length as a `u32`, then its
/// bytes.
fn texts_of(name: &str) -> (String, String, String) {
    let buf = read(name);
    let create = own_calls(&buf)
        .into_iter()
        .find(|&i| Layout::of(&buf.calls[i].data) == Some(Layout::Create))
        .unwrap();
    let data = &buf.calls[create].data;
    let mut at = 8;
    let mut next = || {
        let n = u32::from_le_bytes(data[at..at + 4].try_into().unwrap()) as usize;
        let s = String::from_utf8(data[at + 4..at + 4 + n].to_vec()).unwrap();
        at += 4 + n;
        s
    };
    (next(), next(), next())
}

/// **A migration names its pool and the program it migrates into**: the
/// coin, the quote and the curve its instruction names, the new pool at
/// its fifth account, which is the pool of the two mints under one of
/// the configs the venue publishes for the curve's migration fee options;
/// what it deposited is not stated. Seen red on the pool read at another
/// account.
#[test]
fn a_migration_names_its_pool_and_the_program_it_migrates_to() {
    decoded(&read(tx::MIGRATION_DAMM_V2), |d, _| {
        let [Launch::Migrate(m)] = d.launches() else {
            panic!("one migration: {:?}", d.launches());
        };
        let (mint, curve) = (
            addr("FF3Digo11hgKMCXHEuNkcy967dXRshLjSF4NPL9ipump"),
            addr("9RAV1f85KGRWVGnL3WEwYPgbNmJ3oMNZdWJGHe4p174k"),
        );
        let pool = addr("5u5CF5H4c2FJTNfSEzPiG5TTMbop1hZCANCs4T9tdtU6");
        assert_eq!(
            (m.mint, m.curve, m.quote, m.to, m.pool),
            (
                mint,
                Some(curve),
                Some(NATIVE_MINT),
                Some(migration::DAMM_V2_PROGRAM),
                Some(pool)
            )
        );
        assert_eq!((m.base_atoms, m.quote_atoms), (None, None));
        assert!(migration::DAMM_V2_CONFIGS
            .iter()
            .any(|c| migration::damm_v2_pool(c, &mint, &NATIVE_MINT) == Some(pool)));
        assert_eq!(d.legs(), []);
    });
}

/// **The config a call names is read where its layout puts it**: a
/// swap's second account, which its events name too; a create's first,
/// its event's; a migration's third. Seen red on a swap's read at its
/// first.
#[test]
fn the_config_a_call_names_is_its_events() {
    for name in [
        tx::CREATE_BUY_COMPLETES,
        tx::MIGRATION_DAMM_V2,
        tx::TOKEN_2022_SALE,
    ] {
        let buf = read(name);
        decoded(&buf, |d, tx| {
            let cx = d.cx(tx).unwrap();
            for i in own_calls(&buf) {
                let c = &buf.calls[i];
                let at = CallAt {
                    outer: c.outer,
                    inner: c.inner,
                };
                let Some(layout) = Layout::of(&buf.calls[i].data) else {
                    continue;
                };
                let config = decode::config(&cx, at).expect("a config");
                assert_eq!(cx.account(at, layout.config_at()), Some(&config));
                for (_, data) in cx.events(at) {
                    let named = match Event::read(data) {
                        Some(Ok(Event::Swap(e))) => e.config,
                        Some(Ok(Event::Complete(e))) => e.config,
                        Some(Ok(Event::Initialize(e))) => e.config,
                        _ => continue,
                    };
                    assert_eq!(named, config, "{name}: {at:?}");
                }
            }
        });
    }
    let config = |name: &str, at: CallAt| {
        decoded(&read(name), |d, tx| decode::config(&d.cx(tx).unwrap(), at))
    };
    assert_eq!(
        config(tx::MIGRATION_DAMM_V2, CallAt::top(0)),
        Some(addr("H4BMoBVHohz6ViYTJVf7oqWd4FRE1yFfMFobAtakvSFp")),
        "the migrated curve's config, as its create named it"
    );
    assert_eq!(
        config(tx::CREATE_TOKEN_2022, CallAt::top(0)),
        config(tx::MIGRATION_DAMM_V2, CallAt::top(0))
    );
}

/// **A swap is read from the latest of its events**, the ones before it
/// being the same swap: the program's build of two forms reads off the
/// second; with the second and third taken away, the first, whose
/// input with the fee is its last amount (the one after its parameters
/// is the input without the fee); a hook pool's swap, of its one event.
/// The instruction's amounts are a request and never read: a partial fill
/// gave 462 lamports and took 440; a swap that pins its output names the
/// most it pays, not what it paid. Seen red on the first form's input read
/// at its fee-excluded amount.
#[test]
fn a_swap_is_read_from_the_latest_of_its_events() {
    let one = |buf: &TxBuf| {
        decoded(buf, |d, _| {
            let [leg] = d.legs() else {
                panic!("one leg: {:?}", d.legs());
            };
            (leg.input.atoms, leg.output.atoms)
        })
    };
    let sale = read(tx::TOKEN_2022_SALE);
    assert_eq!(one(&sale), (53_378_919_523, 13_662_712));
    let mut first_only = sale.clone();
    for at in events_of(&sale, discriminator::EVT_SWAP2).into_iter().rev() {
        first_only.calls.remove(at);
    }
    assert_eq!(one(&first_only), (53_378_919_523, 13_662_712));
    // A buy whose fee is taken from its input, of its first form alone:
    // 1,000,000,000 lamports in, 997,500,000 of them past the fee.
    let buys = read(tx::CREATE_TWO_BUYS);
    let mut first_buy = buys.clone();
    for at in events_of(&buys, discriminator::EVT_SWAP2).into_iter().rev() {
        first_buy.calls.remove(at);
    }
    let first_legs = decoded(&first_buy, |d, _| {
        d.legs()
            .iter()
            .map(|l| (l.input.atoms, l.output.atoms))
            .collect::<Vec<_>>()
    });
    assert_eq!(
        first_legs,
        [
            (1_000_000_000, 24_882_254_083_764),
            (4_000_000_000, 89_229_432_846_383)
        ]
    );
    // The partial fill: its data asks 462, the event says 440 taken.
    let fill = read(tx::PARTIAL_FILL_COMPLETES);
    let swap = own_calls(&fill)
        .into_iter()
        .find(|&i| Layout::of(&fill.calls[i].data) == Some(Layout::Swap))
        .unwrap();
    let asked = u64::from_le_bytes(fill.calls[swap].data[8..16].try_into().unwrap());
    assert_eq!(asked, 462);
    assert_eq!(one(&fill), (440, 19_949_367_779_808_281));
    // A swap that pins its output: its data names the most it pays.
    let pinned = read(tx::EXACT_OUT_BUY);
    let swap = own_calls(&pinned)
        .into_iter()
        .find(|&i| Layout::of(&pinned.calls[i].data) == Some(Layout::Swap))
        .unwrap();
    let data = &pinned.calls[swap].data;
    let (out, most) = (
        u64::from_le_bytes(data[8..16].try_into().unwrap()),
        u64::from_le_bytes(data[16..24].try_into().unwrap()),
    );
    assert_eq!((data[24], out), (2, 208_642_632_000_000));
    assert!(most > 7_443_870_017, "the most it pays: {most}");
    assert_eq!(one(&pinned), (7_443_870_017, 208_642_632_000_000));
    // A routed buy of the build of two forms, on a curve quoted in a
    // token; a sale on one, routed on to SOL: each in the curve's quote.
    assert_eq!(
        one(&read(tx::ROUTED_TOKEN_QUOTE_BUY)),
        (19_090_144, 202_100_873_513)
    );
    assert_eq!(
        one(&read(tx::TOKEN_QUOTE_SALE)),
        (6_695_810_938_798, 72_033_102)
    );
    // A hook pool's sale, of its one event.
    assert_eq!(one(&read(tx::HOOK_SALE)), (74_597_175_253, 24_814_776));
    let forms = decoded(&read(tx::HOOK_BUY), |d, tx| {
        let cx = d.cx(tx).unwrap();
        cx.events(d.legs()[0].at)
            .filter_map(|(_, data)| match Event::read(data) {
                Some(Ok(Event::Swap(e))) => Some((e.form, e.hook)),
                _ => None,
            })
            .collect::<Vec<_>>()
    });
    assert_eq!(forms, [(Form::Second, true), (Form::Third, true)]);
}

/// **A referral is paid its part out of the vault**: the swap names its
/// account, the program pays it 2,200 of the quote at once, and the leg's
/// fees are the trading fee, the protocol's and that part, the referral's
/// paid to the owner of the account it names. Seen red on the referral's
/// fee left out of the list.
#[test]
fn a_referral_is_paid_its_part() {
    decoded(&read(tx::REFERRAL_BUY), |d, _| {
        let [leg] = d.legs() else {
            panic!("one leg");
        };
        let fees: Vec<_> = leg
            .fees
            .iter()
            .map(|f| (f.kind, f.atoms, f.recipient))
            .collect();
        let owner = addr("5wkyL2FLEcyUUgc3UeGntHTAfWfzDrVuxMnaMm7792Gk");
        let paid = d
            .transfers()
            .iter()
            .find(|t| t.by == Some(leg.at) && t.atoms == 2_200)
            .expect("the referral's payment");
        assert_eq!(paid.destination_owner, Some(owner));
        assert_eq!(
            fees,
            [
                (FeeKind::Platform, 44_000, None),
                (FeeKind::Protocol, 8_800, None),
                (FeeKind::Referral, 2_200, Some(owner))
            ]
        );
    });
}

/// **A claim out of a curve's vaults is no holder edge**: the partner's
/// trading fees leave the curve's two vaults, whose owner is the one
/// authority of every curve's vaults, which never trades: the transfers
/// are read, and no edge between two holders is made of them. Seen red
/// on the authority left out of the decoder's accounts that never trade.
#[test]
fn a_claim_out_of_a_curves_vaults_is_no_holder_edge() {
    decoded(&read(tx::CLAIM), |d, _| {
        let paid: Vec<_> = d
            .transfers()
            .iter()
            .filter(|t| t.source_owner == Some(POOL_AUTHORITY))
            .map(|t| t.atoms)
            .collect();
        assert_eq!(paid, [103_875_670_762, 302_779]);
        assert_eq!(d.holder_edges().count(), 0);
        assert_eq!((d.legs(), d.launches()), (&[][..], &[][..]));
    });
}

/// `buf` with the `i`-th account of its first call of `layout` made the
/// key at `key`.
fn with_account(buf: &TxBuf, layout: Layout, i: usize, key: u8) -> TxBuf {
    let mut b = buf.clone();
    let at = own_calls(&b)
        .into_iter()
        .find(|&c| Layout::of(&b.calls[c].data) == Some(layout))
        .unwrap();
    b.calls[at].accounts[i] = key;
    b
}

/// The key of the System program in `buf`, which no event names.
fn system(buf: &TxBuf) -> u8 {
    buf.keys
        .iter()
        .position(|k| *k == dad_decode::walk::SYSTEM_PROGRAM)
        .unwrap() as u8
}

/// **An event is held to the instruction it was logged under**: where the
/// instruction names another curve or another config than its event, a
/// create's another coin or creator, where an event is logged under an
/// instruction of no layout here or two of one form under one call, where
/// a swap's events disagree on its direction or name one that is no
/// direction, or a swap logged none, or an event is cut short, the call is
/// `Layout` and nothing of it is kept. Seen red on each check taken away.
#[test]
fn every_event_is_held_to_its_instruction() {
    let swap = read(tx::TOKEN_2022_SALE);
    let complete = read(tx::BUY_COMPLETES);
    let create = read(tx::CREATE_TOKEN_2022);
    let mut cases: Vec<(&str, TxBuf)> = vec![
        (
            "a swap's curve",
            with_account(&swap, Layout::Swap, 2, system(&swap)),
        ),
        (
            "a swap's config",
            with_account(&swap, Layout::Swap, 1, system(&swap)),
        ),
        (
            "a create's curve",
            with_account(&create, Layout::Create, 5, system(&create)),
        ),
        (
            "a create's config",
            with_account(&create, Layout::Create, 0, system(&create)),
        ),
        (
            "a create's coin",
            with_account(&create, Layout::Create, 3, system(&create)),
        ),
        (
            "a create's creator",
            with_account(&create, Layout::Create, 2, system(&create)),
        ),
    ];
    // Two creates' events under one create.
    let mut two_creates = create.clone();
    let at = events_of(&two_creates, discriminator::EVT_INITIALIZE_POOL)[0];
    let copy = two_creates.calls[at].clone();
    two_creates.calls.insert(at + 1, copy);
    let outer = two_creates.calls[at].outer;
    for c in two_creates.calls[at + 1..].iter_mut() {
        if c.outer == outer {
            c.inner = c.inner.map(|i| i + 1);
        }
    }
    cases.push(("two creates' events under one call", two_creates));
    // A complete naming another curve than its swap.
    let mut other = complete.clone();
    let at = events_of(&other, discriminator::EVT_CURVE_COMPLETE)[0];
    other.calls[at].data[16] ^= 0xff;
    cases.push(("a complete's curve", other));
    // A swap's events under an instruction of no layout here.
    let mut unknown = swap.clone();
    let at = own_calls(&unknown)[0];
    unknown.calls[at].data[..8].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
    cases.push(("an instruction of no layout", unknown));
    // Two events of one form under one call.
    let mut twice = swap.clone();
    let at = events_of(&twice, discriminator::EVT_SWAP2)[0];
    let copy = twice.calls[at].clone();
    twice.calls.insert(at + 1, copy);
    let outer = twice.calls[at].outer;
    for c in twice.calls[at + 1..].iter_mut() {
        if c.outer == outer {
            c.inner = c.inner.map(|i| i + 1);
        }
    }
    cases.push(("two events of one form", twice));
    // The first form saying a buy, the second a sale.
    let mut disagree = swap.clone();
    let at = events_of(&disagree, discriminator::EVT_SWAP)[0];
    disagree.calls[at].data[16 + 64] = 1;
    cases.push(("events that disagree on the direction", disagree));
    // A direction that is none.
    let mut neither = swap.clone();
    let at = events_of(&neither, discriminator::EVT_SWAP2)[0];
    neither.calls[at].data[16 + 64] = 2;
    cases.push(("a direction that is none", neither));
    // A swap that logged no event.
    let mut silent = swap.clone();
    for d in [discriminator::EVT_SWAP2, discriminator::EVT_SWAP] {
        for at in events_of(&silent, d).into_iter().rev() {
            silent.calls.remove(at);
        }
    }
    cases.push(("a swap that logged no event", silent));
    // An event cut short.
    let mut cut = swap.clone();
    let at = events_of(&cut, discriminator::EVT_SWAP2)[0];
    cut.calls[at].data.truncate(16 + 178);
    cases.push(("an event cut short", cut));
    for (what, buf) in &cases {
        decoded(buf, |d, _| {
            assert!(
                d.undecoded()
                    .iter()
                    .any(|(_, why)| *why == Undecoded::Layout),
                "{what}: {:?}",
                d.undecoded()
            );
            let program_records =
                d.legs().iter().filter(|l| l.program == PROGRAM).count() + d.launches().len();
            assert_eq!(program_records, 0, "{what}: nothing kept");
        });
    }
}

/// **No input makes the decoder panic**: every byte of every call of the
/// program, its events' included, set to each of a few values, and every
/// call's data cut at every length, on every recorded transaction; each
/// is read, as records, `Layout`, or nothing.
#[test]
fn no_input_makes_the_decoder_panic() {
    let mut reads = 0u64;
    for name in every_file() {
        let buf = read(&name);
        let program = program_key(&buf);
        for i in (0..buf.calls.len()).filter(|&i| buf.calls[i].program == program) {
            let len = buf.calls[i].data.len();
            for at in 0..len {
                for v in [0u8, 1, 2, 0xff] {
                    let mut b = buf.clone();
                    b.calls[i].data[at] = v;
                    decoded(&b, |_, _| ());
                    reads += 1;
                }
                let mut b = buf.clone();
                b.calls[i].data.truncate(at);
                decoded(&b, |_, _| ());
                reads += 1;
            }
        }
    }
    println!("{reads} inputs read");
    assert!(reads > 10_000, "{reads} inputs read");
}

/// The token program's calls under the program's swaps of `buf`, taken
/// away.
fn without_transfers(buf: &TxBuf) -> TxBuf {
    let mut b = buf.clone();
    let program = program_key(&b);
    let token: Vec<u8> = b
        .keys
        .iter()
        .enumerate()
        .filter(|(_, k)| {
            **k == dad_decode::walk::TOKEN_PROGRAM || **k == dad_decode::walk::TOKEN_2022_PROGRAM
        })
        .map(|(i, _)| i as u8)
        .collect();
    let swaps: Vec<(u16, Option<u16>)> = own_calls(&b)
        .into_iter()
        .filter(|&i| Layout::of(&b.calls[i].data) == Some(Layout::Swap))
        .map(|i| (b.calls[i].outer, b.calls[i].inner))
        .collect();
    // The calls right under a swap: of its top-level instruction, after
    // it, before the program's next call that is no event.
    let mut keep = Vec::new();
    let mut under: Option<u16> = None;
    for c in &b.calls {
        if c.program == program && !c.data.starts_with(&EVENT_TAG) {
            under = swaps.contains(&(c.outer, c.inner)).then_some(c.outer);
        } else if c.inner.is_none() {
            under = None;
        }
        let drop = under == Some(c.outer) && c.inner.is_some() && token.contains(&c.program);
        keep.push(!drop);
    }
    let mut k = keep.iter();
    b.calls.retain(|_| *k.next().unwrap());
    // Each top-level instruction's inner calls numbered again.
    let mut next: Option<(u16, u16)> = None;
    for c in b.calls.iter_mut() {
        if c.inner.is_none() {
            next = Some((c.outer, 0));
            continue;
        }
        let (outer, n) = next.unwrap();
        assert_eq!(c.outer, outer);
        c.inner = Some(n);
        next = Some((outer, n + 1));
    }
    b
}

/// **A swap's sides are its event's, whatever moved**: with the token
/// program's transfers under each swap taken away, every leg reads as it
/// did, a sale under Token-2022, two buys (whose instruction pins only the
/// least they take), a hook pool's sale; and with its first form taken
/// away, a swap reads off its second alone. Seen red on a decoder that
/// reads a side off the swap's transfers.
#[test]
fn a_swaps_sides_are_its_events_whatever_moved() {
    let legs = |buf: &TxBuf| {
        decoded(buf, |d, _| {
            assert_eq!(d.undecoded(), []);
            d.legs()
                .iter()
                .map(|l| (l.input.mint, l.input.atoms, l.output.mint, l.output.atoms))
                .collect::<Vec<_>>()
        })
    };
    for name in [tx::TOKEN_2022_SALE, tx::CREATE_TWO_BUYS, tx::HOOK_SALE] {
        let buf = read(name);
        let bare = without_transfers(&buf);
        assert!(
            bare.calls.len() < buf.calls.len(),
            "{name}: transfers taken"
        );
        assert_eq!(legs(&bare), legs(&buf), "{name}");
        assert!(!legs(&buf).is_empty(), "{name}");
    }
    let sale = read(tx::TOKEN_2022_SALE);
    let mut second_only = sale.clone();
    for at in events_of(&sale, discriminator::EVT_SWAP).into_iter().rev() {
        remove(&mut second_only, at);
    }
    assert_eq!(legs(&second_only), legs(&sale));
}

/// `buf` without its call at `at`, the inner calls after it under the
/// same instruction numbered again.
fn remove(buf: &mut TxBuf, at: usize) {
    let gone = buf.calls.remove(at);
    for c in buf.calls[at..].iter_mut() {
        if c.outer == gone.outer {
            c.inner = c.inner.map(|i| i - 1);
        }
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
