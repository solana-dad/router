//! The module, from the outside: a registry's view of it and a pool
//! written by hand, held to the contract's checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_stake_pool::accounts::StakePool;
use dad_venue_stake_pool::program::PROGRAM;
use dad_venue_stake_pool::MODULE;

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const POOL: Address = key(1);
const TOKEN: Address = key(2);
const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);
const PAYER: Address = key(52);

const CLOCK: Clock = Clock {
    slot: 1,
    unix_timestamp: 1_700_000_000,
    epoch: 1,
};

/// What a caller holds: accounts by address, or that one is not on chain.
/// Anything else is not held.
#[derive(Default, Clone)]
struct Chain {
    held: HashMap<Address, Option<Account>>,
}

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        match self.held.get(key) {
            None => Held::NotHeld,
            Some(None) => Held::Absent,
            Some(Some(account)) => Held::Present(account.clone()),
        }
    }
}

impl Chain {
    fn with(mut self, key: Address, owner: Address, lamports: u64, data: Vec<u8>) -> Chain {
        self.held.insert(
            key,
            Some(Account {
                data: Arc::from(data),
                owner,
                lamports,
            }),
        );
        self
    }

    fn without(mut self, key: Address) -> Chain {
        self.held.insert(key, None);
        self
    }
}

/// What the pool counts: a token is worth 1.3 SOL.
const LAMPORTS: u64 = 1_300_000_000_000;
const SUPPLY: u64 = 1_000_000_000_000;
/// What its validators have of that.
const STAKED: u64 = 1_290_000_000_000;

const LIST: Address = key(11);
const RESERVE: Address = key(12);
const FEES: Address = key(13);

/// **What a pool written here says.** Its other numbers are the constants
/// above.
#[derive(Clone, Copy)]
struct Said {
    epoch: u64,
    deposit_authority: bool,
    /// Over ten thousand, and the referral over a hundred.
    deposit_fee: u64,
    referral: u8,
    withdraw_authority: bool,
    withdraw_fee: u64,
    /// The state of the account of its fees; none where it is closed.
    fees: Option<u8>,
}

const PLAIN: Said = Said {
    epoch: CLOCK.epoch,
    deposit_authority: false,
    deposit_fee: 10,
    referral: 50,
    withdraw_authority: false,
    withdraw_fee: 10,
    fees: Some(1),
};

fn pool_bytes(said: &Said, mint: Address) -> Vec<u8> {
    let mut d = vec![1u8];
    d.extend([9; 96]);
    d.push(255);
    for key in [LIST, RESERVE, mint, FEES, TOKEN_PROGRAM] {
        d.extend(key.as_ref());
    }
    for n in [LAMPORTS, SUPPLY, said.epoch] {
        d.extend(n.to_le_bytes());
    }
    d.extend([0; 48]);
    let fee = |d: &mut Vec<u8>, numerator: u64| {
        d.extend(10_000u64.to_le_bytes());
        d.extend(numerator.to_le_bytes());
    };
    let authority = |d: &mut Vec<u8>, there: bool| {
        d.push(u8::from(there));
        d.extend(vec![7; if there { 32 } else { 0 }]);
    };
    fee(&mut d, 400);
    // No next fee, no validator it prefers; its fees on stake; no next fee.
    d.extend([0; 3]);
    fee(&mut d, 0);
    fee(&mut d, 0);
    d.extend([0; 2]);
    authority(&mut d, said.deposit_authority);
    fee(&mut d, said.deposit_fee);
    d.push(said.referral);
    authority(&mut d, said.withdraw_authority);
    fee(&mut d, said.withdraw_fee);
    d.resize(StakePool::LEN, 0);
    d
}

