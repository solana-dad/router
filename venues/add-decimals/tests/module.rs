//! The module, from the outside: a registry's view of it, and the wrappers
//! recorded from mainnet (`data/README.md`), held to the contract's checks
//! (`dad_venue::check`) and to what the program paid on the same accounts
//! in the conformance bench (`data/swaps.in`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Venue, Walk,
};
use dad_venue_add_decimals::accounts::Wrapper;
use dad_venue_add_decimals::{WrapperPool, MODULE};

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);
const PAYER: Address = key(52);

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
    fn with(mut self, key: Address, owner: Address, data: Vec<u8>) -> Chain {
        self.held.insert(
            key,
            Account {
                data: Arc::from(data),
                owner,
                lamports: 1,
            },
        );
        self
    }
}

/// A trade the program ran in the conformance bench (`data/swaps.in`): the
/// wrapper, whether the wrapped token goes in, the amount, and what reached
/// the trader and the fee the module stated.
type Swap = (&'static str, bool, u64, Result<(u64, u64), &'static str>);

const SWAPS: &[Swap] = &include!("data/swaps.in");

/// A recorded pool: its name, its address, its clock and its accounts.
type Recorded = (
    &'static str,
    &'static str,
    (u64, i64, u64),
    &'static [(&'static str, &'static str, &'static [u8])],
);

const POOLS: &[Recorded] = &include!("data/cases.in");

fn address(text: &str) -> Address {
    text.parse().unwrap()
}

/// A recorded pool, as a caller holding its accounts sees it.
fn recorded(name: &str) -> (Address, Chain, Clock) {
    let (_, pool, (slot, unix_timestamp, epoch), accounts) = POOLS
        .iter()
        .find(|(n, ..)| *n == name)
        .unwrap_or_else(|| panic!("no recorded pool {name}"));
    let chain = accounts
        .iter()
        .fold(Chain::default(), |chain, (key, owner, data)| {
            chain.with(address(key), address(owner), data.to_vec())
        });
    let clock = Clock {
        slot: *slot,
        unix_timestamp: *unix_timestamp,
        epoch: *epoch,
    };
    (address(pool), chain, clock)
}

fn opened(name: &str) -> (Arc<dyn Pool>, Wrapper, Chain, Clock) {
    let (key, chain, clock) = recorded(name);
    let pool = MODULE.open(&Candidate::account(key), &chain).unwrap();
    let state = *WrapperPool::at(key, &chain).unwrap().state();
    (pool, state, chain, clock)
}

fn query<'a>(
    chain: &'a Chain,
    clock: &'a Clock,
    input: Address,
    amount: u64,
    mode: Mode,
) -> Query<'a> {
    Query {
        accounts: chain,
        clock,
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

/// **Every quote of a recorded wrapper is what the program paid on the same
/// accounts**, to the atom, and it has none where the program refused the
/// trade or paid nothing.
#[test]
fn every_recorded_trade_is_quoted_as_the_program_paid() {
    for (name, unwraps, amount, paid) in SWAPS {
        let (pool, state, chain, clock) = opened(name);
        let input = if *unwraps {
            state.wrapped
        } else {
            state.underlying
        };
        let quoted = pool
            .quote(&query(&chain, &clock, input, *amount, Mode::ExactIn))
            .map(|quoted| (quoted.amount, quoted.fee_amount));
        assert_eq!(
            quoted,
            paid.map_err(|_| Refusal::NoDepth),
            "{name}: {amount}, unwraps: {unwraps}"
        );
    }
    assert_eq!(SWAPS.len(), 80);
}

/// The contract's checks on every recorded wrapper, both ways.
#[test]
fn every_recorded_wrapper_holds_the_checks() {
    let ladder = [1, 1_000, 1_999, 1_000_000, 1_000_000_000, u64::MAX];
    for (name, ..) in POOLS {
        let (pool, state, chain, clock) = opened(name);
        check::bytes(&MODULE, &*pool, &chain, &clock).unwrap_or_else(|why| panic!("{name}: {why}"));
        check::worked_out(&*pool, &ladder, &chain, &clock)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        for (input, output) in [
            (state.underlying, state.wrapped),
            (state.wrapped, state.underlying),
        ] {
            check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &clock)
                .unwrap_or_else(|why| panic!("{name}: {input}: {why}"));
            let amount = 1_000_000;
            let quoted = pool
                .quote(&query(&chain, &clock, input, amount, Mode::ExactIn))
                .unwrap();
            let req = request(input, output, amount, quoted.amount, Mode::ExactIn);
            check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &clock)
                .unwrap_or_else(|why| panic!("{name}: {input}: {why}"));
        }
    }
}

