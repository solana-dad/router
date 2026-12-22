//! The module, from the outside: a registry's view of it and a vault
//! written by hand, held to the contract's checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_voltr::program::{account, PROGRAM, PROTOCOL};
use dad_venue_voltr::MODULE;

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

const VAULT: Address = key(1);
/// The asset deposited, the share issued for it, and the vault's account of
/// the asset.
const ASSET: Address = key(2);
const SHARE: Address = key(3);
const IDLE: Address = key(4);

/// The vault of the tests: 2e12 atoms of the asset, a quarter of them
/// idle, for 1e15 shares.
const TOTAL: u64 = 2_000_000_000_000;
const SUPPLY: u64 = 1_000_000_000_000_000;

/// The vault, with `fields` written over it.
fn vault_bytes(fields: &[(usize, &[u8])]) -> Vec<u8> {
    let mut d = vec![0u8; 928];
    let now = 1_700_000_000u64.to_le_bytes();
    let own: [(usize, &[u8]); 9] = [
        (0, &account::VAULT),
        (104, ASSET.as_ref()),
        (136, IDLE.as_ref()),
        (168, &TOTAL.to_le_bytes()),
        (272, SHARE.as_ref()),
        (432, &(2 * TOTAL).to_le_bytes()),
        (520, &[20, 0, 10, 0]),
        (568, &now),
        (616, &1_000u64.to_le_bytes()),
    ];
    for (at, field) in own.iter().chain(fields) {
        d[*at..at + field.len()].copy_from_slice(field);
    }
    d
}

fn protocol_bytes(state: u16) -> Vec<u8> {
    let mut d = vec![0u8; 110];
    d[..8].copy_from_slice(&account::PROTOCOL);
    d[40..42].copy_from_slice(&state.to_le_bytes());
    d
}

fn mint_bytes(supply: u64) -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[36..44].copy_from_slice(&supply.to_le_bytes());
    d[44] = 6;
    d[45] = 1;
    d
}

fn idle_bytes() -> Vec<u8> {
    let mut d = vec![0u8; 165];
    d[..32].copy_from_slice(ASSET.as_ref());
    d[64..72].copy_from_slice(&(TOTAL / 4).to_le_bytes());
    d[108] = 1;
    d
}

fn chain() -> Chain {
    Chain::default()
        .with(VAULT, PROGRAM, 1, vault_bytes(&[]))
        .with(PROTOCOL, PROGRAM, 1, protocol_bytes(8_191))
        .with(ASSET, TOKEN_PROGRAM, 1, mint_bytes(9 * TOTAL))
        .with(SHARE, TOKEN_PROGRAM, 1, mint_bytes(SUPPLY))
        .with(IDLE, TOKEN_PROGRAM, 1, idle_bytes())
}

/// What the account says before the vault is opened, held to the vault
/// opened from it, and the descriptor's facts held to the legs it builds.
#[test]
fn the_descriptor_and_the_bytes_hold() {
    const AMOUNT: u64 = 100_000_000;
    let chain = chain();
    let pool = opened(&chain);
    for (input, output) in [(ASSET, SHARE), (SHARE, ASSET)] {
        let quoted = pool
            .quote(&query(&chain, input, AMOUNT, Mode::ExactIn))
            .unwrap();
        let req = request(input, output, AMOUNT, quoted.amount, Mode::ExactIn);
        check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
    }
    check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
}

/// No quote beats the spot answer, over a ladder of amounts, both ways;
/// and a vault worked out answers as one that reads.
#[test]
fn the_spot_answer_and_the_worked_out_vault_hold() {
    let chain = chain();
    let pool = opened(&chain);
    let ladder = [1, 499, 1_000, 100_000_007, 499_999_999_999, u64::MAX];
    for input in [ASSET, SHARE] {
        check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
    }
    check::worked_out(&*pool, &ladder, &chain, &CLOCK).unwrap();
}

/// A deposit is given shares less 0.1 %, which stays in the vault, and a
/// withdrawal is paid less 0.2 %; what the program cannot do is refused or
/// declined.
#[test]
fn a_swap_is_at_the_rate_or_says_why() {
    let chain = chain();
    let pool = opened(&chain);
    let ask = |input, amount, mode| {
        pool.quote(&query(&chain, input, amount, mode))
            .map(|quoted| quoted.amount)
    };
    assert_eq!(ask(ASSET, 1_000_000, Mode::ExactIn), Ok(499_499_999));
    assert_eq!(ask(SHARE, 500_000_000, Mode::ExactIn), Ok(997_999));
    for (input, amount) in [
        (SHARE, 1),
        (SHARE, SUPPLY / 2),
        (SHARE, SUPPLY + 1),
        (ASSET, TOTAL + 1),
    ] {
        assert_eq!(ask(input, amount, Mode::ExactIn), Err(Refusal::NoDepth));
    }
    assert!(ask(ASSET, TOTAL, Mode::ExactIn).is_ok());
    assert_eq!(ask(key(99), 1, Mode::ExactIn), Err(Refusal::NotThePool));
    let pinned = ask(ASSET, 1_000, Mode::ExactOut);
    assert!(matches!(pinned, Err(Refusal::Unsupported(_))));
    let zero = ask(ASSET, 0, Mode::ExactIn);
    assert!(matches!(zero, Err(Refusal::Degenerate(_))));

    let leg = |req: LegReq| pool.leg(&req, &chain, &CLOCK);
    let deposit = |mode| request(ASSET, SHARE, 1_000, 1, mode);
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
    let stranger = request(key(99), SHARE, 1_000, 1, Mode::ExactIn);
    assert!(matches!(leg(stranger), Err(Decline::Layout(_))));
}

/// Deposits or withdrawals stopped by the vault or by the program, a vault
/// that opens later and one whose withdrawals wait say so, each on its own
/// way alone.
#[test]
fn what_stops_one_way_leaves_the_other() {
    let ask = |chain: &Chain, input| {
        opened(chain)
            .quote(&query(chain, input, 1_000_000, Mode::ExactIn))
            .map(|quoted| quoted.amount)
    };
    let with = |at, field: &[u8]| chain().with(VAULT, PROGRAM, 1, vault_bytes(&[(at, field)]));
    let state = |state| chain().with(PROTOCOL, PROGRAM, 1, protocol_bytes(state));
    let later = 1_700_000_001u64.to_le_bytes();
    for chain in [with(464, &[1]), with(440, &later), state(8_189)] {
        assert!(matches!(ask(&chain, ASSET), Err(Refusal::Inactive(_))));
        assert!(ask(&chain, SHARE).is_ok());
    }
    for chain in [with(464, &[2]), state(8_187)] {
        assert!(matches!(ask(&chain, SHARE), Err(Refusal::Inactive(_))));
        assert!(ask(&chain, ASSET).is_ok());
    }
    let waits = with(456, &later);
    assert!(matches!(ask(&waits, SHARE), Err(Refusal::Unsupported(_))));
    assert!(ask(&waits, ASSET).is_ok());

    let trading = |at, field: &[u8]| MODULE.trading(Role::Pool, &vault_bytes(&[(at, field)]));
    for (stopped, trades) in [([0], true), ([1], true), ([3], false)] {
        assert_eq!(trading(464, &stopped), Some(trades), "{stopped:?}");
    }
    let one_mint = with(272, ASSET.as_ref());
    let open = |chain: &Chain| MODULE.open(&Candidate::account(VAULT), chain).map(|_| ());
    assert!(matches!(open(&one_mint), Err(Refusal::Degenerate(_))));
    assert!(open(&Chain::default()).is_err());
    assert_eq!(trading(272, ASSET.as_ref()), None);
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
