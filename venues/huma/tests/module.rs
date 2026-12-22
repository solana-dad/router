//! The module, from the outside: a registry's view of it and a pool
//! written by hand, held to the contract's checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{RENT_SYSVAR, TOKEN_PROGRAM};
use dad_token::pda;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_huma::accounts::{ModeConfig, PAUSED_AT};
use dad_venue_huma::program::{
    account, CONFIG_PROGRAM, HUMA_CONFIG, MODES, POOL_AUTHORITY, POOL_CONFIG, POOL_STATE, PROGRAM,
    USDC, VAULT,
};
use dad_venue_huma::{trade, MODULE};
use dad_venue_jup_earn::accounts::Lending;
use dad_venue_jup_earn::program::{account as earn, PROGRAM as EARN_PROGRAM, REWARDS_PROGRAM};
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
const TOKEN: Address = USDC;
const SHARE: Address = key(3);
const REWARDS: Address = key(4);
const RESERVE: Address = key(5);
const POSITION: Address = key(6);
const MARKET_VAULT: Address = key(7);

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

/// A market of USDC whose token was worth 1.05 at [`LAST`].
fn lending_bytes() -> Vec<u8> {
    bytes(
        earn::LENDING,
        Lending::LEN,
        &[
            (8, TOKEN.as_ref()),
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
            (40, MARKET_VAULT.as_ref()),
            (78, &LAST.to_le_bytes()),
            (86, &ONE.to_le_bytes()),
            (94, &ONE.to_le_bytes()),
            (104, &(3 * SUPPLY).to_le_bytes()),
            (120, &SUPPLY.to_le_bytes()),
        ],
    )
}

/// What this market supplied, all of it free to leave.
fn position_bytes() -> Vec<u8> {
    bytes(
        market::SUPPLY_POSITION,
        124,
        &[
            (8, LENDING.as_ref()),
            (40, TOKEN.as_ref()),
            (72, &[1]),
            (73, &(2 * SUPPLY).to_le_bytes()),
            (97, &1_700_000_000u64.to_le_bytes()),
            (105, &10_000u16.to_le_bytes()),
            (107, &1u64.to_le_bytes()),
        ],
    )
}

/// No rewards.
fn rewards_bytes() -> Vec<u8> {
    bytes(earn::REWARDS, 89, &[])
}

fn mint_bytes(supply: u64) -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[36..44].copy_from_slice(&supply.to_le_bytes());
    d[44] = 6;
    d[45] = 1;
    d
}

/// Where the pool lends, and the wallet its fees are paid to.
const DEPLOYMENT: Address = key(20);
const TREASURY: Address = key(21);
const TOKENS: Address = MODES[0].mint;

/// The pool of the tests: 1e15 atoms of USDC in the mode, a fifth of it
/// lent, 9e14 of its token; 2e12 in the pool's account.
const ASSETS: u64 = 1_000_000_000_000_000;
const ISSUED: u64 = 900_000_000_000_000;

fn mode_bytes(id: Address) -> Vec<u8> {
    let interest = 800.0f64.to_le_bytes();
    let fields: [(usize, &[u8]); 4] = [
        (10, id.as_ref()),
        (42, &7u32.to_le_bytes()),
        (46, b"Classic"),
        (55, &interest),
    ];
    bytes(account::MODE_CONFIG, ModeConfig::LEN, &fields)
}

/// Settings that keep 1e11 atoms in the pool's account, and take 0.2 % of
/// a withdrawal, 1 % of what leaves under a tenth liquid, and all of what
/// leaves under a twentieth.
fn config_bytes() -> Vec<u8> {
    let step = |under: u16, fee: u16| [under.to_le_bytes(), fee.to_le_bytes()].concat();
    let steps = [step(500, 10_000), step(1_000, 100), step(10_000, 20)];
    bytes(
        account::POOL_CONFIG,
        1_100,
        &[
            (73, TREASURY.as_ref()),
            (105, USDC.as_ref()),
            (170, &4u32.to_le_bytes()),
            (178, &(2 * ASSETS).to_le_bytes()),
            (194, &1_000_000u64.to_le_bytes()),
            (210, &(20 * SUPPLY).to_le_bytes()),
            (226, &(10 * SUPPLY).to_le_bytes()),
            (386, &100_000_000_000u64.to_le_bytes()),
            (394, &3u32.to_le_bytes()),
            (398, &steps[0]),
            (562, &steps[1]),
            (726, &steps[2]),
            (890, &[1]),
            (891, DEPLOYMENT.as_ref()),
        ],
    )
}

