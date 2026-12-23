//! The module, from the outside: a registry's view of it, a pool written
//! by hand, and the pools recorded from mainnet (`data/README.md`), held
//! to the contract's checks (`dad_venue::check`) and to what the venue's
//! program paid on the same accounts in the conformance bench
//! (`data/swaps.in`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, Kept, LegReq, Mode, Pool,
    Query, Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_fluxbeam::accounts::{PoolState, PREFIX};
use dad_venue_fluxbeam::program::{self, PROGRAM};
use dad_venue_fluxbeam::{FluxBeamPool, MODULE};

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const POOL: Address = key(1);
const MINT_A: Address = key(2);
const MINT_B: Address = key(3);
const VAULT_A: Address = key(4);
const VAULT_B: Address = key(5);
const POOL_MINT: Address = key(6);
const FEE_ACCOUNT: Address = key(7);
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

/// A pool account of the program: FluxBeam's most common fees, 20 in
/// 10,000 to the pool and 5 in 10,000 to the owner, and the curve `curve`.
fn pool_bytes(bump: u8, curve: u8) -> Vec<u8> {
    let mut d = vec![0u8; PoolState::LEN];
    d[..2].copy_from_slice(&PREFIX);
    d[PoolState::BUMP_AT] = bump;
    for (at, key) in [
        (PoolState::POOL_TOKEN_PROGRAM_AT, TOKEN_PROGRAM),
        (PoolState::VAULT_A_AT, VAULT_A),
        (PoolState::VAULT_B_AT, VAULT_B),
        (PoolState::POOL_MINT_AT, POOL_MINT),
        (PoolState::MINT_A_AT, MINT_A),
        (PoolState::MINT_B_AT, MINT_B),
        (PoolState::FEE_ACCOUNT_AT, FEE_ACCOUNT),
    ] {
        d[at..at + 32].copy_from_slice(key.as_ref());
    }
    for (i, word) in [20u64, 10_000, 5, 10_000, 0, 0, 20, 10_000]
        .iter()
        .enumerate()
    {
        let at = PoolState::FEES_AT + 8 * i;
        d[at..at + 8].copy_from_slice(&word.to_le_bytes());
    }
    d[PoolState::CURVE_AT] = curve;
    d
}

/// A mint of the token program: initialized, six decimals.
fn mint() -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[44] = 6;
    d[45] = 1;
    d
}

/// A token account of the token program: `mint`, `owner`, `amount`.
fn token_account(mint: &Address, owner: &Address, amount: u64) -> Vec<u8> {
    let mut d = vec![0u8; 165];
    d[..32].copy_from_slice(mint.as_ref());
    d[32..64].copy_from_slice(owner.as_ref());
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[108] = 1;
    d
}

/// The pool of curve `curve`, its vaults holding a million A and three
/// million B.
fn chain_of(curve: u8) -> Chain {
    let (authority, bump) = dad_token::pda::find(&[POOL.as_ref()], &PROGRAM).unwrap();
    assert_eq!(program::authority(&POOL, bump, &PROGRAM), Some(authority));
    Chain::default()
        .with(POOL, PROGRAM, pool_bytes(bump, curve))
        .with(MINT_A, TOKEN_PROGRAM, mint())
        .with(MINT_B, TOKEN_PROGRAM, mint())
        .with(
            VAULT_A,
            TOKEN_PROGRAM,
            token_account(&MINT_A, &authority, 1_000_000),
        )
        .with(
            VAULT_B,
            TOKEN_PROGRAM,
            token_account(&MINT_B, &authority, 3_000_000),
        )
}

fn chain() -> Chain {
    chain_of(0)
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
    let chain = chain();
    let pool = opened(&chain);
    for (input, output) in [(MINT_A, MINT_B), (MINT_B, MINT_A)] {
        let quoted = pool
            .quote(&query(&chain, input, 10_000, Mode::ExactIn))
            .unwrap();
        let req = request(input, output, 10_000, quoted.amount, Mode::ExactIn);
        check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
    }
    check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
}

/// No quote beats the spot answer and the bound, both ways, over a
/// ladder of amounts.
#[test]
fn the_spot_answer_holds() {
    let chain = chain();
    let pool = opened(&chain);
    let ladder = [1, 3, 10, 1_000, 10_049, 100_000, 999_999, u64::MAX];
    for input in [MINT_A, MINT_B] {
        check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
    }
}

