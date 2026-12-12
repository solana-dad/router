//! **A curve opened from its create's transaction**, reading no account
//! of its own: the creates of mainnet (`tests/data/created/`, see the
//! folder's README) and the creator's buy each carried, which the program
//! ran on the curve the create had just made. The curve opened from the
//! create's event and what the create wrote prices that buy at the
//! program's number, to the atom, as the event of the buy states it.

use std::collections::HashMap;
use std::sync::Arc;

use dad_frame::Atoms;
use dad_token::address::{RENT_SYSVAR, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{
    Account, Address, Clock, Decline, Leg, LegReq, Mode, Pool, Query, Quoted, Refusal, Walk,
};
use dad_venue_pumpfun::decode::{CreateEvent, TradeEvent};
use dad_venue_pumpfun::frame::{Created, State, TypedClosure};
use dad_venue_pumpfun::program::{FEE_CONFIG, FEE_PROGRAM, GLOBAL, PROGRAM};
use dad_venue_pumpfun::Curve;
use serde_json::Value;

type Chain = HashMap<Address, Account>;

const PUMP_MINT: Address = Address::from_str_const("pumpCmXqMfrsAkQ5r49WcJnRayYRqmXz6ae8H7H9Dfn");

fn data(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/data/created/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn hex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).unwrap())
        .collect()
}

fn with(chain: &mut Chain, key: Address, owner: Address, data: Vec<u8>) {
    chain.insert(
        key,
        Account {
            data: Arc::from(data),
            owner,
            lamports: 1,
        },
    );
}

fn rent_sysvar() -> Vec<u8> {
    let mut d = 6_960u64.to_le_bytes().to_vec();
    d.extend_from_slice(&2.0f64.to_le_bytes());
    d.push(50);
    d
}

/// The program's two configs as mainnet held them after these creates,
/// the `Rent` sysvar, and PUMP's mint: what any curve's quotes read. No
/// curve and no token account of one.
fn configs() -> Chain {
    let mut chain = Chain::new();
    with(&mut chain, GLOBAL, PROGRAM, data("global.bin"));
    with(&mut chain, FEE_CONFIG, FEE_PROGRAM, data("fee-config.bin"));
    with(&mut chain, RENT_SYSVAR, Address::default(), rent_sysvar());
    with(
        &mut chain,
        PUMP_MINT,
        TOKEN_2022_PROGRAM,
        data("pump-mint.bin"),
    );
    chain
}

/// One create of `tests/data/created`, read as a reader of its
/// transaction reads it.
struct Create {
    slot: u64,
    curve: Address,
    closure: TypedClosure,
    /// The curve as the create left it, before the creator's buy.
    state: State,
    created: Created,
    /// The creator's buy: its two amounts, and its event.
    buy: (u64, u64),
    trade: TradeEvent,
}

fn create(name: &str) -> Create {
    let v: Value = serde_json::from_slice(&data(&format!("{name}.json"))).unwrap();
    let key = |v: &Value| -> Address { v.as_str().unwrap().parse().unwrap() };
    let event = CreateEvent::read(&hex(v["createEvent"].as_str().unwrap())).unwrap();
    let trade = TradeEvent::read(&hex(v["tradeEvent"].as_str().unwrap())).unwrap();
    // `create_v2` names the quote's mint and its token program after its
    // sixteen accounts on a curve quoted in a token.
    let accounts = v["createAccounts"].as_array().unwrap();
    let quote_token_program = accounts.get(18).map_or(TOKEN_PROGRAM, key);
    let closure = TypedClosure::of_create(&event, quote_token_program, 6, 6).unwrap();
    // The curve's token account after the transaction, and what the
    // creator's buy took out of it: what the create put in.
    let vault = v["curveVaultAfter"].as_u64().unwrap() + trade.token_amount;
    let state = State {
        virtual_token_reserves: Atoms(event.virtual_token_reserves.unwrap()),
        virtual_quote_reserves: Atoms(event.virtual_quote_reserves.unwrap()),
        real_token_reserves: Atoms(event.real_token_reserves.unwrap()),
        real_quote_reserves: Atoms(0),
        complete: false,
        base_vault: Some(Atoms(vault)),
    };
    let created = Created {
        slot: v["slot"].as_u64().unwrap(),
        exempt: event.creator.unwrap(),
        creator_fee_bps: event.creator_fee_bps.unwrap_or(0),
        lamports: v["curveLamportsAfter"].as_u64().unwrap(),
        data_len: v["curveSpace"].as_u64().unwrap() as usize,
        held_fees: 0,
    };
    let buy = hex(v["buyData"].as_str().unwrap());
    let amount = |at: usize| u64::from_le_bytes(buy[at..at + 8].try_into().unwrap());
    Create {
        slot: created.slot,
        curve: key(&v["curve"]),
        closure,
        state,
        created,
        buy: (amount(8), amount(16)),
        trade,
    }
}