/// The state: `status`, and `returned` tokens given back at once since
/// this day began.
fn state_bytes(status: u8, returned: u64) -> Vec<u8> {
    let today = 1_700_000_000u64 / 86_400 * 86_400;
    bytes(
        account::POOL_STATE,
        1_300,
        &[
            (9, &[status]),
            (26, &1u32.to_le_bytes()),
            (30, &ASSETS.to_le_bytes()),
            (78, &LAST.to_le_bytes()),
            (246, &1u32.to_le_bytes()),
            (250, MODES[0].key.as_ref()),
            (418, &returned.to_le_bytes()),
            (434, &today.to_le_bytes()),
            (850, &(ASSETS / 5).to_le_bytes()),
        ],
    )
}

fn deployment_bytes(kind: u8) -> Vec<u8> {
    let fields: [(usize, &[u8]); 2] = [(9, &[kind]), (10, LENDING.as_ref())];
    bytes(account::DEPLOYMENT_CONFIG, 202, &fields)
}

fn token_bytes(mint: Address, amount: u64) -> Vec<u8> {
    let mut d = vec![0u8; 165];
    d[..32].copy_from_slice(mint.as_ref());
    d[32..64].copy_from_slice(POOL_AUTHORITY.as_ref());
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[108] = 1;
    d
}

fn chain() -> Chain {
    let shares = pda::ata(&POOL_AUTHORITY, &TOKEN_PROGRAM, &SHARE).unwrap();
    let lender = trade::lender_state(&MODES[0], &TRADER).unwrap();
    let rent = [&6_960u64.to_le_bytes()[..], &1.0f64.to_le_bytes(), &[50]].concat();
    Chain::default()
        .with(MODES[0].key, PROGRAM, 1, mode_bytes(MODES[0].id))
        .with(HUMA_CONFIG, CONFIG_PROGRAM, 1, vec![0; 140])
        .with(POOL_CONFIG, PROGRAM, 1, config_bytes())
        .with(POOL_STATE, PROGRAM, 1, state_bytes(1, 0))
        .with(DEPLOYMENT, PROGRAM, 1, deployment_bytes(1))
        .with(TOKENS, TOKEN_PROGRAM, 1, mint_bytes(ISSUED))
        .with(VAULT, TOKEN_PROGRAM, 1, token_bytes(USDC, 2 * SUPPLY))
        .with(shares, TOKEN_PROGRAM, 1, token_bytes(SHARE, SUPPLY / 2))
        .with(lender, PROGRAM, 1, vec![0; 409])
        .with(RENT_SYSVAR, key(60), 1, rent)
        .with(LENDING, EARN_PROGRAM, 1, lending_bytes())
        .with(TOKEN, TOKEN_PROGRAM, 1, mint_bytes(9 * SUPPLY))
        .with(SHARE, TOKEN_PROGRAM, 1, mint_bytes(SUPPLY))
        .with(RESERVE, MARKET_PROGRAM, 1, reserve_bytes())
        .with(POSITION, MARKET_PROGRAM, 1, position_bytes())
        .with(REWARDS, REWARDS_PROGRAM, 1, rewards_bytes())
}

