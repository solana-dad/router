//! The curve's parts in a pool frame, and a curve opened from them: what
//! travels is what the feed writes, and a curve opened from its frames
//! answers as the same curve opened from its account, as far as its frames
//! say.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use dad_frame::{Atoms, ClosureError, Kind, PoolFrame};
use dad_token::address::{RENT_SYSVAR, TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::pda;
use dad_token::rent::NoRate;
use dad_venue::{
    Account, Accounts, Address, Clock, Decline, Held, LegReq, Mode, Pool, Query, Refusal, Venue,
    Walk,
};
use dad_venue_pumpfun::accounts::{self, BondingCurve};
use dad_venue_pumpfun::frame::{Closure, Fees, Pre, PumpFunFrame, State};
use dad_venue_pumpfun::price::{self, NothingAfter, Reserves, Trade};
use dad_venue_pumpfun::program::{self, FEE_CONFIG, FEE_PROGRAM, GLOBAL, PROGRAM};
use dad_venue_pumpfun::{CreatorRate, Curve, ACCUMULATOR_LEN, MODULE};

const GLOBAL_BYTES: &[u8] = include_bytes!("data/global.bin");
const FEE_CONFIG_BYTES: &[u8] = include_bytes!("data/fee-config.bin");
const REAL_CURVE: &[u8] = include_bytes!("data/curve-token-quoted.bin");
const REAL_MINT: &[u8] = include_bytes!("data/curve-mint.bin");
const REAL_QUOTE_MINT: &[u8] = include_bytes!("data/quote-mint.bin");

/// The real curve's account at the length its next trade leaves it at,
/// today's 206 bytes: the forty it grows by read as a curve created
/// before the creation-slot tax.
fn grown() -> Vec<u8> {
    let mut bytes = REAL_CURVE.to_vec();
    bytes.resize(BondingCurve::LEN, 0);
    bytes
}

const REAL_CURVE_KEY: Address =
    Address::from_str_const("8Vm2r2Z7NCEd9nuR2FN3eQQJLxZ9DgufiKstbwEs9MpN");
const REAL_MINT_KEY: Address =
    Address::from_str_const("FiFdmCETsJLurcK55MhdYN7nw6zm7w4hvPg2Y4WLaNHr");
const REAL_QUOTE_KEY: Address =
    Address::from_str_const("XsCPL9dNWBMvFtTmwcCA5v3xWPSMEBCszbQdiLLq6aN");

const CLOCK: Clock = Clock {
    slot: 468_996_879,
    unix_timestamp: 1_794_000_000,
    epoch: 1_085,
};

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const TRADER: Address = key(50);

type Chain = HashMap<Address, Account>;

fn with(mut chain: Chain, key: Address, owner: Address, data: &[u8], lamports: u64) -> Chain {
    chain.insert(
        key,
        Account {
            data: Arc::from(data),
            owner,
            lamports,
        },
    );
    chain
}

fn rent_sysvar() -> Vec<u8> {
    let mut d = 5_080u64.to_le_bytes().to_vec();
    d.extend_from_slice(&1.0f64.to_le_bytes());
    d.push(50);
    d
}

/// The two configs as mainnet holds them, the `Rent` sysvar, the mint
/// the real curve is quoted in, and its coin's mint, which a leg of a
/// curve opened from its frames reads for what a transfer of it burns.
fn configs() -> Chain {
    let chain = with(Chain::new(), GLOBAL, PROGRAM, GLOBAL_BYTES, 1);
    let chain = with(chain, FEE_CONFIG, FEE_PROGRAM, FEE_CONFIG_BYTES, 1);
    let chain = with(chain, RENT_SYSVAR, key(0), &rent_sysvar(), 1);
    let chain = with(chain, REAL_MINT_KEY, TOKEN_2022_PROGRAM, REAL_MINT, 1);
    with(
        chain,
        REAL_QUOTE_KEY,
        TOKEN_2022_PROGRAM,
        REAL_QUOTE_MINT,
        1,
    )
}

fn query(chain: &Chain, input: Address, amount: u64, mode: Mode) -> Query<'_> {
    Query {
        accounts: chain,
        clock: &CLOCK,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    }
}

// --- what travels -----------------------------------------------------------------

/// A trade's frame as a feed writes it.
const SWAP: &str = r#"{"v":2,"kind":"swap","venue":"PumpFunBc","pos":[449626238,812,9],"ix":[5,-1],"signature":"sig","pool":"curve","baseMint":"mint","quoteMint":"So11111111111111111111111111111111111111112","chainTime":1790000000,"clockAgeSlots":0,"pre":{"virtualTokenReserves":"1069495473915522","virtualQuoteReserves":"30098304093","realTokenReserves":"789595473915522","realQuoteReserves":"98304093"},"trade":{"inputMint":"So11111111111111111111111111111111111111112","outputMint":"mint","inAmount":"9876","outAmount":"350927757","swapMode":"ExactOut"},"state":{"virtualTokenReserves":"1069495122987765","virtualQuoteReserves":"30098313969","realTokenReserves":"789595122987765","realQuoteReserves":"98313969","complete":false,"baseVault":"999595122987765"},"fees":{"protocolBps":95,"protocolAmount":"94","creatorBps":30,"creatorAmount":"30","cashbackBps":0},"closureHash":null,"exact":true}"#;

#[test]
fn a_taxed_swap_keeps_the_tax_inside_its_protocol_fee() {
    let taxed = SWAP.replace(
        r#""cashbackBps":0"#,
        r#""cashbackBps":0,"block0Amount":"42""#,
    );
    let frame: PoolFrame<PumpFunFrame> = serde_json::from_str(&taxed).unwrap();
    assert_eq!(serde_json::to_string(&frame).unwrap(), taxed);
    let fees = frame.fees.unwrap();
    assert_eq!(fees.protocol_amount, Atoms(94));
    assert_eq!(fees.block0_amount, Some(Atoms(42)));
}

/// The frame of a creator's change.
const CONFIG: &str = r#"{"v":2,"kind":"config","venue":"PumpFunBc","pos":[449626238,812,9],"ix":[5,-1],"signature":"sig","pool":"curve","baseMint":"mint","chainTime":1790000000,"clockAgeSlots":0,"pre":null,"closureHash":null,"set":{"creator":"new"},"exact":true}"#;

