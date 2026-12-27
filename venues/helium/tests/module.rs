//! The module, from the outside: a registry's view of it and a treasury
//! written by hand, held to the contract's checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::pda;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_helium::accounts::{Breaker, Treasury, BREAKER_PREFIX, TREASURY_PREFIX};
use dad_venue_helium::program::{BREAKER_PROGRAM, BREAKER_SEED, PROGRAM};
use dad_venue_helium::MODULE;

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

const TREASURY: Address = key(1);
/// The token redeemed and the one paid, and the account that holds it.
const TOKEN: Address = key(2);
const HNT: Address = key(3);
const HOLDING: Address = key(4);

const SUPPLY: u64 = 14_690_478_146_914_008;
const HELD: u64 = 222_311_866_190_160;

fn breaker() -> Address {
    let seeds = [BREAKER_SEED, HOLDING.as_ref()];
    pda::find(&seeds, &BREAKER_PROGRAM).unwrap().0
}

/// A treasury of `exponent` that freezes at `freeze`.
fn treasury_bytes(exponent: u128, freeze: i64) -> Vec<u8> {
    let mut d = vec![0u8; Treasury::LEN];
    d[..8].copy_from_slice(&TREASURY_PREFIX);
    d[8..40].copy_from_slice(HNT.as_ref());
    d[40..72].copy_from_slice(TOKEN.as_ref());
    d[104..136].copy_from_slice(HOLDING.as_ref());
    d[137..153].copy_from_slice(&exponent.to_le_bytes());
    d[153..161].copy_from_slice(&freeze.to_le_bytes());
    d
}

/// A breaker of a day that lets `most` atoms out in it, none having left.
fn breaker_bytes(most: u64) -> Vec<u8> {
    let mut d = vec![0u8; Breaker::LEN];
    d[..8].copy_from_slice(&BREAKER_PREFIX);
    d[104..112].copy_from_slice(&86_400u64.to_le_bytes());
    d[112] = 1;
    d[113..121].copy_from_slice(&most.to_le_bytes());
    d
}

/// The treasury's token account, frozen or not.
fn holding_bytes(frozen: bool) -> Vec<u8> {
    let mut d = vec![0u8; 165];
    d[..32].copy_from_slice(HNT.as_ref());
    d[32..64].copy_from_slice(TREASURY.as_ref());
    d[64..72].copy_from_slice(&HELD.to_le_bytes());
    d[108] = if frozen { 2 } else { 1 };
    d
}

fn mint_bytes(supply: u64, decimals: u8) -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[36..44].copy_from_slice(&supply.to_le_bytes());
    d[44] = decimals;
    d[45] = 1;
    d
}

/// A treasury that trades, all of it free to leave.
fn chain() -> Chain {
    Chain::default()
        .with(TREASURY, PROGRAM, 1, treasury_bytes(0, i64::MAX))
        .with(HOLDING, TOKEN_PROGRAM, 1, holding_bytes(false))
        .with(TOKEN, TOKEN_PROGRAM, 1, mint_bytes(SUPPLY, 6))
        .with(HNT, TOKEN_PROGRAM, 1, mint_bytes(1, 8))
        .with(breaker(), BREAKER_PROGRAM, 1, breaker_bytes(HELD))
}

