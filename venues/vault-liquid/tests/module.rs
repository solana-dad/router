//! The module, from the outside: a registry's view of it and a market
//! written by hand, held to the contract's checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_vault_liquid::accounts::{ENTRY_PREFIX, INVENTORY_PREFIX, POOL_PREFIX};
use dad_venue_vault_liquid::program::{inventory, PROGRAM};
use dad_venue_vault_liquid::MODULE;

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const ENTRY: Address = key(1);
const POOL: Address = key(2);
const TOKEN: Address = key(3);
const STAKE: Address = key(4);
const STAKE_PROGRAM: Address = key(5);
const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);
const PAYER: Address = key(52);

const CLOCK: Clock = Clock {
    slot: 1_121 * 432_000 + 172_800,
    unix_timestamp: 1_700_000_000,
    epoch: 1_121,
};

/// What a caller holds: accounts by address. Anything else is not held.
#[derive(Default, Clone)]
struct Chain {
    held: HashMap<Address, Account>,
}

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        self.held
            .get(key)
            .map_or(Held::NotHeld, |a| Held::Present(a.clone()))
    }
}

impl Chain {
    fn with(mut self, key: Address, owner: Address, lamports: u64, data: Vec<u8>) -> Chain {
        self.held.insert(
            key,
            Account {
                data: Arc::from(data),
                owner,
                lamports,
            },
        );
        self
    }
}

const SOL: u64 = 579_608_928_520;
const HELD: u64 = 5_000_000_000;

fn holding() -> Address {
    dad_token::pda::ata(&POOL, &TOKEN_PROGRAM, &TOKEN).unwrap()
}

fn put(data: &mut [u8], at: usize, bytes: &[u8]) {
    data[at..at + bytes.len()].copy_from_slice(bytes);
}

fn entry_bytes(enabled: bool) -> Vec<u8> {
    let mut d = vec![0u8; 225];
    put(&mut d, 0, &ENTRY_PREFIX);
    for (at, of) in [(8, POOL), (40, TOKEN), (72, STAKE), (104, STAKE_PROGRAM)] {
        put(&mut d, at, of.as_ref());
    }
    d[142] = enabled.into();
    put(&mut d, 144, &1_120u64.to_le_bytes());
    put(&mut d, 184, &1_185_000_000u64.to_le_bytes());
    d[224] = 1;
    d
}

/// The live pool's numbers.
fn pool_bytes() -> Vec<u8> {
    let mut d = vec![0u8; 316];
    put(&mut d, 0, &POOL_PREFIX);
    put(&mut d, 40, key(20).as_ref());
    put(&mut d, 104, key(21).as_ref());
    for (at, value) in [
        (160, 1_000u32),
        (164, 27),
        (224, 18),
        (228, 1),
        (232, 1),
        (236, 1),
    ] {
        put(&mut d, at, &value.to_le_bytes());
    }
    put(&mut d, 168, &500_000_000_000u64.to_le_bytes());
    put(&mut d, 179, &SOL.to_le_bytes());
    d[256] = 100;
    put(&mut d, 273, &5_000u16.to_le_bytes());
    d
}

fn stake_bytes(epoch: u64) -> Vec<u8> {
    let mut d = vec![0u8; 611];
    d[0] = 1;
    put(&mut d, 162, TOKEN.as_ref());
    for (at, value) in [
        (258, 945_542_950_879_700u64),
        (266, 797_746_776_932_414),
        (274, epoch),
        (365, 1_000),
        (373, 1),
    ] {
        put(&mut d, at, &value.to_le_bytes());
    }
    d
}

fn counted_bytes() -> Vec<u8> {
    let mut d = vec![0u8; 80];
    put(&mut d, 0, &INVENTORY_PREFIX);
    put(&mut d, 48, &CLOCK.epoch.to_le_bytes());
    d
}

fn holding_bytes(state: u8) -> Vec<u8> {
    let mut d = vec![0u8; 165];
    put(&mut d, 0, TOKEN.as_ref());
    put(&mut d, 32, POOL.as_ref());
    put(&mut d, 64, &HELD.to_le_bytes());
    d[108] = state;
    d
}

fn mint_bytes() -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[44] = 9;
    d[45] = 1;
    d
}

fn chain() -> Chain {
    Chain::default()
        .with(ENTRY, PROGRAM, 1, entry_bytes(true))
        .with(POOL, PROGRAM, 1, pool_bytes())
        .with(STAKE, STAKE_PROGRAM, 1, stake_bytes(CLOCK.epoch))
        .with(inventory(&POOL).unwrap(), PROGRAM, 1, counted_bytes())
        .with(holding(), TOKEN_PROGRAM, 1, holding_bytes(1))
        .with(TOKEN, TOKEN_PROGRAM, 1, mint_bytes())
}

fn opened(chain: &Chain) -> Arc<dyn Pool> {
    MODULE.open(&Candidate::account(ENTRY), chain).unwrap()
}

fn query<'a>(chain: &'a Chain, input: Address, amount: u64, mode: Mode) -> Query<'a> {
    Query {
        accounts: chain,
        clock: &CLOCK,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    }
}

