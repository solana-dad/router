//! The module, from the outside: a registry's view of it and a market
//! written by hand, held to the contract's checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_jup_earn::accounts::Lending;
use dad_venue_jup_earn::program::{account, PROGRAM, REWARDS_PROGRAM};
use dad_venue_jup_earn::MODULE;
use dad_venue_juplend::program::{account as market, MARKET_PROGRAM};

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

const LENDING: Address = key(1);
/// The token lent and the one issued for it.
const TOKEN: Address = key(2);
const SHARE: Address = key(3);
const REWARDS: Address = key(4);
const RESERVE: Address = key(5);
const POSITION: Address = key(6);
const VAULT: Address = key(7);

const ONE: u64 = 1_000_000_000_000;
const SUPPLY: u64 = 1_000_000_000_000;
/// Before [`CLOCK`]'s second, by an hour.
const LAST: u64 = 1_700_000_000 - 3_600;

fn bytes(prefix: [u8; 8], len: usize, fields: &[(usize, &[u8])]) -> Vec<u8> {
    let mut d = vec![0u8; len];
    d[..8].copy_from_slice(&prefix);
    for (at, field) in fields {
        d[*at..at + field.len()].copy_from_slice(field);
    }
    d
}

/// A market whose token was worth 1.05 at [`LAST`], of `mint` against
/// [`SHARE`].
fn lending_bytes(mint: Address) -> Vec<u8> {
    bytes(
        account::LENDING,
        Lending::LEN,
        &[
            (8, mint.as_ref()),
            (40, SHARE.as_ref()),
            (75, REWARDS.as_ref()),
            (107, &ONE.to_le_bytes()),
            (115, &(ONE / 100 * 105).to_le_bytes()),
            (123, &LAST.to_le_bytes()),
            (131, RESERVE.as_ref()),
            (163, POSITION.as_ref()),
        ],
    )
}

/// What the lending market keeps of the token: 3e12 supplied, 1e12 lent,
/// at one and with no interest until now.
fn reserve_bytes() -> Vec<u8> {
    bytes(
        market::RESERVE,
        184,
        &[
            (8, TOKEN.as_ref()),
            (40, VAULT.as_ref()),
            (78, &LAST.to_le_bytes()),
            (86, &ONE.to_le_bytes()),
            (94, &ONE.to_le_bytes()),
            (104, &(3 * SUPPLY).to_le_bytes()),
            (120, &SUPPLY.to_le_bytes()),
        ],
    )
}

/// What this market supplied, of which `left` must stay; active or not.
fn position_bytes(left: u64, paused: bool) -> Vec<u8> {
    bytes(
        market::SUPPLY_POSITION,
        124,
        &[
            (8, LENDING.as_ref()),
            (40, TOKEN.as_ref()),
            (72, &[1]),
            (73, &(2 * SUPPLY).to_le_bytes()),
            (81, &left.to_le_bytes()),
            (97, &1_700_000_000u64.to_le_bytes()),
            (105, &10_000u16.to_le_bytes()),
            (107, &1u64.to_le_bytes()),
            (123, &[u8::from(paused)]),
        ],
    )
}

/// Rewards of a tenth of what is lent in a year, for a day from [`LAST`].
fn rewards_bytes() -> Vec<u8> {
    let a_year = SUPPLY / 100 * 105 / 10;
    bytes(
        account::REWARDS,
        89,
        &[
            (48, &86_400u64.to_le_bytes()),
            (56, &LAST.to_le_bytes()),
            (64, &a_year.to_le_bytes()),
        ],
    )
}

fn mint_bytes(supply: u64) -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[36..44].copy_from_slice(&supply.to_le_bytes());
    d[44] = 6;
    d[45] = 1;
    d
}

fn chain() -> Chain {
    Chain::default()
        .with(LENDING, PROGRAM, 1, lending_bytes(TOKEN))
        .with(TOKEN, TOKEN_PROGRAM, 1, mint_bytes(9 * SUPPLY))
        .with(SHARE, TOKEN_PROGRAM, 1, mint_bytes(SUPPLY))
        .with(RESERVE, MARKET_PROGRAM, 1, reserve_bytes())
        .with(POSITION, MARKET_PROGRAM, 1, position_bytes(0, false))
        .with(REWARDS, REWARDS_PROGRAM, 1, rewards_bytes())
}