fn opened(chain: &Chain) -> Arc<dyn Pool> {
    MODULE.open(&Candidate::account(TREASURY), chain).unwrap()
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
#[test]
fn the_descriptor_and_the_bytes_hold() {
    const AMOUNT: u64 = 100_000_000;
    let chain = chain();
    let pool = opened(&chain);
    let quoted = pool
        .quote(&query(&chain, TOKEN, AMOUNT, Mode::ExactIn))
        .unwrap();
    let req = request(TOKEN, HNT, AMOUNT, quoted.amount, Mode::ExactIn);
    check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
    check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
    assert!(pool.requires_swap_program(&TOKEN, Mode::ExactIn));
}

/// No quote beats the spot answer, over a ladder of amounts; and a pool
/// worked out answers as one that reads.
#[test]
fn the_spot_answer_and_the_worked_out_pool_hold() {
    let chain = chain();
    let pool = opened(&chain);
    let ladder = [1, 100, 1_000, 10_049, 100_000_000, 999_999_999, u64::MAX];
    check::spot(&*pool, &TOKEN, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
    check::worked_out(&*pool, &ladder, &chain, &CLOCK).unwrap();
}

/// A redemption pays the program's number, one way; what the program
/// cannot do is refused or declined.
#[test]
fn a_redemption_pays_its_amount_or_says_why() {
    let chain = chain();
    let pool = opened(&chain);
    let ask = |input, amount, mode| {
        pool.quote(&query(&chain, input, amount, mode))
            .map(|quoted| quoted.amount)
    };
    let paid = ask(TOKEN, 6_724_989_411_372_143, Mode::ExactIn);
    assert_eq!(paid, Ok(101_769_658_631_925));
    assert_eq!(ask(TOKEN, SUPPLY, Mode::ExactIn), Ok(HELD));
    for amount in [1, SUPPLY + 1] {
        assert_eq!(ask(TOKEN, amount, Mode::ExactIn), Err(Refusal::NoDepth));
    }
    assert_eq!(ask(key(99), 1, Mode::ExactIn), Err(Refusal::NotThePool));
    for (input, mode) in [(HNT, Mode::ExactIn), (TOKEN, Mode::ExactOut)] {
        assert!(matches!(
            ask(input, 1_000, mode),
            Err(Refusal::Unsupported(_))
        ));
    }
    assert!(matches!(
        ask(TOKEN, 0, Mode::ExactIn),
        Err(Refusal::Degenerate(_))
    ));

    let leg = |req: LegReq| pool.leg(&req, &chain, &CLOCK);
    let redeem = |mode| request(TOKEN, HNT, 1_000, 15, mode);
    assert!(leg(redeem(Mode::ExactIn)).is_ok());
    assert!(matches!(
        leg(redeem(Mode::ExactOut)),
        Err(Decline::ExactOutShape(_))
    ));
    let back = request(HNT, TOKEN, 1_000, 1, Mode::ExactIn);
    assert!(matches!(leg(back), Err(Decline::Layout(_))));
    let theirs = LegReq {
        recipient: OTHER_WALLET,
        ..redeem(Mode::ExactIn)
    };
    let theirs = leg(theirs).unwrap();
    assert_eq!(theirs.token_accounts[1].owner, OTHER_WALLET);
}

/// What the breaker holds back is no depth, and what is frozen or of
/// another kind says so.
#[test]
fn what_does_not_redeem_says_so() {
    let ask = |chain: &Chain, amount| {
        opened(chain)
            .quote(&query(chain, TOKEN, amount, Mode::ExactIn))
            .map(|quoted| quoted.amount)
    };
    let capped = chain().with(breaker(), BREAKER_PROGRAM, 1, breaker_bytes(HELD - 1));
    assert_eq!(ask(&capped, SUPPLY), Err(Refusal::NoDepth));
    assert_eq!(ask(&capped, SUPPLY / 2), Ok(HELD / 2 - 1));

    let now = CLOCK.unix_timestamp;
    let stops = chain().with(TREASURY, PROGRAM, 1, treasury_bytes(0, now));
    let frozen = chain().with(HOLDING, TOKEN_PROGRAM, 1, holding_bytes(true));
    for chain in [stops, frozen] {
        assert!(matches!(ask(&chain, 1_000), Err(Refusal::Inactive(_))));
    }
    let later = chain().with(TREASURY, PROGRAM, 1, treasury_bytes(0, now + 1));
    assert!(ask(&later, 1_000).is_ok());

    let open = |chain: Chain| {
        MODULE
            .open(&Candidate::account(TREASURY), &chain)
            .map(|_| ())
    };
    let curved = chain().with(TREASURY, PROGRAM, 1, treasury_bytes(1, i64::MAX));
    let long = chain().with(HNT, TOKEN_PROGRAM, 1, mint_bytes(1, 13));
    for chain in [curved, long] {
        assert!(matches!(open(chain), Err(Refusal::Unsupported(_))));
    }
    assert!(open(Chain::default()).is_err());
    let bytes = treasury_bytes(0, i64::MAX);
    assert_eq!(MODULE.trading(Role::Pool, &bytes), Some(true));
    assert_eq!(
        MODULE.trading(Role::Pool, &treasury_bytes(1, i64::MAX)),
        None
    );
}