fn clock(c: &Create) -> Clock {
    Clock {
        slot: c.slot,
        unix_timestamp: c.trade.timestamp,
        epoch: c.slot / 432_000,
    }
}

fn ask(
    pool: &dyn Pool,
    chain: &Chain,
    clock: &Clock,
    input: Address,
    amount: u64,
    mode: Mode,
) -> Result<Quoted, Refusal> {
    pool.quote(&Query {
        accounts: chain,
        clock,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    })
}

/// **A Custom Pairs create quoted in PUMP**, a Token-2022 mint, and its
/// creator's `buy_exact_quote_in_v2` in the same transaction: the spend
/// buys what the event of the buy says, at the protocol's 95 basis points
/// and the curve's own creator rate of 1, which its create's event states.
#[test]
fn a_custom_pairs_create_prices_its_creators_buy_to_the_atom() {
    let c = create("custom-pair");
    assert_eq!(c.closure.quote_mint, PUMP_MINT);
    assert_eq!(c.closure.quote_token_program, TOKEN_2022_PROGRAM);
    assert_eq!(c.created.creator_fee_bps, 1);
    let curve = Curve::created(c.curve, &c.closure, &c.state, &c.created).unwrap();
    let chain = configs();
    let (spend, _min_out) = c.buy;
    let quoted = ask(&curve, &chain, &clock(&c), PUMP_MINT, spend, Mode::ExactIn).unwrap();
    assert_eq!(quoted.amount, 139_137_224_511_317);
    assert_eq!(quoted.amount, c.trade.token_amount);
    // At the row's creator rate instead of the curve's own: another
    // number. The curve's own rate is the create's.
    let row = Created {
        creator_fee_bps: 0,
        ..c.created
    };
    let at_the_row = Curve::created(c.curve, &c.closure, &c.state, &row).unwrap();
    assert_ne!(
        ask(
            &at_the_row,
            &chain,
            &clock(&c),
            PUMP_MINT,
            spend,
            Mode::ExactIn
        ),
        Ok(quoted)
    );
    // The quote's mint is read for what a transfer of it takes: without
    // it the curve names it, and has no number.
    let mut without = chain.clone();
    without.remove(&PUMP_MINT);
    assert_eq!(
        ask(
            &curve,
            &without,
            &clock(&c),
            PUMP_MINT,
            spend,
            Mode::ExactIn
        ),
        Err(Refusal::NotHeld(PUMP_MINT))
    );
}

/// **A Mayhem coin's create quoted in SOL** and its creator's `buy_v2`
/// of an exact number of tokens: the program took what its event says,
/// the curve's sol amount and the two fees on top.
#[test]
fn a_mayhem_create_prices_its_creators_buy_to_the_atom() {
    let c = create("mayhem");
    assert!(c.closure.is_mayhem_mode);
    let curve = Curve::created(c.curve, &c.closure, &c.state, &c.created).unwrap();
    let (tokens, _max) = c.buy;
    assert_eq!(tokens, c.trade.token_amount);
    let sol = dad_token::address::WRAPPED_SOL_MINT;
    let quoted = ask(&curve, &configs(), &clock(&c), sol, tokens, Mode::ExactOut).unwrap();
    assert_eq!(
        quoted.amount,
        c.trade.sol_amount + c.trade.fee + c.trade.creator_fee
    );
}