#[test]
fn a_curves_frames_read_as_its_parts_and_are_written_back_byte_for_byte() {
    let frame: PoolFrame<PumpFunFrame> = serde_json::from_str(SWAP).unwrap();
    assert_eq!(frame.kind, Kind::Swap);
    assert_eq!(frame.venue, MODULE.info().name);
    let state = frame.state.clone().unwrap();
    assert_eq!(state.virtual_token_reserves, Atoms(1_069_495_122_987_765));
    assert_eq!(state.real_quote_reserves, Atoms(98_313_969));
    assert_eq!(state.base_vault, Some(Atoms(999_595_122_987_765)));
    assert!(!state.complete);
    let pre = frame.pre.clone().unwrap();
    let fees = frame.fees.clone().unwrap();
    assert_eq!(
        (fees.protocol_bps, fees.creator_bps, fees.cashback_bps),
        (95, 30, 0)
    );
    assert_eq!(
        (fees.protocol_amount, fees.creator_amount),
        (Atoms(94), Atoms(30))
    );
    // The frame is a trade the arithmetic makes: a buy of exactly
    // 350,927,757 tokens on the reserves before takes 9,876 into the curve
    // and charges 94 and 30 on it, and leaves the reserves after.
    let before = Reserves {
        virtual_token: pre.virtual_token_reserves.0,
        virtual_quote: pre.virtual_quote_reserves.0,
        real_token: pre.real_token_reserves.0,
        real_quote: pre.real_quote_reserves.0,
        complete: false,
    };
    let rates = accounts::Fees {
        lp: 0,
        protocol: 95,
        creator: 30,
    };
    let bought = price::price(
        &before,
        rates,
        Trade::BuyExactOut(350_927_757),
        &NothingAfter,
    )
    .unwrap();
    assert_eq!((bought.moved.quote, bought.fee), (9_876, 94 + 30));
    assert_eq!(bought.amount, 10_000);
    assert_eq!(before.after(&bought.moved), Some(state.reserves()));
    assert_eq!(serde_json::to_string(&frame).unwrap(), SWAP);

    // A state without the token account's balance is written without it.
    let without = SWAP.replace(r#","baseVault":"999595122987765""#, "");
    let frame: PoolFrame<PumpFunFrame> = serde_json::from_str(&without).unwrap();
    assert_eq!(frame.state.as_ref().unwrap().base_vault, None);
    assert_eq!(serde_json::to_string(&frame).unwrap(), without);

    let config: PoolFrame<PumpFunFrame> = serde_json::from_str(CONFIG).unwrap();
    assert_eq!(config.kind, Kind::Config);
    assert_eq!(
        config.set,
        Some(BTreeMap::from([("creator".to_string(), "new".to_string())]))
    );
    assert_eq!(serde_json::to_string(&config).unwrap(), CONFIG);

    // A frame of another venue is not a curve's.
    let other = SWAP.replace("PumpFunBc", "PumpSwap");
    assert!(serde_json::from_str::<PoolFrame<PumpFunFrame>>(&other).is_err());
}

/// Every field of a part is the feed's to write: one that is missing is
/// not read as zero or as false. A field a reader does not know is not its
/// business, and is passed over.
#[test]
fn a_part_with_a_field_missing_does_not_read_and_an_unknown_one_is_passed_over() {
    let state = r#"{"virtualTokenReserves":"4","virtualQuoteReserves":"3","realTokenReserves":"2","realQuoteReserves":"1","complete":true}"#;
    let read: State = serde_json::from_str(state).unwrap();
    assert_eq!(
        read.reserves(),
        Reserves {
            virtual_token: 4,
            virtual_quote: 3,
            real_token: 2,
            real_quote: 1,
            complete: true
        }
    );
    let pre = r#"{"virtualTokenReserves":"4","virtualQuoteReserves":"3","realTokenReserves":"2","realQuoteReserves":"1"}"#;
    let read: Pre = serde_json::from_str(pre).unwrap();
    assert_eq!(
        [
            read.virtual_token_reserves,
            read.virtual_quote_reserves,
            read.real_token_reserves,
            read.real_quote_reserves
        ],
        [Atoms(4), Atoms(3), Atoms(2), Atoms(1)]
    );
    let fees = r#"{"protocolBps":95,"protocolAmount":"94","creatorBps":30,"creatorAmount":"31","cashbackBps":7}"#;
    let read: Fees = serde_json::from_str(fees).unwrap();
    assert_eq!(
        (read.protocol_bps, read.creator_bps, read.cashback_bps),
        (95, 30, 7)
    );
    assert_eq!(
        (read.protocol_amount, read.creator_amount),
        (Atoms(94), Atoms(31))
    );
    let closure = serde_json::to_string(&closure()).unwrap();
    // Each field taken out in turn.
    let without = |text: &str, field: &str| {
        let value: serde_json::Value = serde_json::from_str(text).unwrap();
        let mut map = value.as_object().unwrap().clone();
        assert!(map.remove(field).is_some(), "{field}");
        serde_json::to_string(&map).unwrap()
    };
    for field in [
        "virtualTokenReserves",
        "virtualQuoteReserves",
        "realTokenReserves",
        "realQuoteReserves",
        "complete",
    ] {
        assert!(serde_json::from_str::<State>(&without(state, field)).is_err());
    }
    for field in [
        "virtualTokenReserves",
        "virtualQuoteReserves",
        "realTokenReserves",
        "realQuoteReserves",
    ] {
        assert!(serde_json::from_str::<Pre>(&without(pre, field)).is_err());
    }
    for field in [
        "protocolBps",
        "protocolAmount",
        "creatorBps",
        "creatorAmount",
        "cashbackBps",
    ] {
        assert!(serde_json::from_str::<Fees>(&without(fees, field)).is_err());
    }
    for field in [
        "mint",
        "quoteMint",
        "baseTokenProgram",
        "quoteTokenProgram",
        "creator",
        "isCashback",
        "isMayhemMode",
        "baseDecimals",
        "quoteDecimals",
    ] {
        assert!(serde_json::from_str::<Closure>(&without(&closure, field)).is_err());
    }
    // A field from a later producer.
    let with_more = |text: &str| text.replacen('{', r#"{"somethingNew":1,"#, 1);
    assert!(serde_json::from_str::<State>(&with_more(state)).is_ok());
    assert!(serde_json::from_str::<Pre>(&with_more(pre)).is_ok());
    assert!(serde_json::from_str::<Fees>(&with_more(fees)).is_ok());
    assert_eq!(
        serde_json::from_str::<Closure>(&with_more(&closure)).unwrap(),
        self::closure()
    );
}

const A: &str = "So11111111111111111111111111111111111111112";
const B: &str = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
const C: &str = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";

fn closure() -> Closure {
    Closure {
        mint: C.into(),
        quote_mint: A.into(),
        base_token_program: C.into(),
        quote_token_program: B.into(),
        creator: B.into(),
        is_cashback: false,
        is_mayhem_mode: false,
        base_decimals: 6,
        quote_decimals: 9,
    }
}

/// The hash every producer and every reader computes for a closure: the
/// same sixteen digits in every build, another for any field that changes
/// and for another pool.
#[test]
fn a_closure_hashes_to_the_number_every_reader_computes() {
    let hash = closure().hash(A).unwrap();
    assert_eq!(hash, "678e4a80146e657d");
    let variants: [fn(&mut Closure); 9] = [
        |c| c.mint = A.into(),
        |c| c.quote_mint = C.into(),
        |c| c.base_token_program = B.into(),
        |c| c.quote_token_program = C.into(),
        |c| c.creator = A.into(),
        |c| c.is_cashback = true,
        |c| c.is_mayhem_mode = true,
        |c| c.base_decimals = 9,
        |c| c.quote_decimals = 6,
    ];
    let mut seen = vec![hash];
    for (n, change) in variants.iter().enumerate() {
        let mut other = closure();
        change(&mut other);
        let hash = other.hash(A).unwrap();
        assert!(!seen.contains(&hash), "field {n} does not move the hash");
        seen.push(hash);
    }
    assert!(!seen.contains(&closure().hash(B).unwrap()));
    // A field that is not a key is named.
    for (spoil, field) in [
        (
            (|c: &mut Closure| c.mint = "x".into()) as fn(&mut Closure),
            "mint",
        ),
        (|c| c.quote_mint = "x".into(), "quoteMint"),
        (|c| c.base_token_program = "x".into(), "baseTokenProgram"),
        (|c| c.quote_token_program = "x".into(), "quoteTokenProgram"),
        (|c| c.creator = "x".into(), "creator"),
    ] {
        let mut bad = closure();
        spoil(&mut bad);
        assert_eq!(bad.hash(A), Err(ClosureError::BadKey(field)));
    }
    assert_eq!(closure().hash("nowhere"), Err(ClosureError::BadKey("pool")));

    // The order of the fields is part of the hash: a closure whose five
    // keys and two flags all differ, and the same with two of them
    // swapped, each pinned.
    let distinct = Closure {
        mint: "FiFdmCETsJLurcK55MhdYN7nw6zm7w4hvPg2Y4WLaNHr".into(),
        quote_mint: "XsCPL9dNWBMvFtTmwcCA5v3xWPSMEBCszbQdiLLq6aN".into(),
        base_token_program: C.into(),
        quote_token_program: B.into(),
        creator: "7XAJNaUaWL6HfovmDTy1qYSMfUrVF1U2UUJet5X4PadC".into(),
        is_cashback: true,
        is_mayhem_mode: false,
        base_decimals: 6,
        quote_decimals: 8,
    };
    let pool = "8Vm2r2Z7NCEd9nuR2FN3eQQJLxZ9DgufiKstbwEs9MpN";
    let distinct_hash = distinct.hash(pool).unwrap();
    assert_eq!(distinct_hash, "0b0d0461c81efa2c");
    let swapped: [fn(&mut Closure); 4] = [
        |c| std::mem::swap(&mut c.mint, &mut c.quote_mint),
        |c| std::mem::swap(&mut c.base_token_program, &mut c.quote_token_program),
        |c| std::mem::swap(&mut c.quote_token_program, &mut c.creator),
        |c| std::mem::swap(&mut c.is_cashback, &mut c.is_mayhem_mode),
    ];
    for (n, swap) in swapped.iter().enumerate() {
        let mut other = distinct.clone();
        swap(&mut other);
        assert_ne!(other.hash(pool).unwrap(), distinct_hash, "swap {n}");
    }

    // The closure in its frame.
    let text = r#"{"mint":"TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb","quoteMint":"So11111111111111111111111111111111111111112","baseTokenProgram":"TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb","quoteTokenProgram":"TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA","creator":"TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA","isCashback":false,"isMayhemMode":false,"baseDecimals":6,"quoteDecimals":9}"#;
    assert_eq!(serde_json::to_string(&closure()).unwrap(), text);
    assert_eq!(serde_json::from_str::<Closure>(text).unwrap(), closure());
}

/// A `config` frame changes the creator and nothing else.
#[test]
fn a_config_changes_the_creator_and_nothing_else() {
    let set = |pairs: &[(&str, &str)]| -> BTreeMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    };
    let changed = closure().with_set(&set(&[("creator", A)])).unwrap();
    assert_eq!(changed.creator, A);
    assert_eq!(
        Closure {
            creator: B.into(),
            ..changed.clone()
        },
        closure()
    );
    assert_ne!(changed.hash(A).unwrap(), closure().hash(A).unwrap());
    assert_eq!(closure().with_set(&set(&[])), Some(closure()));
    assert_eq!(closure().with_set(&set(&[("mint", A)])), None);
    assert_eq!(
        closure().with_set(&set(&[("creator", A), ("isCashback", "true")])),
        None
    );
}

/// What a trade says of the curve's creator rate: the creator's and the
/// cashback's together, next to the protocol's; nothing when it was charged
/// nothing at all.
#[test]
fn a_trade_says_what_it_was_charged_unless_it_was_exempt() {
    let fees = |protocol_bps: u64, creator_bps: u64, cashback_bps: u64| Fees {
        protocol_bps,
        protocol_amount: Atoms(1),
        block0_amount: None,
        creator_bps,
        creator_amount: Atoms(1),
        cashback_bps,
    };
    assert_eq!(
        fees(95, 30, 0).creator_rate(),
        Some(CreatorRate::Charged {
            protocol_bps: 95,
            creator_bps: 30
        })
    );
    assert_eq!(
        fees(95, 0, 30).creator_rate(),
        Some(CreatorRate::Charged {
            protocol_bps: 95,
            creator_bps: 30
        })
    );
    assert_eq!(
        fees(95, 70, 30).creator_rate(),
        Some(CreatorRate::Charged {
            protocol_bps: 95,
            creator_bps: 100
        })
    );
    // One rate is enough to say something.
    assert!(fees(95, 0, 0).creator_rate().is_some());
    assert!(fees(0, 30, 0).creator_rate().is_some());
    assert!(fees(0, 0, 30).creator_rate().is_some());
    assert_eq!(fees(0, 0, 0).creator_rate(), None);
}

// --- a curve from its frames ------------------------------------------------------

/// The closure and the state of the real curve, as its account has them.
fn real_parts() -> (Closure, State) {
    let account = BondingCurve::decode(REAL_CURVE).unwrap();
    let closure = Closure {
        mint: REAL_MINT_KEY.to_string(),
        quote_mint: REAL_QUOTE_KEY.to_string(),
        base_token_program: TOKEN_2022_PROGRAM.to_string(),
        quote_token_program: TOKEN_2022_PROGRAM.to_string(),
        creator: account.creator.unwrap().to_string(),
        is_cashback: account.is_cashback_coin.unwrap(),
        is_mayhem_mode: account.is_mayhem_mode.unwrap(),
        base_decimals: 6,
        quote_decimals: 8,
    };
    let state = State {
        virtual_token_reserves: Atoms(account.virtual_token_reserves),
        virtual_quote_reserves: Atoms(account.virtual_quote_reserves),
        real_token_reserves: Atoms(account.real_token_reserves),
        real_quote_reserves: Atoms(account.real_quote_reserves),
        complete: account.complete,
        base_vault: None,
    };
    (closure, state)
}

/// The three trades a curve has, at sizes the real curve fills.
const TRADES: [(bool, u64, Mode); 3] = [
    (true, 5_000_000, Mode::ExactIn),
    (true, 1_000_000_000, Mode::ExactOut),
    (false, 7_000_000_000, Mode::ExactIn),
];

fn answers(pool: &dyn Pool, chain: &Chain) -> Vec<Result<(u64, u64), Refusal>> {
    TRADES
        .iter()
        .map(|&(buy, amount, mode)| {
            let input = if buy { REAL_QUOTE_KEY } else { REAL_MINT_KEY };
            pool.quote(&query(chain, input, amount, mode))
                .map(|q| (q.amount, q.fee_amount))
        })
        .collect()
}

/// The real curve, opened from its account.
fn from_its_account() -> (Chain, Arc<dyn Pool>) {
    let held = with(
        with(configs(), REAL_CURVE_KEY, PROGRAM, &grown(), 1_696_720),
        REAL_MINT_KEY,
        TOKEN_2022_PROGRAM,
        REAL_MINT,
        1,
    );
    let candidate = MODULE.derive(&REAL_MINT_KEY).pop().unwrap();
    let pool = MODULE.open(&candidate, &held).unwrap();
    (held, pool)
}

/// **A curve opened from its frames answers as the curve opened from its
/// account**, where the caller knows the curve's own creator rate: from
/// its creation, or from what its last trade was charged. The real curve
/// charges 100 basis points of its own against the fee program's 30.
#[test]
fn a_curve_from_its_frames_quotes_as_the_curve_from_its_account() {
    let chain = configs();
    let (held, from_account) = from_its_account();
    let expected = answers(&*from_account, &held);
    assert!(expected.iter().all(Result::is_ok), "{expected:?}");

    let (closure, state) = real_parts();
    let open =
        |rate: CreatorRate| Curve::from_frame(REAL_CURVE_KEY, &closure, &state, rate).unwrap();
    // The frames need neither the curve's account nor its mint held.
    let at_its_rate = open(CreatorRate::Known(100));
    assert_eq!(answers(&at_its_rate, &chain), expected);
    assert_eq!(at_its_rate.key(), from_account.key());
    assert_eq!(at_its_rate.pair(), from_account.pair());
    assert_eq!(*at_its_rate.reserves(), state.reserves());
    // Its last trade was charged the fee program's 95 and 100 to the
    // creator: the 100 is its own.
    let charged = |protocol_bps: u64, creator_bps: u64| {
        answers(
            &open(CreatorRate::Charged {
                protocol_bps,
                creator_bps,
            }),
            &chain,
        )
    };
    assert_eq!(charged(95, 100), expected);

    // No rate of its own: the fee program's row, another number.
    let at_the_row = answers(&open(CreatorRate::Known(0)), &chain);
    assert!(at_the_row.iter().all(Result::is_ok));
    for (row, own) in at_the_row.iter().zip(&expected) {
        assert_ne!(row, own);
    }
    // A last trade charged the row's own rates says the curve has none.
    assert_eq!(charged(95, 30), at_the_row);
    // The creator's rate is compared with the row's creator column, not
    // with its protocol one: 95 to the creator is a rate of the curve's.
    assert_ne!(charged(95, 95), at_the_row);
    assert_ne!(charged(95, 95), expected);

    // A last trade charged another protocol rate than the row's was not
    // charged from this row. It says nothing of the curve, and neither
    // side is priced: the curve's account would say.
    for (protocol_bps, creator_bps) in [(50, 100), (96, 100), (0, 30), (94, 30)] {
        for answer in charged(protocol_bps, creator_bps) {
            assert_eq!(answer, Err(Refusal::NotHeld(REAL_CURVE_KEY)));
        }
    }
}

/// On a coin that pays cashback the trader is charged the creator's share
/// all the same, and a trade states it as the cashback's: the two together
/// are the rate.
#[test]
fn a_cashback_coins_trade_is_read_with_its_cashback() {
    let chain = configs();
    let (closure, state) = real_parts();
    let cashback = Closure {
        is_cashback: true,
        ..closure
    };
    let fees = |creator_bps: u64, cashback_bps: u64| Fees {
        protocol_bps: 95,
        protocol_amount: Atoms(1),
        block0_amount: None,
        creator_bps,
        creator_amount: Atoms(1),
        cashback_bps,
    };
    let quote = |rate: CreatorRate| {
        let curve = Curve::from_frame(REAL_CURVE_KEY, &cashback, &state, rate).unwrap();
        answers(&curve, &chain)
    };
    let own = quote(CreatorRate::Known(100));
    assert_eq!(quote(fees(0, 100).creator_rate().unwrap()), own);
    assert_eq!(quote(fees(70, 30).creator_rate().unwrap()), own);
    assert_ne!(quote(fees(0, 30).creator_rate().unwrap()), own);
    assert_eq!(
        quote(fees(0, 30).creator_rate().unwrap()),
        quote(CreatorRate::Known(0))
    );
    // The two rates add without wrapping.
    assert_eq!(
        fees(u64::MAX, 2).creator_rate(),
        Some(CreatorRate::Charged {
            protocol_bps: 95,
            creator_bps: u64::MAX
        })
    );
}

/// What the frames do not say is refused, never made up: a closure of
/// another curve, a field that is not a key, wrapped SOL under another
/// program than its own.
#[test]
fn a_closure_that_is_not_the_curves_does_not_open() {
    let (closure, state) = real_parts();
    let open = |pool: Address, closure: &Closure| {
        Curve::from_frame(pool, closure, &state, CreatorRate::Known(0)).map(|c| c.key())
    };
    assert_eq!(open(REAL_CURVE_KEY, &closure), Ok(REAL_CURVE_KEY));
    assert_eq!(
        open(key(9), &closure),
        Err(Refusal::Degenerate("the curve is not this mint's"))
    );
    type Spoil = fn(&mut Closure);
    let fields: [(Spoil, &str); 5] = [
        (|c| c.mint = "x".into(), "the closure's mint does not read"),
        (
            |c| c.quote_mint = "x".into(),
            "the closure's quote mint does not read",
        ),
        (
            |c| c.base_token_program = "x".into(),
            "the closure's base token program does not read",
        ),
        (
            |c| c.quote_token_program = "x".into(),
            "the closure's quote token program does not read",
        ),
        (
            |c| c.creator = "x".into(),
            "the closure's creator does not read",
        ),
    ];
    for (spoil, words) in fields {
        let mut bad = closure.clone();
        spoil(&mut bad);
        assert_eq!(open(REAL_CURVE_KEY, &bad), Err(Refusal::Degenerate(words)));
    }
    // A curve quoted in SOL names wrapped SOL, or the zero key as its
    // account does: either way its quote is native, under SPL Token.
    let sol_mint = key(60);
    let sol_curve = program::bonding_curve(&sol_mint).unwrap();
    for quote in [WRAPPED_SOL_MINT, Address::default()] {
        let closure = Closure {
            mint: sol_mint.to_string(),
            quote_mint: quote.to_string(),
            base_token_program: TOKEN_PROGRAM.to_string(),
            quote_token_program: TOKEN_PROGRAM.to_string(),
            ..closure.clone()
        };
        let curve = Curve::from_frame(sol_curve, &closure, &state, CreatorRate::Known(0)).unwrap();
        let pair = curve.pair();
        assert_eq!(pair.quote.mint, WRAPPED_SOL_MINT);
        assert!(pair.quote.native && !pair.base.native);
        let elsewhere = Closure {
            quote_token_program: TOKEN_2022_PROGRAM.to_string(),
            ..closure
        };
        assert_eq!(
            open(sol_curve, &elsewhere),
            Err(Refusal::Degenerate(
                "the closure names another token program for wrapped SOL"
            ))
        );
    }
}

/// Each field of the closure and of the state lands where it belongs: a
/// curve whose two token programs differ, opened both ways, builds the
/// same legs; and its reserves are the state's, the real quote included.
#[test]
fn every_field_of_the_frames_is_the_curves() {
    // A coin under SPL Token quoted in the recorded Token-2022 mint, that
    // pays cashback: its trades name the creator's vault.
    let mint = key(61);
    let pool = program::bonding_curve(&mint).unwrap();
    let creator = key(70);
    let mut bytes = vec![0u8; 206];
    bytes[..8].copy_from_slice(&program::account::BONDING_CURVE);
    for (i, reserve) in [
        937_556_518_266_435u64,
        107_041_627_570,
        800_000_000_000_000,
        50_000,
    ]
    .iter()
    .enumerate()
    {
        bytes[8 + 8 * i..16 + 8 * i].copy_from_slice(&reserve.to_le_bytes());
    }
    bytes[49..81].copy_from_slice(creator.as_ref());
    bytes[82] = 1;
    bytes[83..115].copy_from_slice(REAL_QUOTE_KEY.as_ref());
    let mut plain_mint = vec![0u8; 82];
    plain_mint[44] = 6;
    plain_mint[45] = 1;
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let chain = with(
        with(
            with(configs(), pool, PROGRAM, &bytes, 1_696_720),
            mint,
            TOKEN_PROGRAM,
            &plain_mint,
            1,
        ),
        accumulator,
        PROGRAM,
        &[0u8; ACCUMULATOR_LEN],
        1,
    );
    let from_account = MODULE
        .open(&MODULE.derive(&mint).pop().unwrap(), &chain)
        .unwrap();
    let closure = Closure {
        mint: mint.to_string(),
        quote_mint: REAL_QUOTE_KEY.to_string(),
        base_token_program: TOKEN_PROGRAM.to_string(),
        quote_token_program: TOKEN_2022_PROGRAM.to_string(),
        creator: creator.to_string(),
        is_cashback: true,
        is_mayhem_mode: false,
        base_decimals: 6,
        quote_decimals: 8,
    };
    let state = State {
        virtual_token_reserves: Atoms(937_556_518_266_435),
        virtual_quote_reserves: Atoms(107_041_627_570),
        real_token_reserves: Atoms(800_000_000_000_000),
        real_quote_reserves: Atoms(50_000),
        complete: false,
        base_vault: None,
    };
    let from_frame = Curve::from_frame(pool, &closure, &state, CreatorRate::Known(0)).unwrap();
    assert_eq!(from_frame.pair(), from_account.pair());
    assert_eq!(from_frame.pair().base.token_program, TOKEN_PROGRAM);
    assert_eq!(from_frame.pair().quote.token_program, TOKEN_2022_PROGRAM);
    assert!(!from_frame.trades_v3());
    for (input, output) in [(REAL_QUOTE_KEY, mint), (mint, REAL_QUOTE_KEY)] {
        let req = LegReq {
            trader: TRADER,
            recipient: TRADER,
            payer: TRADER,
            input,
            output,
            amount_in: 1_000_000,
            amount_out: 1_000,
            slippage_bps: 100,
            mode: Mode::ExactIn,
            walk_steps: None,
            walk: Walk::WIDEST,
        };
        let (theirs, ours) = (
            from_account.leg(&req, &chain, &CLOCK).unwrap(),
            from_frame.leg(&req, &chain, &CLOCK).unwrap(),
        );
        assert_eq!(ours.swap, theirs.swap);
        assert_eq!(ours.token_accounts, theirs.token_accounts);
        assert_eq!(
            (ours.source, ours.destination),
            (theirs.source, theirs.destination)
        );
        // The compute: the curve from its frames reads its quote's mint
        // under Token-2022 at its leg, and counts its coin's under SPL
        // Token, a transfer and what a wallet's account adds to one, as
        // the curve from its account does off the mint. Not knowing its
        // account, it declares besides what moving the curve's rent and
        // extending an account of an earlier length burn.
        assert_eq!(
            ours.compute_units,
            theirs.compute_units + 1_975 + 10,
            "{input}"
        );
    }
    // The real quote is what a sale can be paid from: 50,000 atoms, where
    // the virtual quote would pay a million times more.
    let sale = |tokens: u64| {
        let q = query(&chain, mint, tokens, Mode::ExactIn);
        (from_account.quote(&q), from_frame.quote(&q))
    };
    let (theirs, ours) = sale(400_000_000);
    assert!(theirs.is_ok());
    assert_eq!(ours, theirs);
    let (theirs, ours) = sale(500_000_000);
    assert_eq!(theirs, Err(Refusal::NoDepth));
    assert_eq!(ours, theirs);
}

/// The flags of a curve's frames are the curve's: a coin that pays cashback
/// trades V2, a mayhem coin has nothing past its last token, and a complete
/// curve does not trade.
#[test]
fn the_flags_of_its_frames_are_the_curves() {
    let (closure, state) = real_parts();
    let chain = configs();
    let open = |closure: &Closure, state: &State| {
        Curve::from_frame(REAL_CURVE_KEY, closure, state, CreatorRate::Known(100)).unwrap()
    };
    let cashback = Closure {
        is_cashback: true,
        ..closure.clone()
    };
    let mayhem = Closure {
        is_mayhem_mode: true,
        ..closure.clone()
    };
    assert!(open(&closure, &state).trades_v3());
    assert!(!open(&cashback, &state).trades_v3());
    assert!(open(&mayhem, &state).trades_v3());

    // Past the curve's last token only a plain coin goes on.
    let with_vault = State {
        base_vault: Some(Atoms(state.real_token_reserves.0 + 200_000_000_000_000)),
        ..state.clone()
    };
    let past = query(
        &chain,
        REAL_QUOTE_KEY,
        state.real_token_reserves.0 + 1_000_000,
        Mode::ExactOut,
    );
    assert!(open(&closure, &with_vault).quote(&past).is_ok());
    assert_eq!(
        open(&mayhem, &with_vault).quote(&past),
        Err(Refusal::NoDepth)
    );
    assert_eq!(
        open(&cashback, &with_vault).quote(&past),
        Err(Refusal::NoDepth)
    );

    let done = State {
        complete: true,
        ..state.clone()
    };
    assert_eq!(
        open(&closure, &done).quote(&query(&chain, REAL_QUOTE_KEY, 5_000_000, Mode::ExactIn)),
        Err(Refusal::Inactive("the curve is complete"))
    );
    // A state with no virtual reserves is not a curve's, whatever is held.
    for empty in [
        State {
            virtual_token_reserves: Atoms(0),
            ..state.clone()
        },
        State {
            virtual_quote_reserves: Atoms(0),
            ..state.clone()
        },
    ] {
        assert_eq!(
            open(&closure, &empty).quote(&query(
                &Chain::new(),
                REAL_QUOTE_KEY,
                5_000_000,
                Mode::ExactIn
            )),
            Err(Refusal::Degenerate("the curve has no virtual reserves"))
        );
    }
}

/// **The balance of the curve's token account is the frame's, or nobody's.**
/// A frame's state is of one moment: where it carries the balance, the
/// buy past the curve's last token is priced on it; where it does not, the
/// account is named as not held, and the caller's own copy of it, which is
/// of another moment, is not read in its place.
#[test]
fn the_token_accounts_balance_is_the_frames_own() {
    let (closure, mut state) = real_parts();
    let chain = configs();
    let vault = pda::ata(&REAL_CURVE_KEY, &TOKEN_2022_PROGRAM, &REAL_MINT_KEY).unwrap();
    let balance = state.real_token_reserves.0 + 200_000_000_000_000;
    // More than the curve has left: the buy goes on past its last token.
    let past = state.real_token_reserves.0 + 1_000_000;
    let ask = |pool: &dyn Pool, chain: &Chain| {
        pool.quote(&query(chain, REAL_QUOTE_KEY, past, Mode::ExactOut))
            .map(|q| q.amount)
    };
    let open = |state: &State| {
        Curve::from_frame(REAL_CURVE_KEY, &closure, state, CreatorRate::Known(100)).unwrap()
    };
    let mut account = vec![0u8; 165];
    account[..32].copy_from_slice(REAL_MINT_KEY.as_ref());
    account[32..64].copy_from_slice(REAL_CURVE_KEY.as_ref());
    account[64..72].copy_from_slice(&balance.to_le_bytes());
    account[108] = 1;
    let holding = with(chain.clone(), vault, TOKEN_2022_PROGRAM, &account, 1);

    // The curve opened from its account reads the caller's copy.
    let (held, from_account) = from_its_account();
    let held = with(held, vault, TOKEN_2022_PROGRAM, &account, 1);
    let expected = ask(&*from_account, &held).unwrap();
    assert!(from_account
        .reads(&REAL_QUOTE_KEY, Walk::WIDEST, &held)
        .contains(&vault));

    // The frame does not say: not held, whatever the caller holds.
    let bare = open(&state);
    assert_eq!(ask(&bare, &chain), Err(Refusal::NotHeld(vault)));
    assert_eq!(ask(&bare, &holding), Err(Refusal::NotHeld(vault)));
    // The frame says: that balance, with nothing held and nothing read.
    state.base_vault = Some(Atoms(balance));
    let told = open(&state);
    assert_eq!(ask(&told, &chain), Ok(expected));
    for curve in [&bare, &told] {
        let reads = curve.reads(&REAL_QUOTE_KEY, Walk::WIDEST, &chain);
        assert!(!reads.contains(&vault));
        // The fee config, the `Global`, the `Rent` sysvar and the quote's
        // mint, which lives under Token-2022.
        assert_eq!(reads, vec![FEE_CONFIG, GLOBAL, RENT_SYSVAR, REAL_QUOTE_KEY]);
    }
    state.base_vault = Some(Atoms(balance + 50_000_000_000_000));
    assert_ne!(ask(&open(&state), &holding), Ok(expected));

    // A swap applied to the curve moves the frame's balance as it moves
    // the account's.
    let first = query(&chain, REAL_QUOTE_KEY, 5_000_000, Mode::ExactIn);
    let (_, after_told) = told.quote_after(&first).unwrap().unwrap();
    let (_, after_account) = from_account
        .quote_after(&query(&held, REAL_QUOTE_KEY, 5_000_000, Mode::ExactIn))
        .unwrap()
        .unwrap();
    let after = ask(&*after_account, &held).unwrap();
    assert_eq!(ask(&*after_told, &chain), Ok(after));
    assert_ne!(after, expected);

    // A state whose token account holds fewer tokens than a buy takes is
    // not the curve's: there is no curve after that swap.
    state.base_vault = Some(Atoms(10));
    let short = open(&state);
    assert!(short.quote(&first).is_ok());
    assert_eq!(
        short.quote_after(&first).map(|after| after.map(|_| ())),
        Some(Err(Refusal::Degenerate(
            "the curve after the swap does not fit a u64"
        )))
    );
}

/// What a frame-opened curve reads of the caller: on a curve quoted in an
/// SPL Token mint, no mint; on one quoted in SOL, none either.
#[test]
fn a_curve_from_its_frames_reads_only_what_it_asks_for() {
    let (closure, state) = real_parts();
    let plain_quote = Closure {
        quote_token_program: TOKEN_PROGRAM.to_string(),
        ..closure
    };
    let curve =
        Curve::from_frame(REAL_CURVE_KEY, &plain_quote, &state, CreatorRate::Known(0)).unwrap();
    assert_eq!(
        curve.reads(&REAL_QUOTE_KEY, Walk::WIDEST, &Chain::new()),
        vec![FEE_CONFIG, GLOBAL, RENT_SYSVAR]
    );
    // And it quotes with exactly those held: no mint.
    let mut chain = configs();
    chain.remove(&REAL_QUOTE_KEY);
    assert!(curve
        .quote(&query(&chain, REAL_QUOTE_KEY, 5_000_000, Mode::ExactIn))
        .is_ok());
}

/// **A curve opened from a frame does not know what its account holds**:
/// the rent a trade may add is budgeted as the whole rent of the account
/// at its full length, 206 bytes. The curve a swap leaves owes nothing.
#[test]
fn a_curve_from_a_frame_budgets_the_rent_it_cannot_know() {
    let (closure, state) = real_parts();
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let chain = with(configs(), accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
    let curve =
        Curve::from_frame(REAL_CURVE_KEY, &closure, &state, CreatorRate::Known(100)).unwrap();
    let req = LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        input: REAL_QUOTE_KEY,
        output: REAL_MINT_KEY,
        amount_in: 5_000_000,
        amount_out: 1,
        slippage_bps: 100,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    };
    let leg = curve.leg(&req, &chain, &CLOCK).unwrap();
    // (128 + 206) bytes at 5,080 lamports.
    assert_eq!(leg.payer_rent, 1_696_720);
    assert_eq!(curve.rent_deficit(&chain), Some(1_696_720));
    // Without the `Rent` sysvar, at the ceiling of 6,960.
    let mut no_rent = chain.clone();
    no_rent.remove(&RENT_SYSVAR);
    assert_eq!(curve.rent_deficit(&no_rent), Some((128 + 206) * 6_960));
    // A sysvar that does not read has no rate.
    let odd = with(chain.clone(), RENT_SYSVAR, key(0), &[1, 2, 3], 1);
    assert_eq!(curve.rent_deficit(&odd), None);
    assert_eq!(
        curve.leg(&req, &odd, &CLOCK),
        Err(Decline::Config(NoRate::NotTheSysvar.reason()))
    );
    // Nor has one that says more than the highest rate the chain has
    // charged, 6,960 a byte: it is budgeted at that rate, and at none
    // above it.
    let mut says = rent_sysvar();
    says[..8].copy_from_slice(&6_960u64.to_le_bytes());
    let highest_rate = says.clone();
    let highest = with(chain.clone(), RENT_SYSVAR, key(0), &highest_rate, 1);
    assert_eq!(curve.rent_deficit(&highest), Some((128 + 206) * 6_960));
    says[..8].copy_from_slice(&6_961u64.to_le_bytes());
    let above = with(chain.clone(), RENT_SYSVAR, key(0), &says, 1);
    assert_eq!(curve.rent_deficit(&above), None);
    assert_eq!(
        curve.leg(&req, &above, &CLOCK),
        Err(Decline::Config(NoRate::AboveTheCeiling.reason()))
    );

    // The curve opened from its account builds the same instruction, and
    // knows its lamports: it holds its rent, and owes nothing.
    let (held, from_account) = from_its_account();
    let held = with(held, accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
    let theirs = from_account.leg(&req, &held, &CLOCK).unwrap();
    assert_eq!(leg.swap, theirs.swap);
    assert_eq!(leg.token_accounts, theirs.token_accounts);
    assert_eq!(theirs.payer_rent, 0);

    let (_, after) = curve
        .quote_after(&query(&chain, REAL_QUOTE_KEY, 5_000_000, Mode::ExactIn))
        .unwrap()
        .unwrap();
    assert_eq!(after.leg(&req, &chain, &CLOCK).unwrap().payer_rent, 0);

    // Where another wallet pays, what the curve lacks is sent to it ahead
    // of the trade: a number, never a ceiling. A curve from a frame reads
    // its account for it, and names the account where the caller does
    // not hold it.
    let payer = key(52);
    let paid = LegReq { payer, ..req };
    assert_eq!(
        curve.leg(&paid, &chain, &CLOCK),
        Err(Decline::NotHeld(REAL_CURVE_KEY))
    );
    // The account as it is on chain lacks nothing: nothing is sent.
    let leg = curve.leg(&paid, &held, &CLOCK).unwrap();
    assert_eq!((leg.payer_rent, leg.before.len()), (0, 0));
    assert_eq!(leg.swap.data, theirs.swap.data);
    // Seven lamports short: seven are sent, by the payer.
    let short = with(held.clone(), REAL_CURVE_KEY, PROGRAM, &grown(), 1_696_713);
    let leg = curve.leg(&paid, &short, &CLOCK).unwrap();
    assert_eq!((leg.payer_rent, leg.before.len()), (7, 1));
    assert_eq!(leg.before[0].accounts[0].pubkey, payer);
    assert_eq!(leg.before[0].accounts[1].pubkey, REAL_CURVE_KEY);
    assert_eq!(leg.before[0].data[4..], 7u64.to_le_bytes());
    // At the highest rate the chain has charged the leg sends what the
    // sysvar says the account lacks, the difference on its (128 + 206)
    // bytes; on a sysvar above that rate nothing is sent, and the leg is
    // declined.
    let leg = curve
        .leg(
            &paid,
            &with(held.clone(), RENT_SYSVAR, key(0), &highest_rate, 1),
            &CLOCK,
        )
        .unwrap();
    assert_eq!((leg.payer_rent, leg.before.len()), (627_920, 1));
    assert_eq!(
        curve.leg(
            &paid,
            &with(held.clone(), RENT_SYSVAR, key(0), &says, 1),
            &CLOCK
        ),
        Err(Decline::Config(NoRate::AboveTheCeiling.reason()))
    );
    // This curve is quoted in a token and owes nothing: a copy of its
    // account lacks more than the rent of today's length only where it is
    // longer, and is declined there too. Of 240 bytes, it lacks the rent
    // of (128 + 240) bytes, 1,869,440: holding 172,720 it is sent
    // 1,696,720, and holding a lamport less, nothing.
    let mut longer = grown();
    longer.resize(240, 0);
    let leg = curve
        .leg(
            &paid,
            &with(held.clone(), REAL_CURVE_KEY, PROGRAM, &longer, 172_720),
            &CLOCK,
        )
        .unwrap();
    assert_eq!((leg.payer_rent, leg.before.len()), (1_696_720, 1));
    for lamports in [172_719, 0] {
        assert!(matches!(
            curve.leg(
                &paid,
                &with(held.clone(), REAL_CURVE_KEY, PROGRAM, &longer, lamports),
                &CLOCK
            ),
            Err(Decline::Layout(_))
        ));
    }
    // An account that is not the program's is not the curve's.
    let not_ours = with(held.clone(), REAL_CURVE_KEY, key(9), REAL_CURVE, 1);
    assert!(matches!(
        curve.leg(&paid, &not_ours, &CLOCK),
        Err(Decline::Layout(_))
    ));
    // The curve a swap leaves lacks nothing, and reads nothing for it.
    let leg = after.leg(&paid, &chain, &CLOCK).unwrap();
    assert_eq!((leg.payer_rent, leg.before.len()), (0, 0));
    // The trader's own leg is budgeted as before, account or not.
    assert_eq!(
        curve.leg(&req, &held, &CLOCK).unwrap().payer_rent,
        1_696_720
    );
}

/// **A curve quoted in SOL, opened from a frame, under another payer.**
/// On such a curve the account's lamports are its rent, its real
/// reserves and the fees it holds for sweeping. What it lacks is counted
/// on the account's own numbers, which are of the account's moment: the
/// frame's reserves are of another.
#[test]
fn a_sol_curve_from_a_frame_counts_what_its_account_lacks_on_the_account() {
    let (mut closure, state) = real_parts();
    closure.quote_mint = WRAPPED_SOL_MINT.to_string();
    closure.quote_token_program = TOKEN_PROGRAM.to_string();
    let curve = Curve::from_frame(REAL_CURVE_KEY, &closure, &state, CreatorRate::Known(0)).unwrap();
    assert!(curve.pair().quote.native);
    // The account as it is a moment after the frame: quoted in SOL, with
    // other real reserves than the frame's, and fees held.
    let mut bytes = grown();
    bytes[83..115].fill(0);
    let reserves = 7_000_000_123u64;
    assert_ne!(reserves, state.real_quote_reserves.0);
    bytes[32..40].copy_from_slice(&reserves.to_le_bytes());
    bytes[125..133].copy_from_slice(&700u64.to_le_bytes());
    bytes[133..141].copy_from_slice(&300u64.to_le_bytes());
    let account = BondingCurve::decode(&bytes).unwrap();
    assert_eq!(account.real_quote_reserves, reserves);
    assert_eq!(
        (account.creator_fee, account.protocol_fees),
        (Some(700), Some(300))
    );
    // Its rent, (128 + 206) bytes at 5,080 lamports, and what is not its
    // rent.
    let whole = 1_696_720 + reserves + 1_000;
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let payer = key(52);
    let paid = LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer,
        input: WRAPPED_SOL_MINT,
        output: REAL_MINT_KEY,
        amount_in: 5_000_000,
        amount_out: 1,
        slippage_bps: 100,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    };
    // What a copy lacks, or `None` where it lacks more than the rent of an
    // account of today's length, 1,696,720, and the leg is declined: by a
    // lamport and by all of it.
    let own = LegReq {
        payer: TRADER,
        ..paid
    };
    let today = 1_696_720;
    // A copy longer than today's account: (128 + 240) bytes.
    let mut longer = bytes.clone();
    longer.resize(240, 0);
    let whole_longer = 1_869_440 + reserves + 1_000;
    for (bytes, lamports, lacking) in [
        (&bytes[..], whole, Some(0)),
        (&bytes[..], whole + 5, Some(0)),
        (&bytes[..], whole - 9, Some(9)),
        (&bytes[..], whole - today, Some(today)),
        (&bytes[..], whole - today - 1, None),
        (&bytes[..], 0, None),
        // A copy of an older length lacks the rent of today's, and the
        // bound is today's too, not its own length's: one of the first
        // curves' 49 bytes, which has no fees, holding its (128 + 49)
        // bytes of rent, and holding its reserves alone.
        (&bytes[..49], reserves + 899_160, Some(today - 899_160)),
        (&bytes[..49], reserves, Some(today)),
        (&bytes[..49], reserves - 1, None),
        // One of 140 bytes counts no fee either.
        (&bytes[..140], reserves, Some(today)),
        (&bytes[..140], reserves - 1, None),
        // One of 166, the length before the creation-slot tax, holding
        // its rent at that length, its reserves and its fees: it lacks
        // the forty bytes the trade grows it by.
        (&bytes[..166], reserves + 1_000 + 1_493_520, Some(203_200)),
        // A longer copy lacks the rent of its own length, and is sent no
        // more than the rent of today's.
        (&longer[..], whole_longer, Some(0)),
        (&longer[..], whole_longer - today, Some(today)),
        (&longer[..], whole_longer - today - 1, None),
        (&longer[..], reserves + 1_000, None),
    ] {
        let what = format!("{} bytes, {lamports} lamports", bytes.len());
        let chain = with(configs(), accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
        let chain = with(chain, REAL_CURVE_KEY, PROGRAM, bytes, lamports);
        match (curve.leg(&paid, &chain, &CLOCK), lacking) {
            (Ok(leg), Some(lacking)) => {
                assert_eq!(leg.payer_rent, lacking, "{what}");
                assert_eq!(leg.before.len(), usize::from(lacking > 0), "{what}");
                if lacking > 0 {
                    assert_eq!(leg.before[0].data[4..], lacking.to_le_bytes(), "{what}");
                }
            }
            (Err(Decline::Layout(_)), None) => {}
            (leg, _) => panic!("{what}: {leg:?}"),
        }
        // The trader's own leg does not read the account, on any copy:
        // the whole rent of one, as a ceiling.
        assert_eq!(
            curve.leg(&own, &chain, &CLOCK).unwrap().payer_rent,
            today,
            "{what}"
        );
    }
}

/// **The curve a swap leaves on a curve opened from a frame.** Such a
/// curve does not know its account. Where the caller holds the account
/// when the swap is applied, from before it, the curve the swap leaves
/// carries what the account still lacks, by the rule of a curve opened
/// from its account: nothing where the account held what the curve owed,
/// and what it was behind by where it held less, of which each trade
/// takes the rent at most. Where the caller does not hold the account,
/// it is taken to hold what the curve owes, as every account the program
/// has made does, and the swap to settle it.
#[test]
fn the_curve_a_swap_leaves_on_a_frame_reads_the_account_where_it_is_held() {
    let (mut closure, state) = real_parts();
    closure.quote_mint = WRAPPED_SOL_MINT.to_string();
    closure.quote_token_program = TOKEN_PROGRAM.to_string();
    let curve = Curve::from_frame(REAL_CURVE_KEY, &closure, &state, CreatorRate::Known(0)).unwrap();
    // The account: quoted in SOL, with reserves of its own moment and
    // fees held.
    let mut bytes = grown();
    bytes[83..115].fill(0);
    let reserves = 7_000_000_123u64;
    bytes[32..40].copy_from_slice(&reserves.to_le_bytes());
    bytes[125..133].copy_from_slice(&700u64.to_le_bytes());
    bytes[133..141].copy_from_slice(&300u64.to_le_bytes());
    let owed = reserves + 1_000;
    let today = 1_696_720;
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let not_held = with(configs(), accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
    let own = LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        input: WRAPPED_SOL_MINT,
        output: REAL_MINT_KEY,
        amount_in: 5_000_000,
        amount_out: 1,
        slippage_bps: 100,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    };
    let paid = LegReq {
        payer: key(52),
        ..own
    };
    let swap = |curve: &dyn Pool, chain: &Chain| {
        curve
            .quote_after(&query(chain, WRAPPED_SOL_MINT, 5_000_000, Mode::ExactIn))
            .unwrap()
            .unwrap()
            .1
    };
    for short in [0, 1, 1_000_000, today, today + 1, 2_000_000, owed] {
        let held = with(
            not_held.clone(),
            REAL_CURVE_KEY,
            PROGRAM,
            &bytes,
            owed - short,
        );
        // The first trade is budgeted the rent whole, the account held
        // or not.
        for chain in [&held, &not_held] {
            assert_eq!(curve.leg(&own, chain, &CLOCK).unwrap().payer_rent, today);
        }
        // The account held when the swaps are applied: after each, what
        // it lacked less a rent more. The curve a swap leaves reads no
        // account for it.
        let mut after = swap(&curve, &held);
        for swaps in 1..4u64 {
            let what = format!("behind by {short}, after {swaps} swaps");
            let lacks = (today + short).saturating_sub(swaps * today);
            for chain in [&held, &not_held] {
                assert_eq!(
                    after.leg(&own, chain, &CLOCK).unwrap().payer_rent,
                    lacks.min(today),
                    "{what}"
                );
                match (after.leg(&paid, chain, &CLOCK), lacks <= today) {
                    (Ok(leg), true) => {
                        assert_eq!(leg.payer_rent, lacks, "{what}");
                        assert_eq!(leg.before.len(), usize::from(lacks > 0), "{what}");
                    }
                    (Err(Decline::Layout(_)), false) => {}
                    (leg, _) => panic!("{what}: {leg:?}"),
                }
            }
            after = swap(&*after, &held);
        }
        // The account not held when the swap is applied, or one that is
        // not the program's: the swap is taken to settle it, whatever the
        // caller comes to hold after.
        let not_ours = with(
            not_held.clone(),
            REAL_CURVE_KEY,
            key(9),
            &bytes,
            owed - short,
        );
        for applied_on in [&not_held, &not_ours] {
            let after = swap(&curve, applied_on);
            for chain in [&held, &not_held] {
                assert_eq!(after.leg(&own, chain, &CLOCK).unwrap().payer_rent, 0);
                let leg = after.leg(&paid, chain, &CLOCK).unwrap();
                assert_eq!((leg.payer_rent, leg.before.len()), (0, 0));
            }
        }
    }
}

/// **A curve moves to its next frame without being opened again.** The
/// same curve at another state and with another creator rate answers as
/// one opened from that state, and what the first knew of its account
/// (nothing: it came from a frame) stays what it was.
#[test]
fn a_curve_moves_to_its_next_state() {
    let (closure, state) = real_parts();
    let chain = configs();
    let first = Curve::from_frame(REAL_CURVE_KEY, &closure, &state, CreatorRate::Known(0)).unwrap();
    let later = State {
        virtual_token_reserves: Atoms(state.virtual_token_reserves.0 - 1_000_000_000_000),
        virtual_quote_reserves: Atoms(state.virtual_quote_reserves.0 + 7_000_000),
        real_token_reserves: Atoms(state.real_token_reserves.0 - 1_000_000_000_000),
        real_quote_reserves: Atoms(state.real_quote_reserves.0 + 7_000_000),
        complete: false,
        base_vault: Some(Atoms(state.real_token_reserves.0 + 5_000_000_000_000)),
    };
    let moved = first.at(&later, CreatorRate::Known(100));
    let opened =
        Curve::from_frame(REAL_CURVE_KEY, &closure, &later, CreatorRate::Known(100)).unwrap();
    assert_eq!(answers(&moved, &chain), answers(&opened, &chain));
    assert_ne!(answers(&moved, &chain), answers(&first, &chain));
    assert_eq!(*moved.reserves(), later.reserves());
    assert_eq!(moved.key(), first.key());
    assert_eq!(moved.pair(), first.pair());
    assert_eq!(moved.vault(), first.vault());
    assert_eq!(moved.rent_deficit(&chain), opened.rent_deficit(&chain));
    // The buy past the curve reads the new state's balance.
    let past = query(
        &chain,
        REAL_QUOTE_KEY,
        later.real_token_reserves.0 + 1_000_000,
        Mode::ExactOut,
    );
    assert_eq!(moved.quote(&past), opened.quote(&past));
    assert!(moved.quote(&past).is_ok());
    // The first curve is still at its own state, which states no balance.
    let past_the_first = query(
        &chain,
        REAL_QUOTE_KEY,
        state.real_token_reserves.0 + 1_000_000,
        Mode::ExactOut,
    );
    assert_eq!(
        first.quote(&past_the_first),
        Err(Refusal::NotHeld(first.vault()))
    );
}

/// A source that names its accounts as a whole, as a caller that follows
/// the curve does: they stand still.
struct Standing<'a>(&'a Chain);

impl Accounts for Standing<'_> {
    fn get(&self, key: &Address) -> Held {
        Accounts::get(self.0, key)
    }

    fn moment(&self) -> u64 {
        1
    }

    fn supply_moment(&self) -> u64 {
        1
    }
}

