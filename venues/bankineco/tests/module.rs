//! The module, from the outside: a registry's view of it and a vault
//! written by hand, held to the contract's checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Side, Venue, Walk,
};
use dad_venue_bankineco::accounts::{Tranches, Vault, TRANCHES_PREFIX, VAULT_PREFIX};
use dad_venue_bankineco::program::{Kept, PROGRAM};
use dad_venue_bankineco::MODULE;

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const VAULT: Address = key(1);
const SHARE: Address = key(2);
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

/// **What a vault written here says**: its shares, what they and two
/// tranches are worth, the asset's price, a withdrawal's fee.
#[derive(Clone, Copy)]
struct Said {
    halted: bool,
    shares: u64,
    value: u64,
    tranches: Option<(u64, u64)>,
    price: u64,
    priced_at: i64,
    burn_fee_bps: u16,
    most_value: u64,
    /// What it lets out in a hundred seconds, of which some is used.
    limit: (u64, u64),
}

const PLAIN: Said = Said {
    halted: false,
    shares: 10_000_000_000,
    value: 12_000_000_000,
    tranches: None,
    price: 1_000_000,
    priced_at: CLOCK.unix_timestamp - 60,
    burn_fee_bps: 5,
    most_value: 0,
    limit: (0, 0),
};

fn vault_bytes(said: &Said) -> Vec<u8> {
    let mut d = vec![0u8; Vault::LEN];
    let mut put = |at: usize, bytes: &[u8]| d[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, &VAULT_PREFIX);
    put(9, &[6]);
    put(
        12,
        &[u8::from(said.halted), u8::from(said.tranches.is_some())],
    );
    put(Vault::SHARE_AT, SHARE.as_ref());
    put(98, &said.burn_fee_bps.to_le_bytes());
    put(656, &said.most_value.to_le_bytes());
    put(1_568, &said.value.to_le_bytes());
    put(1_576, &said.shares.to_le_bytes());
    put(1_616, &(CLOCK.unix_timestamp - 10).to_le_bytes());
    put(1_624, &100u64.to_le_bytes());
    put(1_632, &said.limit.0.to_le_bytes());
    put(1_640, &said.limit.1.to_le_bytes());
    let base = Vault::HOLDINGS_AT;
    put(base, ASSET.as_ref());
    put(base + 32, &said.price.to_le_bytes());
    put(base + 40, &said.priced_at.to_le_bytes());
    put(base + 48, &[6, 0, 0, 1]);
    d
}

fn tranches_bytes((junior, senior): (u64, u64)) -> Vec<u8> {
    let mut d = vec![0u8; Tranches::LEN];
    d[..8].copy_from_slice(&TRANCHES_PREFIX);
    d[16..48].copy_from_slice(VAULT.as_ref());
    d[Tranches::JUNIOR_AT..][..8].copy_from_slice(&junior.to_le_bytes());
    d[Tranches::SENIOR_AT..][..8].copy_from_slice(&senior.to_le_bytes());
    d
}

/// A mint of the token program, of six decimals.
fn mint_bytes() -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[44] = 6;
    d[45] = 1;
    d
}

/// What the vault holds of the asset: less than its value.
const HELD: u64 = 5_000_000_000;

fn chain_of(said: &Said) -> Chain {
    let asset = Side {
        mint: ASSET,
        token_program: TOKEN_PROGRAM,
        native: false,
    };
    let kept = Kept::of(&VAULT, &asset).unwrap();
    let mut held = vec![0u8; 165];
    held[..32].copy_from_slice(ASSET.as_ref());
    held[32..64].copy_from_slice(VAULT.as_ref());
    held[64..72].copy_from_slice(&HELD.to_le_bytes());
    held[108] = 1;
    let chain = Chain::default()
        .with(VAULT, PROGRAM, vault_bytes(said))
        .with(SHARE, TOKEN_PROGRAM, mint_bytes())
        .with(ASSET, TOKEN_PROGRAM, mint_bytes())
        .with(kept.vault_asset, TOKEN_PROGRAM, held);
    match said.tranches {
        Some(tranches) => chain.with(kept.tranches, PROGRAM, tranches_bytes(tranches)),
        None => chain,
    }
}

fn chain() -> Chain {
    chain_of(&PLAIN)
}