/// **What the create's account says of the creation-slot tax**: a curve
/// created at today's length states its slot and its exempt creator, and
/// a trade in that slot by another wallet pays the tax the `Global`
/// names, one in the next slot does not; a curve of a shorter length, made
/// before the tax, never pays it.
#[test]
fn a_created_curve_knows_its_creation_slot() {
    let c = create("custom-pair");
    let mut chain = configs();
    // A `Global` that charges the tax: the module's own recording of
    // one of today's length, its rate written to 250 basis points.
    let mut taxed = std::fs::read(format!(
        "{}/tests/data/global.bin",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap();
    taxed[1_096..1_104].copy_from_slice(&250u64.to_le_bytes());
    with(&mut chain, GLOBAL, PROGRAM, taxed);
    let spend = c.buy.0;
    let at = |created: &Created, slot: u64| {
        let curve = Curve::created(c.curve, &c.closure, &c.state, created).unwrap();
        let clock = Clock { slot, ..clock(&c) };
        ask(&curve, &chain, &clock, PUMP_MINT, spend, Mode::ExactIn)
            .unwrap()
            .amount
    };
    let today = Created {
        data_len: dad_venue_pumpfun::accounts::BondingCurve::LEN,
        ..c.created
    };
    let in_its_slot = at(&today, c.slot);
    let next = at(&today, c.slot + 1);
    assert!(in_its_slot < next, "{in_its_slot} {next}");
    // The account the create made here is of the length before the tax.
    assert_eq!(at(&c.created, c.slot), next);
}

/// **A buy past the curve's last token** on a curve opened from its
/// create: the create's token account holds the tokens the migration puts
/// into the pool, the state's, and the buy goes on at the pool's price
/// past the real tokens, as on a curve whose account and token account
/// the caller holds. The created curve reads neither.
#[test]
fn a_created_curve_prices_a_buy_past_its_last_token_on_its_token_account() {
    let c = create("custom-pair");
    let curve = Curve::created(c.curve, &c.closure, &c.state, &c.created).unwrap();
    let chain = configs();
    assert!(!chain.contains_key(&c.curve));
    let past = ask(
        &curve,
        &chain,
        &clock(&c),
        PUMP_MINT,
        u64::MAX / 4,
        Mode::ExactIn,
    )
    .unwrap();
    assert!(past.amount > c.state.real_token_reserves.0, "{past:?}");
    // What it is priced on is the state's balance: a state without it
    // names the token account, which nobody here holds.
    let bare = State {
        base_vault: None,
        ..c.state.clone()
    };
    let without = Curve::created(c.curve, &c.closure, &bare, &c.created).unwrap();
    let vault =
        dad_token::pda::ata(&c.curve, &c.closure.base_token_program, &c.closure.mint).unwrap();
    assert_eq!(
        ask(
            &without,
            &chain,
            &clock(&c),
            PUMP_MINT,
            u64::MAX / 4,
            Mode::ExactIn
        ),
        Err(Refusal::NotHeld(vault))
    );
}

/// The curve from a typed closure is the curve from the closure's text.
#[test]
fn the_typed_closure_opens_the_curve_its_text_does() {
    let c = create("custom-pair");
    let t = &c.closure;
    let text = dad_venue_pumpfun::frame::Closure {
        mint: t.mint.to_string(),
        quote_mint: t.quote_mint.to_string(),
        base_token_program: t.base_token_program.to_string(),
        quote_token_program: t.quote_token_program.to_string(),
        creator: t.creator.to_string(),
        is_cashback: t.is_cashback,
        is_mayhem_mode: t.is_mayhem_mode,
        base_decimals: t.base_decimals,
        quote_decimals: t.quote_decimals,
    };
    assert_eq!(text.typed(), Ok(*t));
    let rate = dad_venue_pumpfun::CreatorRate::Known(1);
    let typed = Curve::from_typed_frame(c.curve, t, &c.state, rate).unwrap();
    let read = Curve::from_frame(c.curve, &text, &c.state, rate).unwrap();
    let chain = configs();
    for amount in [1u64, 1_000_000, c.buy.0, u64::MAX / 8] {
        assert_eq!(
            ask(&typed, &chain, &clock(&c), PUMP_MINT, amount, Mode::ExactIn),
            ask(&read, &chain, &clock(&c), PUMP_MINT, amount, Mode::ExactIn),
        );
    }
    let mut bad = text.clone();
    bad.creator = "not a key".into();
    assert!(Curve::from_frame(c.curve, &bad, &c.state, rate).is_err());
}

/// A buy of `amount` of `input` on `curve`, its leg as `chain` holds the
/// accounts it reads.
fn leg_of(
    curve: &Curve,
    chain: &Chain,
    clock: &Clock,
    input: Address,
    amount: u64,
) -> Result<Leg, Decline> {
    let trader = Address::new_from_array([7; 32]);
    curve.leg(
        &LegReq {
            trader,
            recipient: trader,
            payer: trader,
            input,
            output: curve.pair().other(&input).unwrap().mint,
            amount_in: amount,
            amount_out: 1,
            slippage_bps: 100,
            mode: Mode::ExactIn,
            walk_steps: None,
            walk: Walk::WIDEST,
        },
        chain,
        clock,
    )
}

/// What a leg reads besides: the configs, with the `Rent` sysvar at the
/// rate mainnet charges, 6,960 lamports a byte for an exempt account.
fn leg_configs() -> Chain {
    let mut chain = configs();
    let mut rent = 6_960u64.to_le_bytes().to_vec();
    rent.extend_from_slice(&1.0f64.to_le_bytes());
    rent.push(50);
    with(&mut chain, RENT_SYSVAR, Address::default(), rent);
    chain
}

/// **A leg on a curve opened from its create reads no coin**: the coin,
/// of Token-2022, is one the program made, its metadata in its mint and
/// nobody to update it, and the leg is declared at the costliest such a
/// coin can be where the caller does not hold its mint; at what the mint
/// is, under that, where it does. The same on the Mayhem coin quoted in
/// SOL and on the Custom Pairs coin quoted in PUMP, whose own mint, of
/// Token-2022 and not the program's, the leg still reads and names.
#[test]
fn a_leg_on_a_created_curve_is_declared_without_its_coin() {
    for (name, coin, input) in [
        (
            "mayhem",
            "mayhem-coin.bin",
            dad_token::address::WRAPPED_SOL_MINT,
        ),
        ("custom-pair", "custom-pair-coin.bin", PUMP_MINT),
    ] {
        let c = create(name);
        assert_eq!(c.closure.base_token_program, TOKEN_2022_PROGRAM);
        let curve = Curve::created(c.curve, &c.closure, &c.state, &c.created).unwrap();
        let chain = leg_configs();
        assert!(!chain.contains_key(&c.closure.mint));
        let unread = leg_of(&curve, &chain, &clock(&c), input, 100_000_000).unwrap();
        let mut held = chain.clone();
        with(&mut held, c.closure.mint, TOKEN_2022_PROGRAM, data(coin));
        let read = leg_of(&curve, &held, &clock(&c), input, 100_000_000).unwrap();
        assert_eq!(
            Leg {
                compute_units: 0,
                ..unread.clone()
            },
            Leg {
                compute_units: 0,
                ..read.clone()
            },
            "{name}"
        );
        assert!(unread.compute_units > read.compute_units, "{name}");
        // A few hundred units over: the length a coin's texts can reach.
        assert!(unread.compute_units - read.compute_units < 1_000, "{name}");
    }
    let c = create("custom-pair");
    let curve = Curve::created(c.curve, &c.closure, &c.state, &c.created).unwrap();
    let mut without = leg_configs();
    without.remove(&PUMP_MINT);
    assert_eq!(
        leg_of(&curve, &without, &clock(&c), PUMP_MINT, 100_000_000).err(),
        Some(Decline::NotHeld(PUMP_MINT))
    );
}