/// **A curve at another state keeps nothing the first worked out**: a
/// creator rate of its own is in what the first worked out of the fees, and
/// the curve at the next state has another.
#[test]
fn a_curve_at_its_next_state_works_out_nothing_of_the_first() {
    let (closure, state) = real_parts();
    let chain = configs();
    let standing = Standing(&chain);
    let mut first =
        Curve::from_frame(REAL_CURVE_KEY, &closure, &state, CreatorRate::Known(0)).unwrap();
    first.work_out(&standing);
    let moved = first.at(&state, CreatorRate::Known(500));
    for input in [REAL_QUOTE_KEY, REAL_MINT_KEY] {
        let q = query(&chain, input, 1_000_000_000, Mode::ExactIn);
        let at_the_moment = moved.quote(&Query {
            accounts: &standing,
            ..q
        });
        assert!(at_the_moment.is_ok());
        assert_eq!(at_the_moment, moved.quote(&q));
        assert_ne!(at_the_moment, first.quote(&q), "the rates differ");
    }
}

/// The configs, with the creation-slot tax of `Global` at 250 basis
/// points.
fn taxed() -> Chain {
    let mut global = GLOBAL_BYTES.to_vec();
    global[1_096..1_104].copy_from_slice(&250u64.to_le_bytes());
    with(configs(), GLOBAL, PROGRAM, &global, 1)
}