fn opened(chain: &Chain) -> Arc<dyn Pool> {
    MODULE.open(&Candidate::account(VAULT), chain).unwrap()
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
    for (input, output) in [(SHARE, ASSET), (ASSET, SHARE)] {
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
    for input in [SHARE, ASSET] {
        check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
    }
    check::worked_out(&*pool, &ladder, &chain, &CLOCK).unwrap();
}

/// What a vault of `said` pays for `amount` of `input`, or why not.
fn paid(said: &Said, input: Address, amount: u64) -> Result<u64, Refusal> {
    let chain = chain_of(said);
    opened(&chain)
        .quote(&query(&chain, input, amount, Mode::ExactIn))
        .map(|quoted| quoted.amount)
}

/// The tranches' value is no part of a share's, and the asset is worth its
/// price.
#[test]
fn a_share_is_worth_the_vault_less_its_tranches() {
    const AMOUNT: u64 = 1_000_000;
    assert_eq!(paid(&PLAIN, ASSET, AMOUNT), Ok(833_333));
    assert_eq!(paid(&PLAIN, SHARE, AMOUNT), Ok(1_199_400));
    let tranched = Said {
        tranches: Some((1_500_000_000, 500_000_000)),
        ..PLAIN
    };
    assert_eq!(paid(&tranched, ASSET, AMOUNT), Ok(1_000_000));
    assert_eq!(paid(&tranched, SHARE, AMOUNT), Ok(999_500));
    let cheap = Said {
        price: 500_000,
        ..tranched
    };
    assert_eq!(paid(&cheap, ASSET, AMOUNT), Ok(500_000));
    assert_eq!(paid(&cheap, SHARE, AMOUNT), Ok(1_999_000));
}

/// What the program cannot do or does not do now: zero, an exact output,
/// another mint, more than the vault holds; a halted vault, an old price,
/// a full window, a full vault, tranches worth more than the vault.
#[test]
fn each_refusal_says_why() {
    let chain = chain();
    let pool = opened(&chain);
    assert!(matches!(
        paid(&PLAIN, SHARE, 0),
        Err(Refusal::Degenerate(_))
    ));
    assert_eq!(paid(&PLAIN, key(99), 1_000), Err(Refusal::NotThePool));
    assert_eq!(paid(&PLAIN, SHARE, HELD), Err(Refusal::NoDepth));
    // An atom that mints no share; a fee that is no whole share.
    assert_eq!(paid(&PLAIN, ASSET, 1), Err(Refusal::NoDepth));
    assert_eq!(paid(&PLAIN, SHARE, 1_999), Err(Refusal::NoDepth));
    assert!(matches!(
        pool.quote(&query(&chain, SHARE, 1_000, Mode::ExactOut)),
        Err(Refusal::Unsupported(_))
    ));
    let req = request(SHARE, ASSET, 1_000, 900, Mode::ExactOut);
    assert!(matches!(
        pool.leg(&req, &chain, &CLOCK),
        Err(Decline::ExactOutShape(_))
    ));

    let inactive = |said: Said, input| {
        assert!(matches!(
            paid(&said, input, 1_000_000),
            Err(Refusal::Inactive(_))
        ));
    };
    for input in [SHARE, ASSET] {
        inactive(
            Said {
                halted: true,
                ..PLAIN
            },
            input,
        );
        inactive(Said { price: 0, ..PLAIN }, input);
        let day_old = |more: i64| Said {
            priced_at: CLOCK.unix_timestamp - 86_400 + more,
            ..PLAIN
        };
        inactive(day_old(0), input);
        assert!(paid(&day_old(1), input, 1_000_000).is_ok());
        let tranches = Some((12_000_000_000, 1));
        inactive(Said { tranches, ..PLAIN }, input);
    }
    // The window counts what leaves in the program's dollars.
    let window = |most| Said {
        limit: (500_000, most),
        ..PLAIN
    };
    inactive(window(500_000 + 1_199_399), SHARE);
    assert!(paid(&window(500_000 + 1_199_400), SHARE, 1_000_000).is_ok());
    let full = |more| Said {
        most_value: PLAIN.value + more,
        ..PLAIN
    };
    assert_eq!(
        paid(&full(999_999), ASSET, 1_000_000),
        Err(Refusal::NoDepth)
    );
    assert!(paid(&full(1_000_000), ASSET, 1_000_000).is_ok());

    let halted = Said {
        halted: true,
        ..PLAIN
    };
    let trading = |said| MODULE.trading(Role::Pool, &vault_bytes(said));
    assert_eq!(
        [trading(&PLAIN), trading(&halted)],
        [Some(true), Some(false)]
    );
    assert!(MODULE
        .open(&Candidate::account(VAULT), &Chain::default())
        .is_err());
}
