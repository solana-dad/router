//! The module, from the outside: a registry's view of it and the vault
//! written by hand, held to the contract's checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_xorca::accounts::State;
use dad_venue_xorca::program::{ORCA, PROGRAM, STATE, VAULT, XORCA};
use dad_venue_xorca::MODULE;

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);
const PAYER: Address = key(52);

const CLOCK: Clock = Clock {
    slot: 1,
    unix_timestamp: 1_700_000_000,
    epoch: 1,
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

const SUPPLY: u64 = 5_894_988_104_844;
const HELD: u64 = 10_388_266_247_208;
const OWED: u64 = 247_896_265_498;

fn state_bytes(owed: u64) -> Vec<u8> {
    let mut d = vec![0u8; State::LEN];
    d[0] = 1;
    d[8..16].copy_from_slice(&owed.to_le_bytes());
    d
}

/// The vault's token account, frozen or not.
fn vault_bytes(frozen: bool) -> Vec<u8> {
    let mut d = vec![0u8; 165];
    d[..32].copy_from_slice(ORCA.as_ref());
    d[32..64].copy_from_slice(STATE.as_ref());
    d[64..72].copy_from_slice(&HELD.to_le_bytes());
    d[108] = if frozen { 2 } else { 1 };
    d
}

fn mint_bytes(supply: u64) -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[36..44].copy_from_slice(&supply.to_le_bytes());
    d[44] = 6;
    d[45] = 1;
    d
}

/// The program's state, owing `owed`.
fn chain_of(owed: u64) -> Chain {
    Chain::default()
        .with(STATE, PROGRAM, 1, state_bytes(owed))
        .with(VAULT, TOKEN_PROGRAM, 1, vault_bytes(false))
        .with(ORCA, TOKEN_PROGRAM, 1, mint_bytes(1))
        .with(XORCA, TOKEN_PROGRAM, 1, mint_bytes(SUPPLY))
}

fn opened(chain: &Chain) -> Arc<dyn Pool> {
    MODULE.open(&Candidate::account(STATE), chain).unwrap()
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

/// What the account says before the pool is opened, held to the pool
/// opened from it, and the descriptor's facts held to the leg it builds.
/// Either mint derives it.
#[test]
fn the_descriptor_and_the_bytes_hold() {
    const AMOUNT: u64 = 100_000_000;
    let chain = chain_of(OWED);
    let pool = opened(&chain);
    let quoted = pool
        .quote(&query(&chain, ORCA, AMOUNT, Mode::ExactIn))
        .unwrap();
    let req = request(ORCA, XORCA, AMOUNT, quoted.amount, Mode::ExactIn);
    check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
    check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
    assert!(pool.requires_swap_program(&ORCA, Mode::ExactIn));
    for mint in [ORCA, XORCA] {
        let derived = MODULE.derive(&mint);
        assert_eq!(
            derived.iter().map(|at| at.pool).collect::<Vec<_>>(),
            [STATE]
        );
    }
    assert!(MODULE.derive(&key(9)).is_empty());
}

/// No quote beats the spot answer, over a ladder of amounts; and a pool
/// worked out answers as one that reads.
#[test]
fn the_spot_answer_and_the_worked_out_pool_hold() {
    let chain = chain_of(OWED);
    let pool = opened(&chain);
    let ladder = [1, 3, 10, 1_000, 10_049, 100_000_000, 999_999_999, u64::MAX];
    check::spot(&*pool, &ORCA, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
    check::worked_out(&*pool, &ladder, &chain, &CLOCK).unwrap();
}

/// A stake pays the program's number, one way; what the program cannot do
/// is refused or declined.
#[test]
fn a_stake_pays_its_amount_or_says_why() {
    let chain = chain_of(OWED);
    let pool = opened(&chain);
    let ask = |input, amount, mode| {
        pool.quote(&query(&chain, input, amount, mode))
            .map(|quoted| quoted.amount)
    };
    assert_eq!(ask(ORCA, 1_000_000, Mode::ExactIn), Ok(581_338));
    assert_eq!(ask(ORCA, 1, Mode::ExactIn), Err(Refusal::NoDepth));
    assert_eq!(ask(ORCA, u64::MAX, Mode::ExactIn), Err(Refusal::NoDepth));
    assert_eq!(ask(key(99), 1, Mode::ExactIn), Err(Refusal::NotThePool));
    for (input, amount, mode) in [
        (XORCA, 1_000_000, Mode::ExactIn),
        (ORCA, 1_000, Mode::ExactOut),
    ] {
        assert!(matches!(
            ask(input, amount, mode),
            Err(Refusal::Unsupported(_))
        ));
    }
    assert!(matches!(
        ask(ORCA, 0, Mode::ExactIn),
        Err(Refusal::Degenerate(_))
    ));

    let leg = |req: LegReq| pool.leg(&req, &chain, &CLOCK);
    let stake = |mode| request(ORCA, XORCA, 1_000, 581, mode);
    assert!(leg(stake(Mode::ExactIn)).is_ok());
    assert!(matches!(
        leg(stake(Mode::ExactOut)),
        Err(Decline::ExactOutShape(_))
    ));
    let back = request(XORCA, ORCA, 1_000, 1, Mode::ExactIn);
    assert!(matches!(leg(back), Err(Decline::Layout(_))));
    let theirs = LegReq {
        recipient: OTHER_WALLET,
        ..stake(Mode::ExactIn)
    };
    assert!(matches!(leg(theirs), Err(Decline::Recipient(_))));
}

/// Only the staking state is opened; a vault that is frozen or owes more
/// than it holds is inactive.
#[test]
fn what_does_not_stake_says_so() {
    let elsewhere = Chain::default().with(key(1), PROGRAM, 1, state_bytes(OWED));
    let other = MODULE.open(&Candidate::account(key(1)), &elsewhere);
    assert!(matches!(other.map(|_| ()), Err(Refusal::Degenerate(_))));
    let none = MODULE.open(&Candidate::account(STATE), &Chain::default());
    assert!(none.is_err());
    assert_eq!(MODULE.trading(Role::Pool, &state_bytes(OWED)), Some(true));
    assert_eq!(MODULE.trading(Role::Pool, &[2; 1024]), None);

    let frozen = chain_of(OWED).with(VAULT, TOKEN_PROGRAM, 1, vault_bytes(true));
    for chain in [frozen, chain_of(HELD + 1)] {
        let quote = opened(&chain).quote(&query(&chain, ORCA, 1_000, Mode::ExactIn));
        assert!(matches!(quote, Err(Refusal::Inactive(_))));
    }
}