fn opened(chain: &Chain) -> Arc<dyn Pool> {
    MODULE
        .open(&Candidate::account(MODES[0].key), chain)
        .unwrap()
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

/// What the account says before the mode is opened, held to the mode
/// opened from it, and the descriptor's facts held to the legs it builds.
#[test]
fn the_descriptor_and_the_bytes_hold() {
    const AMOUNT: u64 = 100_000_000;
    let chain = chain();
    let pool = opened(&chain);
    for (input, output) in [(USDC, TOKENS), (TOKENS, USDC)] {
        let quoted = pool
            .quote(&query(&chain, input, AMOUNT, Mode::ExactIn))
            .unwrap();
        let req = request(input, output, AMOUNT, quoted.amount, Mode::ExactIn);
        check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
    }
    check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
}

/// No quote beats the spot answer, over a ladder of amounts, both ways;
/// and a mode worked out answers as one that reads.
#[test]
fn the_spot_answer_and_the_worked_out_mode_hold() {
    let chain = chain();
    let pool = opened(&chain);
    let ladder = [
        1,
        10,
        1_000,
        1_000_000,
        100_000_007,
        2_100_000_000_000,
        9_000_000_000_000,
        u64::MAX,
    ];
    for input in [USDC, TOKENS] {
        check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
    }
    check::worked_out(&*pool, &ladder, &chain, &CLOCK).unwrap();
}

/// A deposit is at the hour's interest and a withdrawal pays 0.2 %, out of
/// the pool's account and then out of the market; what the program cannot
/// do is refused or declined.
#[test]
fn a_swap_is_at_the_rate_or_says_why() {
    let chain = chain();
    let pool = opened(&chain);
    let ask = |input, amount, mode| {
        pool.quote(&query(&chain, input, amount, mode))
            .map(|quoted| (quoted.amount, quoted.fee_amount))
    };
    let hour = 1.0 + 0.08 * 3_600.0 / 31_536_000.0;
    let rate = ASSETS as f64 * hour / ISSUED as f64;
    let (tokens, _) = ask(USDC, SUPPLY, Mode::ExactIn).unwrap();
    assert!((SUPPLY as f64 / tokens as f64 - rate).abs() < 1e-9);
    for amount in [SUPPLY, 2 * SUPPLY] {
        let (paid, fee) = ask(TOKENS, amount, Mode::ExactIn).unwrap();
        let worth = paid + fee;
        assert!((worth as f64 / amount as f64 - rate).abs() < 1e-9);
        assert_eq!(fee, (worth * 20).div_ceil(10_000), "{amount}");
    }
    // The pool's share of the market is worth 5.25e11 and no more; a day
    // gives back 1e13; a deposit is a million atoms at least and stays
    // under the cap.
    for (input, amount) in [
        (TOKENS, 3 * SUPPLY),
        (TOKENS, 10 * SUPPLY + 1),
        (TOKENS, 1),
        (USDC, 999_999),
        (USDC, ASSETS),
    ] {
        assert_eq!(ask(input, amount, Mode::ExactIn), Err(Refusal::NoDepth));
    }
    assert_eq!(ask(key(99), 1, Mode::ExactIn), Err(Refusal::NotThePool));
    let pinned = ask(USDC, 1_000_000, Mode::ExactOut);
    assert!(matches!(pinned, Err(Refusal::Unsupported(_))));
    let zero = ask(USDC, 0, Mode::ExactIn);
    assert!(matches!(zero, Err(Refusal::Degenerate(_))));

    let leg = |req: LegReq| pool.leg(&req, &chain, &CLOCK);
    let deposit = |mode| request(USDC, TOKENS, 1_000_000, 1, mode);
    assert!(leg(deposit(Mode::ExactIn)).is_ok());
    assert!(matches!(
        leg(deposit(Mode::ExactOut)),
        Err(Decline::ExactOutShape(_))
    ));
    let theirs = LegReq {
        recipient: OTHER_WALLET,
        ..deposit(Mode::ExactIn)
    };
    assert!(matches!(leg(theirs), Err(Decline::Recipient(_))));
    let stranger = request(key(99), USDC, 1_000, 1, Mode::ExactIn);
    assert!(matches!(leg(stranger), Err(Decline::Layout(_))));
}

/// A first withdrawal opens the lender's account ahead of the swap at the
/// payer's cost; one after it does not; one whose lender is not held is
/// declined with the address to read.
#[test]
fn a_first_withdrawal_opens_the_lenders_account() {
    let chain = chain();
    let pool = opened(&chain);
    let req = request(TOKENS, USDC, 1_000_000, 1, Mode::ExactIn);
    let known = pool.leg(&req, &chain, &CLOCK).unwrap();
    assert_eq!((known.before.len(), known.payer_rent), (0, 0));

    let lender = trade::lender_state(&MODES[0], &TRADER).unwrap();
    // An address somebody sent lamports to is not a lender's account yet.
    let funded = chain.clone().with(lender, key(61), 1_000, Vec::new());
    let first = pool.leg(&req, &funded, &CLOCK).unwrap();
    assert_eq!(first.before.len(), 1);
    assert_eq!(first.before[0].accounts[0].pubkey, PAYER);
    let rent = (128 + 409) * 6_960 - 1_000;
    assert_eq!((first.payer_rent, first.rent_ahead), (rent, rent));
    assert_eq!(first.swap, known.swap);

    let mut unknown = chain;
    unknown.held.remove(&lender);
    assert_eq!(
        pool.leg(&req, &unknown, &CLOCK).unwrap_err(),
        Decline::NotHeld(lender)
    );
}

/// The day's limit counts what was given back since the day began; a pool
/// paused, not on, ahead of the clock, or that lends elsewhere says so.
#[test]
fn what_does_not_trade_says_so() {
    let ask = |chain: &Chain, input, clock: &Clock| {
        let asked = Query {
            clock,
            ..query(chain, input, 1_000_000, Mode::ExactIn)
        };
        opened(chain).quote(&asked).map(|quoted| quoted.amount)
    };
    let given = |returned| chain().with(POOL_STATE, PROGRAM, 1, state_bytes(1, returned));
    assert!(ask(&given(10 * SUPPLY - 1_000_000), TOKENS, &CLOCK).is_ok());
    let over = given(10 * SUPPLY - 999_999);
    assert_eq!(ask(&over, TOKENS, &CLOCK), Err(Refusal::NoDepth));
    let tomorrow = Clock {
        unix_timestamp: CLOCK.unix_timestamp + 86_400,
        ..CLOCK
    };
    assert!(ask(&over, TOKENS, &tomorrow).is_ok());

    let off = chain().with(POOL_STATE, PROGRAM, 1, state_bytes(2, 0));
    let mut huma = vec![0; 140];
    huma[PAUSED_AT] = 1;
    let paused = chain().with(HUMA_CONFIG, CONFIG_PROGRAM, 1, huma);
    let early = Clock {
        unix_timestamp: LAST as i64 - 1,
        ..CLOCK
    };
    for (chain, clock) in [(&off, &CLOCK), (&paused, &CLOCK), (&chain(), &early)] {
        for input in [USDC, TOKENS] {
            let answer = ask(chain, input, clock);
            assert!(matches!(answer, Err(Refusal::Inactive(_))), "{answer:?}");
        }
    }
    let elsewhere = chain().with(DEPLOYMENT, PROGRAM, 1, deployment_bytes(2));
    assert!(ask(&elsewhere, USDC, &CLOCK).is_ok());
    let answer = ask(&elsewhere, TOKENS, &CLOCK);
    assert!(matches!(answer, Err(Refusal::Unsupported(_))));

    let other = chain().with(MODES[0].key, PROGRAM, 1, mode_bytes(key(9)));
    let open = |chain: &Chain| {
        MODULE
            .open(&Candidate::account(MODES[0].key), chain)
            .map(|_| ())
    };
    assert!(matches!(open(&other), Err(Refusal::Unsupported(_))));
    assert!(open(&Chain::default()).is_err());
    let trading = |id| MODULE.trading(Role::Pool, &mode_bytes(id));
    assert_eq!((trading(MODES[1].id), trading(key(9))), (Some(true), None));
}