fn chain_of(said: &Said) -> Chain {
    let mut list = vec![2u8, 1, 0, 0, 0, 1, 0, 0, 0];
    list.extend(STAKED.to_le_bytes());
    list.extend([0; 65]);
    let mut mint = vec![0u8; 82];
    mint[44] = 9;
    mint[45] = 1;
    let mut chain = Chain::default()
        .with(POOL, PROGRAM, 1, pool_bytes(said, TOKEN))
        .with(LIST, PROGRAM, 1, list)
        .with(TOKEN, TOKEN_PROGRAM, 1, mint);
    match said.fees {
        Some(state) => {
            let mut fees = vec![0u8; 165];
            fees[..32].copy_from_slice(TOKEN.as_ref());
            fees[108] = state;
            chain = chain.with(FEES, TOKEN_PROGRAM, 1, fees);
        }
        None => chain = chain.without(FEES),
    }
    chain
}

fn chain() -> Chain {
    chain_of(&PLAIN)
}

fn opened(chain: &Chain) -> Arc<dyn Pool> {
    MODULE.open(&Candidate::account(POOL), chain).unwrap()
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
/// opened from it, and the descriptor's facts held to the legs it builds.
#[test]
fn the_descriptor_and_the_bytes_hold() {
    const AMOUNT: u64 = 100_000_000;
    let chain = chain();
    let pool = opened(&chain);
    for (input, output) in [(TOKEN, WRAPPED_SOL_MINT), (WRAPPED_SOL_MINT, TOKEN)] {
        let quoted = pool
            .quote(&query(&chain, input, AMOUNT, Mode::ExactIn))
            .unwrap();
        let req = request(input, output, AMOUNT, quoted.amount, Mode::ExactIn);
        check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
    }
    check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
}

/// No quote beats the spot answer by more than the bound the pool
/// declares, both ways, over a ladder of amounts; and a pool worked out
/// answers as one that reads.
#[test]
fn the_spot_answer_and_the_worked_out_pool_hold() {
    let chain = chain();
    let pool = opened(&chain);
    let ladder = [1, 3, 10, 1_000, 10_049, 100_000_000, 999_999_999, u64::MAX];
    for input in [TOKEN, WRAPPED_SOL_MINT] {
        check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
    }
    check::worked_out(&*pool, &ladder, &chain, &CLOCK).unwrap();
}

/// What a pool of `said` pays for `amount` of `input`, or why not.
fn paid(said: &Said, input: Address, amount: u64) -> Result<u64, Refusal> {
    let chain = chain_of(said);
    opened(&chain)
        .quote(&query(&chain, input, amount, Mode::ExactIn))
        .map(|quoted| quoted.amount)
}

/// Each way at the pool's own rate, less its fee: half a deposit's comes
/// back to who is paid.
#[test]
fn a_swap_is_at_the_pools_rate_less_its_fee() {
    assert_eq!(
        paid(&PLAIN, WRAPPED_SOL_MINT, 1_300_000_000),
        Ok(999_500_000)
    );
    assert_eq!(paid(&PLAIN, TOKEN, 1_000_000_000), Ok(1_298_700_000));
    let free = Said {
        deposit_fee: 0,
        withdraw_fee: 0,
        ..PLAIN
    };
    assert_eq!(
        paid(&free, WRAPPED_SOL_MINT, 1_300_000_000),
        Ok(1_000_000_000)
    );
    assert_eq!(paid(&free, TOKEN, 1_000_000_000), Ok(1_300_000_000));
}

/// A withdrawal is paid from what is not at stake, to the lamport.
#[test]
fn a_withdrawal_is_paid_from_the_reserve_and_no_more() {
    let one = Said {
        withdraw_fee: 0,
        ..PLAIN
    };
    let most = LAMPORTS - STAKED;
    // The last amount that pays no more than the reserve has.
    let last = u64::try_from(u128::from(most + 1) * 10 / 13).unwrap();
    assert!(paid(&one, TOKEN, last).unwrap() <= most);
    assert_eq!(paid(&one, TOKEN, last + 1), Err(Refusal::NoDepth));
}

/// Where the account of the fees is closed or frozen, a withdrawal pays
/// none, and only a deposit that mints none runs.
#[test]
fn a_fee_with_nowhere_to_go_is_not_charged_or_stops_the_swap() {
    for fees in [None, Some(2)] {
        let said = Said { fees, ..PLAIN };
        assert_eq!(paid(&said, TOKEN, 1_000_000_000), Ok(1_300_000_000));
        assert_eq!(
            paid(&said, WRAPPED_SOL_MINT, 1_300_000_000),
            Err(Refusal::NoDepth)
        );
        let free = Said {
            deposit_fee: 0,
            ..said
        };
        assert!(paid(&free, WRAPPED_SOL_MINT, 1_300_000_000).is_ok());
        let returned = Said {
            referral: 100,
            ..said
        };
        assert!(paid(&returned, WRAPPED_SOL_MINT, 1_300_000_000).is_ok());
    }
}

/// What the program does not do now or at all: a pool of another epoch, a
/// way someone must sign, zero, an exact output, another mint, another
/// wallet paid in SOL.
#[test]
fn each_refusal_says_why() {
    let inactive = |said: Said, input| {
        assert!(matches!(
            paid(&said, input, 1_000_000),
            Err(Refusal::Inactive(_))
        ));
        let chain = chain_of(&said);
        let output = opened(&chain).pair().other(&input).unwrap().mint;
        let req = request(input, output, 1_000_000, 1, Mode::ExactIn);
        assert!(opened(&chain).leg(&req, &chain, &CLOCK).is_err());
    };
    let stale = Said {
        epoch: CLOCK.epoch - 1,
        ..PLAIN
    };
    inactive(stale, TOKEN);
    inactive(stale, WRAPPED_SOL_MINT);
    let closed_in = Said {
        deposit_authority: true,
        ..PLAIN
    };
    inactive(closed_in, WRAPPED_SOL_MINT);
    assert!(paid(&closed_in, TOKEN, 1_000_000).is_ok());
    let closed_out = Said {
        withdraw_authority: true,
        ..PLAIN
    };
    inactive(closed_out, TOKEN);
    assert!(paid(&closed_out, WRAPPED_SOL_MINT, 1_000_000).is_ok());
    let trading = |said: &Said| MODULE.trading(Role::Pool, &pool_bytes(said, TOKEN));
    assert_eq!(trading(&closed_out), Some(true));
    let shut = Said {
        deposit_authority: true,
        ..closed_out
    };
    assert_eq!(trading(&shut), Some(false));

    assert!(matches!(
        paid(&PLAIN, TOKEN, 0),
        Err(Refusal::Degenerate(_))
    ));
    assert_eq!(paid(&PLAIN, TOKEN, 1), Err(Refusal::NoDepth));
    assert_eq!(paid(&PLAIN, TOKEN, 2), Ok(1));
    assert_eq!(paid(&PLAIN, WRAPPED_SOL_MINT, 1), Err(Refusal::NoDepth));
    assert_eq!(paid(&PLAIN, key(99), 1), Err(Refusal::NotThePool));

    let chain = chain();
    let pool = opened(&chain);
    assert!(matches!(
        pool.quote(&query(&chain, TOKEN, 1_000, Mode::ExactOut)),
        Err(Refusal::Unsupported(_))
    ));
    let leg = |input, output, mode, recipient| {
        let mut req = request(input, output, 1_000_000, 1_000, mode);
        req.recipient = recipient;
        pool.leg(&req, &chain, &CLOCK)
    };
    assert!(matches!(
        leg(TOKEN, WRAPPED_SOL_MINT, Mode::ExactOut, TRADER),
        Err(Decline::ExactOutShape(_))
    ));
    assert!(matches!(
        leg(TOKEN, WRAPPED_SOL_MINT, Mode::ExactIn, OTHER_WALLET),
        Err(Decline::Recipient(_))
    ));
    let gift = leg(WRAPPED_SOL_MINT, TOKEN, Mode::ExactIn, OTHER_WALLET).unwrap();
    assert_eq!(gift.token_accounts[0].owner, OTHER_WALLET);
    assert_eq!(gift.source, TRADER);
}