/// **A curve opened from its frames reads the slot of its creation off
/// the caller's copy of its account**: the two fields never change once
/// the curve is created. Where the caller holds no copy, while the tax
/// is above zero its quotes carry it, the most any of its trades is
/// charged: a buy is paid fewer tokens, a pinned buy costs more, a sale
/// pays less. A copy of 166 bytes, a curve from before the tax, has it
/// quoted without; one written as created at the clock's slot, by a
/// wallet that is not the trader, with.
#[test]
fn a_curve_from_its_frames_reads_its_creation_off_its_account() {
    let (closure, state) = real_parts();
    let open =
        |rate: CreatorRate| Curve::from_frame(REAL_CURVE_KEY, &closure, &state, rate).unwrap();
    let (untaxed, taxed) = (configs(), taxed());
    let with_the_tax = answers(&open(CreatorRate::Known(100)), &taxed);
    let without = answers(&open(CreatorRate::Known(100)), &untaxed);
    let pairs: Vec<_> = with_the_tax
        .iter()
        .zip(&without)
        .map(|(taxed, untaxed)| (taxed.clone().unwrap().0, untaxed.clone().unwrap().0))
        .collect();
    assert!(pairs[0].0 < pairs[0].1, "{pairs:?}");
    assert!(pairs[1].0 > pairs[1].1, "{pairs:?}");
    assert!(pairs[2].0 < pairs[2].1, "{pairs:?}");
    let held = with(
        taxed.clone(),
        REAL_CURVE_KEY,
        PROGRAM,
        REAL_CURVE,
        1_493_520,
    );
    assert_eq!(answers(&open(CreatorRate::Known(100)), &held), without);
    let mut created = grown();
    created[166..174].copy_from_slice(&CLOCK.slot.to_le_bytes());
    created[174..206].copy_from_slice(key(77).as_ref());
    let held = with(taxed, REAL_CURVE_KEY, PROGRAM, &created, 1_696_720);
    assert_eq!(answers(&open(CreatorRate::Known(100)), &held), with_the_tax);
}