/// What the program cannot do is refused with its reason: zero, an exact
/// output, another mint, and a leg asked for more than the rate pays.
#[test]
fn each_refusal_says_why() {
    let (pool, state, chain, clock) = opened("usdc");
    let quote = |input, amount, mode| pool.quote(&query(&chain, &clock, input, amount, mode));
    assert!(matches!(
        quote(state.wrapped, 0, Mode::ExactOut),
        Err(Refusal::Degenerate(_))
    ));
    assert!(matches!(
        quote(state.wrapped, 1_000, Mode::ExactOut),
        Err(Refusal::Unsupported(_))
    ));
    assert_eq!(
        quote(key(9), 1_000, Mode::ExactIn).unwrap_err(),
        Refusal::NotThePool
    );
    let leg = |amount_out, mode| {
        let req = request(state.wrapped, state.underlying, 1_999, amount_out, mode);
        pool.leg(&req, &chain, &clock)
    };
    assert!(matches!(
        leg(1, Mode::ExactOut),
        Err(Decline::ExactOutShape(_))
    ));
    assert!(matches!(leg(2, Mode::ExactIn), Err(Decline::Layout(_))));
    // What is no whole atom stays with the trader: no place for the input.
    assert_eq!(leg(1, Mode::ExactIn).unwrap().amount_in_at, None);
}

/// A vault or a mint not held is named; a vault that is not the wrapper's,
/// a mint it does not mint and a wrapper moved to another address have no
/// number.
#[test]
fn an_account_that_is_not_the_wrappers_is_no_number() {
    let (pool, state, chain, clock) = opened("usdc");
    let without = |key: &Address| {
        let mut chain = chain.clone();
        chain.held.remove(key);
        chain
    };
    let written = |key: &Address, at: usize| {
        let mut data = chain.held[key].data.to_vec();
        data[at] ^= 1;
        chain.clone().with(*key, TOKEN_PROGRAM, data)
    };
    let quote = |chain: &Chain, input| {
        pool.quote(&query(chain, &clock, input, 1_000_000, Mode::ExactIn))
            .map(|quoted| quoted.amount)
    };
    for input in [state.underlying, state.wrapped] {
        assert_eq!(
            quote(&without(&state.vault), input),
            Err(Refusal::NotHeld(state.vault))
        );
        for at in [0, 32] {
            assert!(matches!(
                quote(&written(&state.vault, at), input),
                Err(Refusal::Degenerate(_))
            ));
        }
    }
    assert_eq!(
        quote(&without(&state.wrapped), state.underlying),
        Err(Refusal::NotHeld(state.wrapped))
    );
    assert_eq!(quote(&without(&state.wrapped), state.wrapped), Ok(1_000));
    for at in [0, 4] {
        assert!(matches!(
            quote(&written(&state.wrapped, at), state.underlying),
            Err(Refusal::Degenerate(_))
        ));
    }
    let moved = chain.held[&pool.key()].clone();
    let moved = chain.clone().with(key(7), moved.owner, moved.data.to_vec());
    assert!(matches!(
        MODULE.open(&Candidate::account(key(7)), &moved),
        Err(Refusal::Degenerate(_))
    ));
}
