//! The module, from the outside: a registry's view of it and a vault
//! written by hand, held to the contract's checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_solayer::accounts::{Vault, VAULT_PREFIX};
use dad_venue_solayer::program::PROGRAM;
use dad_venue_solayer::MODULE;

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const POOL: Address = key(1);
const TOKEN: Address = key(2);
const ASSET: Address = key(3);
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

const LIQUID: u64 = 5_000_000_000;

/// The account the vault holds its asset in.
fn holding() -> Address {
    dad_token::pda::ata(&POOL, &TOKEN_PROGRAM, &ASSET).unwrap()
}

fn vault_bytes(token: Address, asset: Address, holding: Address) -> Vec<u8> {
    let mut d = vec![0u8; Vault::LEN];
    d[..8].copy_from_slice(&VAULT_PREFIX);
    d[41..73].copy_from_slice(token.as_ref());
    d[73..105].copy_from_slice(asset.as_ref());
    d[105..137].copy_from_slice(holding.as_ref());
    d
}

/// A mint of nine decimals.
fn mint_bytes() -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[44] = 9;
    d[45] = 1;
    d
}

/// A token account of the vault's, frozen or not.
fn holding_bytes(mint: Address, amount: u64, frozen: bool) -> Vec<u8> {
    let mut d = vec![0u8; 165];
    d[..32].copy_from_slice(mint.as_ref());
    d[32..64].copy_from_slice(POOL.as_ref());
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[108] = if frozen { 2 } else { 1 };
    d
}

/// A vault whose account holds `amount` of the asset.
fn chain_of(amount: u64) -> Chain {
    Chain::default()
        .with(POOL, PROGRAM, 1, vault_bytes(TOKEN, ASSET, holding()))
        .with(TOKEN, TOKEN_PROGRAM, 1, mint_bytes())
        .with(ASSET, TOKEN_PROGRAM, 1, mint_bytes())
        .with(
            holding(),
            TOKEN_PROGRAM,
            1,
            holding_bytes(ASSET, amount, false),
        )
}

fn chain() -> Chain {
    chain_of(LIQUID)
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
    for (input, output) in [(TOKEN, ASSET), (ASSET, TOKEN)] {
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
    for input in [TOKEN, ASSET] {
        check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
    }
    check::worked_out(&*pool, &ladder, &chain, &CLOCK).unwrap();
}

/// An atom for an atom, as far as what the vault holds goes; what the
/// program cannot do is refused, and a leg asked for more than its amount
/// or for another wallet is declined.
#[test]
fn a_swap_pays_its_amount_or_says_why() {
    let chain = chain();
    let pool = opened(&chain);
    let ask = |input, amount, mode| {
        pool.quote(&query(&chain, input, amount, mode))
            .map(|quoted| quoted.amount)
    };
    let exact = |input, amount| ask(input, amount, Mode::ExactIn);
    assert_eq!(exact(TOKEN, 1), Ok(1));
    assert_eq!(exact(TOKEN, LIQUID), Ok(LIQUID));
    assert_eq!(exact(TOKEN, LIQUID + 1), Err(Refusal::NoDepth));
    let room = u64::MAX - LIQUID;
    assert_eq!(exact(ASSET, room), Ok(room));
    assert_eq!(exact(ASSET, room + 1), Err(Refusal::NoDepth));
    assert!(matches!(exact(TOKEN, 0), Err(Refusal::Degenerate(_))));
    assert_eq!(exact(key(99), 1), Err(Refusal::NotThePool));
    assert!(matches!(
        ask(TOKEN, 1_000, Mode::ExactOut),
        Err(Refusal::Unsupported(_))
    ));

    let req = |amount_out, mode| request(TOKEN, ASSET, 1_000, amount_out, mode);
    let leg = |req: LegReq| pool.leg(&req, &chain, &CLOCK);
    assert!(leg(req(1_000, Mode::ExactIn)).is_ok());
    assert!(matches!(
        leg(req(1_001, Mode::ExactIn)),
        Err(Decline::Layout(_))
    ));
    assert!(matches!(
        leg(req(900, Mode::ExactOut)),
        Err(Decline::ExactOutShape(_))
    ));
    let theirs = LegReq {
        recipient: OTHER_WALLET,
        ..req(1_000, Mode::ExactIn)
    };
    assert!(matches!(leg(theirs), Err(Decline::Recipient(_))));

    // A vault that holds nothing takes and does not give.
    let empty = chain_of(0);
    let dry = opened(&empty);
    let ask = |input| dry.quote(&query(&empty, input, 1, Mode::ExactIn));
    assert_eq!(ask(TOKEN), Err(Refusal::NoDepth));
    assert!(ask(ASSET).is_ok());
}

/// Not opened: a mint of a program the vault's does not call, one mint
/// twice, a holding the program would not find, an account not held. A
/// vault whose holding is frozen opens and is inactive.
#[test]
fn what_is_no_vault_is_not_opened() {
    let open = |chain: &Chain| {
        MODULE
            .open(&Candidate::account(POOL), chain)
            .map(|_| ())
            .unwrap_err()
    };
    let extended = chain().with(ASSET, TOKEN_2022_PROGRAM, 1, mint_bytes());
    assert!(matches!(open(&extended), Refusal::Unsupported(_)));
    let one = vault_bytes(ASSET, ASSET, holding());
    assert_eq!(MODULE.trading(Role::Pool, &one), None);
    let one = chain().with(POOL, PROGRAM, 1, one);
    assert!(matches!(open(&one), Refusal::Degenerate(_)));
    let elsewhere = chain().with(POOL, PROGRAM, 1, vault_bytes(TOKEN, ASSET, key(9)));
    assert!(matches!(open(&elsewhere), Refusal::Degenerate(_)));
    open(&Chain::default());
    let bytes = vault_bytes(TOKEN, ASSET, holding());
    assert_eq!(MODULE.trading(Role::Pool, &bytes), Some(true));

    let frozen = holding_bytes(ASSET, LIQUID, true);
    let frozen = chain().with(holding(), TOKEN_PROGRAM, 1, frozen);
    let quote = opened(&frozen).quote(&query(&frozen, TOKEN, 1, Mode::ExactIn));
    assert!(matches!(quote, Err(Refusal::Inactive(_))));
}