/// What the pool works out is what it reads, on its accounts and on each
/// state one of them can move to.
#[test]
fn what_is_worked_out_is_what_is_read() {
    let chain = chain();
    let pool = opened(&chain);
    check::worked_out(&*pool, &[1, 1_000, 500_000], &chain, &CLOCK).unwrap();
}

/// The program pins no output: an exact-out quote is unsupported and an
/// exact-out leg is declined for its shape.
#[test]
fn an_exact_output_is_neither_quoted_nor_built() {
    let chain = chain();
    let pool = opened(&chain);
    assert!(matches!(
        pool.quote(&query(&chain, MINT_A, 1_000, Mode::ExactOut)),
        Err(Refusal::Unsupported(_))
    ));
    let req = request(MINT_A, MINT_B, 1_000, 1_000, Mode::ExactOut);
    assert!(matches!(
        pool.leg(&req, &chain, &CLOCK),
        Err(Decline::ExactOutShape(_))
    ));
}

/// A curve the module does not price is opened and never quoted or
/// built; its account still says it trades.
#[test]
fn another_curve_is_opened_and_not_priced() {
    let chain = chain_of(1);
    assert_eq!(MODULE.trading(Role::Pool, &pool_bytes(0, 1)), Some(true));
    let pool = opened(&chain);
    assert!(matches!(
        pool.quote(&query(&chain, MINT_A, 1_000, Mode::ExactIn)),
        Err(Refusal::Unsupported(_))
    ));
    let req = request(MINT_A, MINT_B, 1_000, 0, Mode::ExactIn);
    assert!(matches!(
        pool.leg(&req, &chain, &CLOCK),
        Err(Decline::Layout(_))
    ));
}

/// A vault the caller does not hold is refused with its address, never
/// priced as empty.
#[test]
fn a_vault_not_held_is_named() {
    let mut chain = chain();
    chain.held.remove(&VAULT_B);
    let pool = opened(&chain);
    assert_eq!(
        pool.quote(&query(&chain, MINT_A, 1_000, Mode::ExactIn)),
        Err(Refusal::NotHeld(VAULT_B))
    );
}

/// A mint the caller does not hold opens no pool: its token program is
/// read from it.
#[test]
fn a_mint_not_held_is_named() {
    let mut chain = chain();
    chain.held.remove(&MINT_B);
    assert_eq!(
        MODULE.open(&Candidate::account(POOL), &chain).err(),
        Some(Refusal::NotHeld(MINT_B))
    );
}

/// A vault the pool's authority does not hold is no reserve of the pool.
#[test]
fn a_vault_of_another_authority_is_refused() {
    let chain = chain().with(
        VAULT_B,
        TOKEN_PROGRAM,
        token_account(&MINT_B, &OTHER_WALLET, 3_000_000),
    );
    let pool = opened(&chain);
    assert!(matches!(
        pool.quote(&query(&chain, MINT_A, 1_000, Mode::ExactIn)),
        Err(Refusal::Degenerate(_))
    ));
}

/// A mint under Token-2022 is read for its program, and the leg names its
/// accounts under it.
#[test]
fn a_mint_under_token_2022_is_traded_under_it() {
    let (authority, _) = dad_token::pda::find(&[POOL.as_ref()], &PROGRAM).unwrap();
    let chain = chain().with(MINT_B, TOKEN_2022_PROGRAM, mint()).with(
        VAULT_B,
        TOKEN_2022_PROGRAM,
        token_account(&MINT_B, &authority, 3_000_000),
    );
    let pool = FluxBeamPool::at(POOL, &chain).unwrap();
    assert_eq!(pool.pair().quote.token_program, TOKEN_2022_PROGRAM);
    let quoted = pool
        .quote(&query(&chain, MINT_A, 10_000, Mode::ExactIn))
        .unwrap();
    let leg = pool
        .leg(
            &request(MINT_A, MINT_B, 10_000, quoted.amount, Mode::ExactIn),
            &chain,
            &CLOCK,
        )
        .unwrap();
    assert_eq!(leg.output_token_program, TOKEN_2022_PROGRAM);
    assert_eq!(leg.compute_units, pool.compute_units());
}

/// A recorded pool (`data/cases.in`): its name, address, the clock of its
/// slot (slot, seconds, epoch), and its accounts with their owners.
type Recorded = (
    &'static str,
    &'static str,
    (u64, i64, u64),
    &'static [(&'static str, &'static str, &'static [u8])],
);

const POOLS: &[Recorded] = &include!("data/cases.in");