fn opened(chain: &Chain) -> Arc<dyn Pool> {
    MODULE.open(&Candidate::account(LENDING), chain).unwrap()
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
/// opened from it, and the descriptor's facts held to the legs it builds.
#[test]
fn the_descriptor_and_the_bytes_hold() {
    const AMOUNT: u64 = 100_000_000;
    let chain = chain();
    let pool = opened(&chain);
    for (input, output) in [(TOKEN, SHARE), (SHARE, TOKEN)] {
        let quoted = pool
            .quote(&query(&chain, input, AMOUNT, Mode::ExactIn))
            .unwrap();
        let req = request(input, output, AMOUNT, quoted.amount, Mode::ExactIn);
        check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
    }
    check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
}

/// No quote beats the spot answer, over a ladder of amounts, both ways;
/// and a market worked out answers as one that reads.
#[test]
fn the_spot_answer_and_the_worked_out_market_hold() {
    let chain = chain();
    let pool = opened(&chain);
    let ladder = [1, 10, 1_000, 10_049, 100_000_000, 999_999_999, u64::MAX];
    for input in [TOKEN, SHARE] {
        check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
    }
    check::worked_out(&*pool, &ladder, &chain, &CLOCK).unwrap();
}

/// A swap is at 1.05 and an hour of a tenth a year; a withdrawal costs what
/// its redemption pays; what the program cannot do is refused or declined.
#[test]
fn a_swap_is_at_the_rate_or_says_why() {
    let chain = chain();
    let pool = opened(&chain);
    let ask = |input, amount, mode| {
        pool.quote(&query(&chain, input, amount, mode))
            .map(|quoted| quoted.amount)
    };
    let paid = ask(SHARE, SUPPLY / 2, Mode::ExactIn).unwrap();
    let rate = 1.05 * (1.0 + 0.1 * 3_600.0 / 31_536_000.0);
    assert!((paid as f64 / (SUPPLY / 2) as f64 - rate).abs() < 1e-11);
    assert_eq!(ask(SHARE, paid, Mode::ExactOut), Ok(SUPPLY / 2));
    let shares = ask(TOKEN, paid, Mode::ExactIn).unwrap();
    assert!(shares == SUPPLY / 2 || shares + 1 == SUPPLY / 2);
    for (input, amount) in [
        (TOKEN, 9),
        (SHARE, 1),
        (SHARE, SUPPLY + 1),
        (TOKEN, u64::MAX),
    ] {
        assert_eq!(ask(input, amount, Mode::ExactIn), Err(Refusal::NoDepth));
    }
    assert_eq!(ask(key(99), 1, Mode::ExactIn), Err(Refusal::NotThePool));
    let pinned = ask(TOKEN, 1_000, Mode::ExactOut);
    assert!(matches!(pinned, Err(Refusal::Unsupported(_))));
    let zero = ask(TOKEN, 0, Mode::ExactIn);
    assert!(matches!(zero, Err(Refusal::Degenerate(_))));

    let leg = |req: LegReq| pool.leg(&req, &chain, &CLOCK);
    let deposit = |mode| request(TOKEN, SHARE, 1_000, 900, mode);
    assert!(leg(deposit(Mode::ExactIn)).is_ok());
    assert!(matches!(
        leg(deposit(Mode::ExactOut)),
        Err(Decline::ExactOutShape(_))
    ));
    let withdraw = leg(request(SHARE, TOKEN, 1_000, 1_000, Mode::ExactOut)).unwrap();
    assert_eq!(withdraw.amount_in_at, None);
    let theirs = LegReq {
        recipient: OTHER_WALLET,
        ..deposit(Mode::ExactIn)
    };
    assert!(matches!(leg(theirs), Err(Decline::Recipient(_))));
    let stranger = request(key(99), SHARE, 1_000, 1, Mode::ExactIn);
    assert!(matches!(leg(stranger), Err(Decline::Layout(_))));
}

/// The withdrawal limit is no depth past it; a market that is paused, not
/// counted yet at the clock, or of another kind says so.
#[test]
fn what_does_not_trade_says_so() {
    let ask = |chain: &Chain, clock: &Clock| {
        let asked = Query {
            clock,
            ..query(chain, SHARE, SUPPLY / 2, Mode::ExactIn)
        };
        opened(chain).quote(&asked).map(|quoted| quoted.amount)
    };
    assert!(ask(&chain(), &CLOCK).is_ok());
    let held = position_bytes(2 * SUPPLY - 1_000, false);
    let limited = chain().with(POSITION, MARKET_PROGRAM, 1, held);
    assert_eq!(ask(&limited, &CLOCK), Err(Refusal::NoDepth));
    let paused = chain().with(POSITION, MARKET_PROGRAM, 1, position_bytes(0, true));
    assert!(matches!(ask(&paused, &CLOCK), Err(Refusal::Inactive(_))));
    let early = Clock {
        unix_timestamp: LAST as i64 - 1,
        ..CLOCK
    };
    assert!(matches!(ask(&chain(), &early), Err(Refusal::Inactive(_))));

    let one_mint = chain().with(LENDING, PROGRAM, 1, lending_bytes(SHARE));
    let open = |chain: &Chain| MODULE.open(&Candidate::account(LENDING), chain).map(|_| ());
    assert!(matches!(open(&one_mint), Err(Refusal::Degenerate(_))));
    assert!(open(&Chain::default()).is_err());
    let trading = |mint| MODULE.trading(Role::Pool, &lending_bytes(mint));
    assert_eq!((trading(TOKEN), trading(SHARE)), (Some(true), None));
}