/// **A trade in its coin's creation slot is charged the protocol's rate
/// and the tax together, and is read as charged from the row**: its
/// creator rate says what any other trade of the row says of the curve.
/// With no tax such a rate is another row's, as before; and every other
/// rate than the row's, or the row's and the tax, is still another
/// row's.
#[test]
fn a_trade_charged_the_creation_slot_tax_is_read_as_charged_from_the_row() {
    let (closure, state) = real_parts();
    let open =
        |rate: CreatorRate| Curve::from_frame(REAL_CURVE_KEY, &closure, &state, rate).unwrap();
    let charged = |chain: &Chain, protocol_bps: u64, creator_bps: u64| {
        answers(
            &open(CreatorRate::Charged {
                protocol_bps,
                creator_bps,
            }),
            chain,
        )
    };
    let (untaxed, taxed) = (configs(), taxed());
    // No tax: the row's rate and 250 more is no rate of this row.
    for answer in charged(&untaxed, 95 + 250, 100) {
        assert_eq!(answer, Err(Refusal::NotHeld(REAL_CURVE_KEY)));
    }
    // The tax at 250: a trade of the creation slot was charged 345, and
    // its creator rate, the curve's own 100 or the row's 30, reads as
    // that of a trade charged 95.
    let own = answers(&open(CreatorRate::Known(100)), &taxed);
    let none_of_its_own = answers(&open(CreatorRate::Known(0)), &taxed);
    assert!(own.iter().chain(&none_of_its_own).all(Result::is_ok));
    assert_eq!(charged(&taxed, 95 + 250, 100), own);
    assert_eq!(charged(&taxed, 95, 100), own);
    assert_eq!(charged(&taxed, 95 + 250, 30), none_of_its_own);
    // Any other protocol rate is another row's.
    for protocol_bps in [250, 96, 94, 95 + 249, 95 + 251, 95 + 2 * 250, 0] {
        for answer in charged(&taxed, protocol_bps, 100) {
            assert_eq!(
                answer,
                Err(Refusal::NotHeld(REAL_CURVE_KEY)),
                "{protocol_bps}"
            );
        }
    }
}