fn request(input: Address, output: Address, amount_in: u64, amount_out: u64, mode: Mode) -> LegReq {
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: PAYER,
        input,
        output,
        amount_in,
        amount_out,
        slippage_bps: 0,
        mode,
        walk_steps: None,
        walk: Walk::WIDEST,
    }
}

/// A registry takes the module: its number, names and row are valid.
#[test]
fn a_registry_takes_the_module() {
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    assert_eq!(registry.len(), 1);
    MODULE.row().of(MODULE.info()).unwrap();
}

/// What the account says before the market is opened, held to the market
/// opened from it, and the descriptor's facts held to the sale it builds.
#[test]
fn the_descriptor_and_the_bytes_hold() {
    const AMOUNT: u64 = 100_000_000;
    let chain = chain();
    let pool = opened(&chain);
    let quoted = pool
        .quote(&query(&chain, TOKEN, AMOUNT, Mode::ExactIn))
        .unwrap();
    let req = request(
        TOKEN,
        WRAPPED_SOL_MINT,
        AMOUNT,
        quoted.amount,
        Mode::ExactIn,
    );
    check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
    check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
}

/// No quote beats the spot answer by more than the bound the market
/// declares, both ways, over a ladder of amounts; and a market worked out
/// answers as one that reads.
#[test]
fn the_spot_answer_and_the_worked_out_market_hold() {
    let chain = chain();
    let pool = opened(&chain);
    let ladder = [1, 3, 10, 1_000, 10_049, 100_000_000, 999_999_999, u64::MAX];
    for input in [TOKEN, WRAPPED_SOL_MINT] {
        check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
    }
    check::worked_out(&*pool, &ladder, &chain, &CLOCK).unwrap();
}

/// A sale pins its input and a purchase its output, within what the pool
/// has; the other two shapes are refused and declined.
#[test]
fn a_swap_goes_the_way_the_program_pins_it() {
    let chain = chain();
    let pool = opened(&chain);
    let ask = |input, amount, mode| {
        pool.quote(&query(&chain, input, amount, mode))
            .map(|quoted| quoted.amount)
    };
    let sell = |amount| ask(TOKEN, amount, Mode::ExactIn);
    let buy = |amount| ask(WRAPPED_SOL_MINT, amount, Mode::ExactOut);
    assert!(sell(1_000_000_000).is_ok_and(|paid| paid > 1_180_000_000));
    assert_eq!(sell(SOL), Err(Refusal::NoDepth));
    assert!(buy(HELD).is_ok_and(|cost| cost > HELD));
    assert_eq!(buy(HELD + 1), Err(Refusal::NoDepth));
    assert_eq!(ask(key(99), 1, Mode::ExactIn), Err(Refusal::NotThePool));
    for (input, output, mode) in [
        (TOKEN, WRAPPED_SOL_MINT, Mode::ExactOut),
        (WRAPPED_SOL_MINT, TOKEN, Mode::ExactIn),
    ] {
        assert!(matches!(ask(input, 0, mode), Err(Refusal::Degenerate(_))));
        assert!(matches!(
            ask(input, 1_000, mode),
            Err(Refusal::Unsupported(_))
        ));
        let req = request(input, output, 1_000, 1_000, mode);
        let declined = pool.leg(&req, &chain, &CLOCK).unwrap_err();
        assert_eq!(
            matches!(declined, Decline::ExactOutShape(_)),
            mode == Mode::ExactOut
        );
    }
    let req = request(WRAPPED_SOL_MINT, TOKEN, 1_200, 1_000, Mode::ExactOut);
    let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
    assert_eq!(leg.amount_in_at, None);
}

/// Not opened: a token of Token-2022, SOL itself, an account not held. A
/// market that is stopped opens and is inactive.
#[test]
fn what_does_not_trade_says_so() {
    let open = |chain: &Chain| {
        MODULE
            .open(&Candidate::account(ENTRY), chain)
            .map(|_| ())
            .unwrap_err()
    };
    let extended = chain().with(TOKEN, TOKEN_2022_PROGRAM, 1, mint_bytes());
    assert!(matches!(open(&extended), Refusal::Unsupported(_)));
    let mut of_sol = entry_bytes(true);
    put(&mut of_sol, 40, WRAPPED_SOL_MINT.as_ref());
    assert_eq!(MODULE.trading(Role::Pool, &of_sol), None);
    let of_sol = chain().with(ENTRY, PROGRAM, 1, of_sol);
    assert!(matches!(open(&of_sol), Refusal::Degenerate(_)));
    open(&Chain::default());

    for (enabled, chain) in [
        (false, chain().with(ENTRY, PROGRAM, 1, entry_bytes(false))),
        (
            true,
            chain().with(STAKE, STAKE_PROGRAM, 1, stake_bytes(CLOCK.epoch - 1)),
        ),
        (
            true,
            chain().with(holding(), TOKEN_PROGRAM, 1, holding_bytes(2)),
        ),
    ] {
        let trades = MODULE.trading(Role::Pool, &entry_bytes(enabled));
        assert_eq!(trades, Some(enabled));
        let quote = opened(&chain).quote(&query(&chain, TOKEN, 1_000, Mode::ExactIn));
        assert!(matches!(quote, Err(Refusal::Inactive(_))), "{quote:?}");
    }
}