/// A swap the program ran in the conformance bench (`data/swaps.in`): the
/// pool, whether A goes in, the amount, and what reached the recipient,
/// the fee the module stated and what left the trader.
type Swap = (
    &'static str,
    bool,
    u64,
    Result<(u64, u64, u64), &'static str>,
);

const SWAPS: &[Swap] = &include!("data/swaps.in");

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

/// **Every quote of a recorded pool is what the program paid on the same
/// accounts**, to the atom, with what left the trader; and where the
/// module has no number the program refused the swap.
#[test]
fn every_quote_is_what_the_program_paid() {
    let (mut held, mut left) = (0, 0);
    for (name, a_in, amount, paid) in SWAPS {
        let (key, chain, clock) = recorded(name);
        let pool = FluxBeamPool::at(key, &chain).unwrap();
        let pair = pool.pair();
        let input = if *a_in {
            pair.base.mint
        } else {
            pair.quote.mint
        };
        let q = Query {
            accounts: &chain,
            clock: &clock,
            input,
            amount: *amount,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        };
        let answer = pool.priced(&q).and_then(|priced| {
            let quoted = pool.quote(&q)?;
            Ok((quoted.amount, quoted.fee_amount, priced.takes))
        });
        match paid {
            Ok(paid) => assert_eq!(answer, Ok(*paid), "{name}: {amount}, A in: {a_in}"),
            Err(why) => {
                assert_eq!(*why, "no_depth");
                assert_eq!(
                    answer,
                    Err(Refusal::NoDepth),
                    "{name}: {amount}, A in: {a_in}"
                );
            }
        }
        // A swap that leaves some of its input was said to.
        if paid.is_ok_and(|(_, _, takes)| takes < *amount) {
            assert_eq!(pool.keeps_input(&q), Kept::Dust, "{name}: {amount}");
            left += 1;
        }
        held += 1;
    }
    assert_eq!((held, left), (140, 50));
}

/// **The contract's four checks on every recorded pool the module
/// prices**: what its account says before it is opened, the descriptor
/// held to its legs, the spot answer against its quotes, and what it works
/// out against what it reads.
#[test]
fn the_contracts_checks_hold_on_every_recorded_pool() {
    let ladder = [
        1,
        1_000,
        1_000_000,
        1_000_000_000,
        500_000_000_000,
        u64::MAX,
    ];
    let mut held = 0;
    for (name, ..) in POOLS {
        let (key, chain, clock) = recorded(name);
        let pool = MODULE.open(&Candidate::account(key), &chain).unwrap();
        check::bytes(&MODULE, &*pool, &chain, &clock).unwrap_or_else(|why| panic!("{name}: {why}"));
        if *name == "constant-price" {
            continue;
        }
        let pair = pool.pair();
        // A mint's capped transfer fee changes the rate between the
        // trader's amounts. Check one rate between the pool's amounts.
        for (source, destination) in [(pair.base, pair.quote), (pair.quote, pair.base)] {
            let (input, output) = (source.mint, destination.mint);
            let fees = |side: dad_venue::Side| {
                dad_token::mint::transfer_fee(&chain, &side.mint, &side.token_program)
                    .unwrap()
                    .filter(|fee| fee.charges(Some(clock.epoch)))
            };
            let (fee_in, fee_out) = (fees(source), fees(destination));
            let arrives = |sent| {
                fee_in.map_or(sent, |fee| {
                    fee.after_fee_at(sent, Some(clock.epoch)).unwrap()
                })
            };
            let received = |sent| {
                fee_out.map_or(sent, |fee| {
                    fee.after_fee_at(sent, Some(clock.epoch)).unwrap()
                })
            };
            let kept = check::Kept {
                input: &arrives,
                output: &received,
            };
            check::spot_net(
                &*pool,
                &input,
                &ladder,
                Walk::WIDEST,
                &chain,
                &clock,
                (fee_in.is_some() || fee_out.is_some()).then_some(&kept),
            )
            .unwrap_or_else(|why| panic!("{name}: {input}: {why}"));
            let q = Query {
                accounts: &chain,
                clock: &clock,
                input,
                amount: 1_000_000,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            };
            let Ok(quoted) = pool.quote(&q) else {
                continue;
            };
            let req = request(input, output, 1_000_000, quoted.amount, Mode::ExactIn);
            check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &clock)
                .unwrap_or_else(|why| panic!("{name}: {input}: {why}"));
        }
        check::worked_out(&*pool, &[1, 1_000_000, 1_000_000_000], &chain, &clock)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        held += 1;
    }
    assert_eq!(held, 10);
}
