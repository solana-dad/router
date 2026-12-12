//! The module, from the outside: a registry's view of it, and pools
//! written by hand, account by account, so that each test has the state
//! it asks about.
//!
//! What a swap pays is held to the venue's own program in the conformance
//! bench, on pools recorded from the chain. The questions here are the
//! module's own: what it opens and what it refuses, in which order, which
//! accounts it reads, which instruction it builds for whom, and that it
//! derives nothing but a wallet's token accounts.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::pda;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, Image, Inverse, Kind,
    LegReq, Mode, PinsOutput, Pool, Query, Quoted, Refusal, Registry, Role, SignerBound, Venue,
    VenueId, Walk,
};
use dad_venue_raydium_cpmm::price::{self, Rates};
use dad_venue_raydium_cpmm::program::{self, AUTHORITY, PROGRAM};
use dad_venue_raydium_cpmm::{trade, CpmmPool, Reserves, MODULE};

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);
const PAYER: Address = key(52);

const POOL: Address = key(1);
const CONFIG: Address = key(2);
const MINT_0: Address = key(10);
const MINT_1: Address = key(11);
const VAULT_0: Address = key(20);
const VAULT_1: Address = key(21);
const OBSERVATION: Address = key(30);

/// The clock every test asks at, unless it says otherwise.
const CLOCK: Clock = Clock {
    slot: 470_000_000,
    unix_timestamp: 1_794_900_000,
    epoch: 1_089,
};

/// What a caller holds: accounts, and addresses known to hold none. Every
/// address it is asked for is written down.
#[derive(Default, Clone)]
struct Chain {
    held: HashMap<Address, Account>,
    absent: Vec<Address>,
    asked: RefCell<Vec<Address>>,
}

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        self.asked.borrow_mut().push(*key);
        if self.absent.contains(key) {
            return Held::Absent;
        }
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

    fn without(mut self, key: &Address) -> Chain {
        self.held.remove(key);
        self
    }

    fn knowing_absent(mut self, key: Address) -> Chain {
        self.held.remove(&key);
        self.absent.push(key);
        self
    }

    /// The same account with `bytes` written at `at`.
    fn patched(mut self, key: &Address, at: usize, bytes: &[u8]) -> Chain {
        let account = self.held.get_mut(key).unwrap();
        let mut data = account.data.to_vec();
        data[at..at + bytes.len()].copy_from_slice(bytes);
        account.data = Arc::from(data);
        self
    }

    /// The same account cut or grown to `len` bytes.
    fn resized(mut self, key: &Address, len: usize) -> Chain {
        let account = self.held.get_mut(key).unwrap();
        let mut data = account.data.to_vec();
        data.resize(len, 0);
        account.data = Arc::from(data);
        self
    }

    /// The same account under another owner.
    fn owned_by(mut self, key: &Address, owner: Address) -> Chain {
        self.held.get_mut(key).unwrap().owner = owner;
        self
    }

    /// The addresses asked for since the last call, in order.
    fn asked(&self) -> Vec<Address> {
        std::mem::take(&mut *self.asked.borrow_mut())
    }
}

// Where a pool's account keeps what the tests write (the program's
// layout, spelled here and not taken from the code under test).
const AT_CONFIG: usize = 8;
const AT_VAULT_0: usize = 72;
const AT_VAULT_1: usize = 104;
const AT_MINT_0: usize = 168;
const AT_MINT_1: usize = 200;
const AT_PROGRAM_0: usize = 232;
const AT_PROGRAM_1: usize = 264;
const AT_OBSERVATION: usize = 296;
const AT_BUMP: usize = 328;
const AT_STATUS: usize = 329;
const AT_PROTOCOL_0: usize = 341;
const AT_PROTOCOL_1: usize = 349;
const AT_FUND_0: usize = 357;
const AT_FUND_1: usize = 365;
const AT_OPEN_TIME: usize = 373;
const AT_CREATOR_SIDE: usize = 389;
const AT_CREATOR_ON: usize = 390;
const AT_CREATOR_0: usize = 397;
const AT_CREATOR_1: usize = 405;

/// A pool's account: the two mints under the token program, swaps on,
/// open since long, no creator's fee, nothing owed.
fn pool_account() -> Vec<u8> {
    let mut d = vec![0u8; 637];
    d[..8].copy_from_slice(&[247, 237, 227, 245, 215, 195, 222, 70]);
    for (at, key) in [
        (AT_CONFIG, CONFIG),
        (AT_VAULT_0, VAULT_0),
        (AT_VAULT_1, VAULT_1),
        (AT_MINT_0, MINT_0),
        (AT_MINT_1, MINT_1),
        (AT_PROGRAM_0, TOKEN_PROGRAM),
        (AT_PROGRAM_1, TOKEN_PROGRAM),
        (AT_OBSERVATION, OBSERVATION),
    ] {
        d[at..at + 32].copy_from_slice(key.as_ref());
    }
    d[AT_BUMP] = 253;
    d[AT_OPEN_TIME..AT_OPEN_TIME + 8].copy_from_slice(&1_700_000_000u64.to_le_bytes());
    d
}

/// A config's account at these rates, per million.
fn config_account(trade: u64, protocol: u64, fund: u64, creator: u64) -> Vec<u8> {
    let mut d = vec![0u8; 236];
    d[..8].copy_from_slice(&[218, 244, 33, 104, 203, 203, 43, 111]);
    d[12..20].copy_from_slice(&trade.to_le_bytes());
    d[20..28].copy_from_slice(&protocol.to_le_bytes());
    d[28..36].copy_from_slice(&fund.to_le_bytes());
    d[108..116].copy_from_slice(&creator.to_le_bytes());
    d
}

/// A token account of 165 bytes: its mint, its owner, its balance,
/// initialized.
fn token_account(mint: Address, owner: Address, amount: u64) -> Vec<u8> {
    let mut d = vec![0u8; 165];
    d[..32].copy_from_slice(mint.as_ref());
    d[32..64].copy_from_slice(owner.as_ref());
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[108] = 1;
    d
}

/// A Token-2022 mint with these extensions, each a type and its value.
fn mint_2022(extensions: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut d = vec![0u8; 166];
    d[44] = 6;
    d[45] = 1;
    d[165] = 1;
    for (kind, value) in extensions {
        d.extend_from_slice(&kind.to_le_bytes());
        d.extend_from_slice(&(value.len() as u16).to_le_bytes());
        d.extend_from_slice(value);
    }
    d
}

/// The value of `TransferFeeConfig` with these two schedules: the epoch
/// each is from, its maximum and its rate in basis points.
fn transfer_fee(older: (u64, u64, u16), newer: (u64, u64, u16)) -> (u16, Vec<u8>) {
    let mut v = vec![0u8; 72];
    for (epoch, maximum_fee, bps) in [older, newer] {
        v.extend_from_slice(&epoch.to_le_bytes());
        v.extend_from_slice(&maximum_fee.to_le_bytes());
        v.extend_from_slice(&bps.to_le_bytes());
    }
    (1, v)
}

fn pausable(paused: bool) -> (u16, Vec<u8>) {
    let mut v = vec![0u8; 33];
    v[32] = u8::from(paused);
    (26, v)
}

fn hook(program: [u8; 32]) -> (u16, Vec<u8>) {
    let mut v = vec![0u8; 64];
    v[32..].copy_from_slice(&program);
    (14, v)
}

/// The reserves of the pool every test starts from: a billion of token 0
/// and four billion of token 1.
const RESERVE_0: u64 = 1_000_000_000;
const RESERVE_1: u64 = 4_000_000_000;

/// The pool every test starts from: two mints under the token program, a
/// config of 2,500 per million with a creator's rate of 10,000 that the
/// pool does not take, and nothing owed.
fn world() -> Chain {
    Chain::default()
        .with(POOL, PROGRAM, pool_account())
        .with(
            CONFIG,
            PROGRAM,
            config_account(2_500, 120_000, 40_000, 10_000),
        )
        .with(
            VAULT_0,
            TOKEN_PROGRAM,
            token_account(MINT_0, AUTHORITY, RESERVE_0),
        )
        .with(
            VAULT_1,
            TOKEN_PROGRAM,
            token_account(MINT_1, AUTHORITY, RESERVE_1),
        )
}

/// [`world`] with the mint of side `one` (token 1, or token 0) under
/// Token-2022 with these extensions: the pool names the program, the mint
/// is held, and the vault is the program's.
fn with_2022(chain: Chain, one: bool, extensions: &[(u16, Vec<u8>)]) -> Chain {
    let (mint, vault, at, reserve) = if one {
        (MINT_1, VAULT_1, AT_PROGRAM_1, RESERVE_1)
    } else {
        (MINT_0, VAULT_0, AT_PROGRAM_0, RESERVE_0)
    };
    chain
        .patched(&POOL, at, TOKEN_2022_PROGRAM.as_ref())
        .with(mint, TOKEN_2022_PROGRAM, mint_2022(extensions))
        .with(
            vault,
            TOKEN_2022_PROGRAM,
            token_account(mint, AUTHORITY, reserve),
        )
}

/// [`world`] with the pool taking its creator's fee in the token `side`
/// names: 0 for whichever goes in, 1 for token 0, 2 for token 1.
fn with_creator(chain: Chain, side: u8) -> Chain {
    chain
        .patched(&POOL, AT_CREATOR_SIDE, &[side])
        .patched(&POOL, AT_CREATOR_ON, &[1])
}

fn open(chain: &Chain) -> Arc<dyn Pool> {
    let opened = MODULE
        .open(&Candidate::account(POOL), chain)
        .unwrap_or_else(|r| panic!("{r}"));
    chain.asked();
    opened
}

fn refused(chain: &Chain) -> Refusal {
    MODULE
        .open(&Candidate::account(POOL), chain)
        .err()
        .expect("the pool opened")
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

fn ask(
    pool: &dyn Pool,
    chain: &Chain,
    input: Address,
    amount: u64,
    mode: Mode,
) -> Result<Quoted, Refusal> {
    pool.quote(&query(chain, &CLOCK, input, amount, mode))
}

fn request(input: Address, amount_in: u64, amount_out: u64) -> LegReq {
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        input,
        output: if input == MINT_0 { MINT_1 } else { MINT_0 },
        amount_in,
        amount_out,
        slippage_bps: 100,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    }
}

/// The rates of [`world`]'s config, with the creator's fee as given.
fn rates(creator: u64, creator_on_input: bool) -> Rates {
    Rates {
        trade: 2_500,
        creator,
        creator_on_input,
        protocol: 120_000,
        fund: 40_000,
    }
}

// --- the module in a registry ---------------------------------------------------

#[test]
fn the_module_registers_and_is_found_by_what_it_declares() {
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    for spelling in [
        "RaydiumCpmm",
        "raydium cpmm",
        "Raydium-CPMM",
        "cpmm",
        "Raydium CP-Swap",
        "cpswap",
    ] {
        assert!(registry.by_name(spelling).is_some(), "{spelling}");
    }
    assert!(registry.by_name("raydium").is_none());
    assert!(registry.by_program(&PROGRAM).is_some());
    let chain = world();
    let role = |owner: &Address, data: &[u8]| registry.roles(owner, data).next().map(|(_, r)| r);
    let pool = &chain.held[&POOL].data;
    let config = &chain.held[&CONFIG].data;
    assert_eq!(role(&PROGRAM, pool), Some(Role::Pool));
    assert_eq!(role(&PROGRAM, config), Some(Role::Config));
    // The same bytes under another program are another program's: two
    // other programs call their pools by the same eight bytes.
    assert_eq!(role(&TOKEN_PROGRAM, pool), None);
    assert_eq!(role(&TOKEN_PROGRAM, config), None);
    assert_eq!(role(&PROGRAM, &pool[..7]), None);
    assert_eq!(role(&PROGRAM, &[]), None);
    let vault = &chain.held[&VAULT_0].data;
    assert_eq!(role(&TOKEN_PROGRAM, vault), None);
    assert_eq!(role(&PROGRAM, vault), None);
    // The module derives no pool from a mint: a pool's address is of its
    // config and both its mints. A coin's successors are the pools a
    // launch curve's migration makes of it, under each of the configs
    // the recorded platforms name, quoted in wrapped SOL, then in USDC,
    // found from that mint; a quote is not paired with itself.
    assert!(MODULE.derive(&MINT_0).is_empty());
    let made: Vec<Candidate> = program::DERIVED_QUOTES
        .iter()
        .flat_map(|quote| {
            program::MIGRATION_CONFIGS.iter().map(move |config| {
                Candidate::of_mint(program::pool(config, &MINT_0, quote).unwrap(), MINT_0)
            })
        })
        .collect();
    assert_eq!(made.len(), 6);
    assert_eq!(MODULE.successors(&MINT_0), made);
    let sol = program::DERIVED_QUOTES[0];
    assert_eq!(sol, dad_token::address::WRAPPED_SOL_MINT);
    assert!(MODULE.derive(&sol).is_empty());
    let of_sol = MODULE.successors(&sol);
    assert_eq!(of_sol.len(), 3);
    assert!(of_sol.iter().all(|c| c.mint == Some(sol)));
    // Found from a mint, the pool opens for one of its two only.
    assert_eq!(
        MODULE
            .open(&Candidate::of_mint(POOL, MINT_0), &chain)
            .map(|p| p.key()),
        Ok(POOL)
    );
    assert_eq!(
        MODULE.open(&Candidate::of_mint(POOL, sol), &chain).err(),
        Some(Refusal::Degenerate(
            "the pool is not of the mint it was found from"
        ))
    );
    assert_eq!(MODULE.pool_of(Role::Config, config), None);
}

/// **What the module says of its venue**, spelled out: a registry, a
/// search and an assembler read these and nothing else.
#[test]
fn what_the_module_says_of_its_venue() {
    let info = MODULE.info();
    assert_eq!(info.id, VenueId(3));
    assert_eq!((info.name, info.label), ("RaydiumCpmm", "Raydium CPMM"));
    assert_eq!(info.program, PROGRAM);
    assert_eq!(info.image, Image::Upgradeable(793_869));
    assert!(info.also_loads.is_empty());
    assert_eq!(info.kind, Kind::Vaults);
    assert_eq!(info.inverse, Inverse::Closed);
    assert_eq!(
        info.pins_output,
        PinsOutput {
            buy: true,
            sell: true
        }
    );
    assert_eq!(info.signer_bound_output, SignerBound::NEITHER);
    assert_eq!(info.proved.len(), 1);
    assert_eq!(info.proved[0].program, PROGRAM);
    assert_eq!(info.proved[0].deployed_slot, 463_522_946);
    // The row: the swap with its input pinned has a real minimum at its
    // second amount; the one with its output pinned has no rule.
    let row = MODULE.row();
    assert_eq!(row.rules.len(), 1);
    let rule = row.rules[0];
    assert_eq!(rule.disc_len, 8);
    assert_eq!(rule.disc, program::instruction::SWAP_BASE_INPUT);
    assert_eq!((rule.data_len, rule.min_off), (24, 16));
    let encoded = row.of(info).unwrap();
    assert_eq!(encoded.program_id, PROGRAM.to_bytes());
    assert_eq!(encoded.venue_id, 3);
    assert_eq!(encoded.n_rules, 1);
    // Neither side is native: SOL is traded wrapped.
    let pair = open(&world()).pair();
    assert!(!pair.base.native && !pair.quote.native);
    assert_eq!((pair.base.mint, pair.quote.mint), (MINT_0, MINT_1));
    assert_eq!(pair.base.token_program, TOKEN_PROGRAM);
    for input in [MINT_0, MINT_1] {
        assert!(info.pins(&pair, &input));
        assert!(info.quotes_exact_out(&pair, &input));
        assert!(info.pays_another_wallet(&pair, &input));
    }
}

// --- opening ---------------------------------------------------------------------

/// **A pool is opened only from what reads as one**: an account of the
/// program, with a pool's first bytes and at least a pool's length, whose
/// creator's side, creator's flag and bump are the program's, with two
/// mints under token programs and fees owed that are amounts.
#[test]
fn a_pool_is_opened_only_from_what_reads_as_one() {
    let chain = world();
    let pool = open(&chain);
    assert_eq!(pool.key(), POOL);
    assert_eq!(pool.info().name, "RaydiumCpmm");
    // Not held, not on chain, another program's.
    assert_eq!(
        refused(&chain.clone().without(&POOL)),
        Refusal::NotHeld(POOL)
    );
    assert_eq!(
        refused(&chain.clone().knowing_absent(POOL)),
        Refusal::Absent(POOL)
    );
    for owner in [TOKEN_PROGRAM, SYSTEM_PROGRAM, key(9)] {
        assert_eq!(
            refused(&chain.clone().owned_by(&POOL, owner)).label(),
            "degenerate",
            "{owner}"
        );
    }
    let not_a_pool = Refusal::Degenerate("the account is not a pool");
    // A byte short; another account of the program; a byte of the
    // discriminator.
    assert_eq!(refused(&chain.clone().resized(&POOL, 636)), not_a_pool);
    assert_eq!(refused(&chain.clone().resized(&POOL, 0)), not_a_pool);
    let config = chain.held[&CONFIG].data.to_vec();
    assert_eq!(
        refused(&chain.clone().with(POOL, PROGRAM, config)),
        not_a_pool
    );
    assert_eq!(refused(&chain.clone().patched(&POOL, 7, &[71])), not_a_pool);
    // Longer, the program reads the same pool, and so does the module.
    let longer = chain.clone().resized(&POOL, 700);
    assert_eq!(
        ask(&*open(&longer), &longer, MINT_0, 1_000_000, Mode::ExactIn),
        ask(&*pool, &chain, MINT_0, 1_000_000, Mode::ExactIn)
    );

    // The creator's side: three the program has, and no other.
    for side in 0..=2u8 {
        open(&chain.clone().patched(&POOL, AT_CREATOR_SIDE, &[side]));
    }
    for side in [3u8, 4, 255] {
        assert_eq!(
            refused(&chain.clone().patched(&POOL, AT_CREATOR_SIDE, &[side])),
            Refusal::Unsupported("a side of the creator's fee this module does not know"),
            "{side}"
        );
    }
    // The creator's flag: on, off, and nothing else.
    open(&chain.clone().patched(&POOL, AT_CREATOR_ON, &[1]));
    for flag in [2u8, 128, 255] {
        assert_eq!(
            refused(&chain.clone().patched(&POOL, AT_CREATOR_ON, &[flag])),
            Refusal::Degenerate("the pool's creator fee is neither on nor off"),
            "{flag}"
        );
    }
    // The bump the vaults' authority is the address of, and no other.
    for bump in [0u8, 252, 254, 255] {
        assert_eq!(
            refused(&chain.clone().patched(&POOL, AT_BUMP, &[bump])),
            Refusal::Degenerate("the pool's bump is not its vaults' authority's"),
            "{bump}"
        );
    }
    assert_eq!(
        refused(&chain.clone().patched(&POOL, AT_MINT_1, MINT_0.as_ref())),
        Refusal::Degenerate("the pool's two mints are one")
    );
    // What the pool owes is three fees of each token: a sum past an
    // amount is none.
    for (first, second) in [
        (AT_PROTOCOL_0, AT_FUND_0),
        (AT_FUND_0, AT_CREATOR_0),
        (AT_PROTOCOL_1, AT_CREATOR_1),
        (AT_FUND_1, AT_PROTOCOL_1),
    ] {
        let past = chain
            .clone()
            .patched(&POOL, first, &u64::MAX.to_le_bytes())
            .patched(&POOL, second, &1u64.to_le_bytes());
        assert_eq!(
            refused(&past),
            Refusal::Degenerate("the fees the pool owes are past an amount"),
            "{first}, {second}"
        );
        // The most an amount can be is one: the vault does not hold it,
        // which a quote says.
        open(&chain.clone().patched(&POOL, first, &u64::MAX.to_le_bytes()));
    }
    // A token program that is neither.
    for at in [AT_PROGRAM_0, AT_PROGRAM_1] {
        for other in [PROGRAM, SYSTEM_PROGRAM, key(9)] {
            assert_eq!(
                refused(&chain.clone().patched(&POOL, at, other.as_ref())),
                Refusal::Degenerate("a token program of the pool is not a token program"),
                "{at}"
            );
        }
    }
}

/// **A mint under Token-2022 is read when the pool is opened**, and one
/// under the token program is not: a pool with a mint the caller does not
/// hold, or that is not there, or that is not that program's mint, is not
/// opened.
#[test]
fn a_mint_under_token_2022_is_read_when_the_pool_is_opened() {
    let plain = world();
    MODULE.open(&Candidate::account(POOL), &plain).unwrap();
    assert_eq!(plain.asked(), [POOL], "no mint is read");
    for one in [false, true] {
        let mint = if one { MINT_1 } else { MINT_0 };
        let chain = with_2022(world(), one, &[]);
        MODULE.open(&Candidate::account(POOL), &chain).unwrap();
        assert_eq!(chain.asked(), [POOL, mint], "{one}");
        assert_eq!(
            refused(&chain.clone().without(&mint)),
            Refusal::NotHeld(mint)
        );
        assert_eq!(
            refused(&chain.clone().knowing_absent(mint)),
            Refusal::Absent(mint)
        );
        // The token program's, or anybody else's: not the mint the pool
        // names the program of.
        for owner in [TOKEN_PROGRAM, PROGRAM] {
            assert_eq!(
                refused(&chain.clone().owned_by(&mint, owner)).label(),
                "degenerate"
            );
        }
        // Bytes that are no mint: a token account, an extension cut
        // short.
        let account = token_account(mint, AUTHORITY, 5);
        assert_eq!(
            refused(&chain.clone().with(mint, TOKEN_2022_PROGRAM, account)).label(),
            "degenerate"
        );
        let mut cut = mint_2022(&[pausable(false)]);
        cut.truncate(cut.len() - 1);
        assert_eq!(
            refused(&chain.clone().with(mint, TOKEN_2022_PROGRAM, cut)).label(),
            "degenerate"
        );
        let pool = open(&chain);
        let side = pool.pair().side(&mint).unwrap();
        assert_eq!(side.token_program, TOKEN_2022_PROGRAM);
        assert_eq!(
            pool.pair().other(&mint).unwrap().token_program,
            TOKEN_PROGRAM
        );
    }
}

// --- a quote ---------------------------------------------------------------------

/// **A quote is refused for what is wrong first**: an amount of zero
/// before anything, then a mint that is not the pool's, a pool that does
/// not swap or not yet, the config, the vaults in the pool's order, the
/// mints the input's first, and last what the amount is.
#[test]
fn a_quote_is_refused_for_what_is_wrong_first() {
    let chain = world();
    let pool = open(&chain);
    let both = [Mode::ExactIn, Mode::ExactOut];
    // Zero, whatever else is wrong and whichever the mode.
    let nothing = Chain::default();
    for mode in both {
        for input in [MINT_0, MINT_1, key(9)] {
            assert_eq!(
                ask(&*pool, &nothing, input, 0, mode),
                Err(Refusal::Degenerate("zero amount"))
            );
            assert!(nothing.asked().is_empty());
        }
        assert_eq!(
            ask(&*pool, &nothing, key(9), 1_000, mode),
            Err(Refusal::NotThePool)
        );
        assert!(nothing.asked().is_empty(), "nothing is read for a stranger");
    }

    // The status: the bit of swaps, alone and among the others.
    for (status, swaps) in [
        (0u8, true),
        (1, true),
        (2, true),
        (3, true),
        (4, false),
        (5, false),
        (6, false),
        (7, false),
        (8, true),
        (0xf8, true),
        (0xfb, true),
        (0xfc, false),
        (0xff, false),
    ] {
        let written = chain.clone().patched(&POOL, AT_STATUS, &[status]);
        let pool = open(&written);
        for mode in both {
            let quoted = ask(&*pool, &nothing, MINT_0, 1_000_000, mode);
            assert_eq!(
                quoted,
                Err(if swaps {
                    Refusal::NotHeld(CONFIG)
                } else {
                    Refusal::Inactive("the pool's swaps are disabled")
                }),
                "status {status}"
            );
        }
    }
    // The time the pool opens at, to the second; unsigned, as the program
    // compares it.
    let at = |unix_timestamp: i64| Clock {
        unix_timestamp,
        ..CLOCK
    };
    let not_yet = Err(Refusal::Inactive("the pool is not open yet"));
    for (opens, now, open_now) in [
        (CLOCK.unix_timestamp as u64, CLOCK.unix_timestamp, true),
        (CLOCK.unix_timestamp as u64 + 1, CLOCK.unix_timestamp, false),
        (CLOCK.unix_timestamp as u64 - 1, CLOCK.unix_timestamp, true),
        (0, CLOCK.unix_timestamp, true),
        (0, 0, true),
        (1, 0, false),
        (u64::MAX, CLOCK.unix_timestamp, false),
        (1 << 63, i64::MAX, false),
        ((1 << 63) - 1, i64::MAX, true),
        // A clock before 1970 is read unsigned: past every time.
        (u64::MAX, -1, true),
        (u64::MAX - 1, -2, true),
        (u64::MAX, -2, false),
        (1 << 63, i64::MIN, true),
        ((1 << 63) + 1, i64::MIN, false),
    ] {
        let written = chain
            .clone()
            .patched(&POOL, AT_OPEN_TIME, &opens.to_le_bytes());
        let pool = open(&written);
        let clock = at(now);
        for mode in both {
            let quoted = pool.quote(&query(&written, &clock, MINT_1, 1_000_000, mode));
            assert_eq!(quoted.is_ok(), open_now, "{opens} at {now}: {quoted:?}");
            if !open_now {
                assert_eq!(quoted, not_yet, "{opens} at {now}");
            }
        }
    }
    // A pool that does both is told its status first.
    let closed = chain.clone().patched(&POOL, AT_STATUS, &[4]).patched(
        &POOL,
        AT_OPEN_TIME,
        &u64::MAX.to_le_bytes(),
    );
    assert_eq!(
        ask(&*open(&closed), &closed, MINT_0, 1_000, Mode::ExactIn),
        Err(Refusal::Inactive("the pool's swaps are disabled"))
    );

    // The config: held, the program's, a config's bytes, and rates that
    // leave a swap.
    for mode in both {
        let ask = |chain: &Chain| ask(&*pool, chain, MINT_0, 1_000_000, mode);
        assert_eq!(
            ask(&chain.clone().without(&CONFIG)),
            Err(Refusal::NotHeld(CONFIG))
        );
        assert_eq!(
            ask(&chain.clone().knowing_absent(CONFIG)),
            Err(Refusal::Absent(CONFIG))
        );
        assert_eq!(
            ask(&chain.clone().owned_by(&CONFIG, TOKEN_PROGRAM)).map_err(|r| r.label()),
            Err("degenerate")
        );
        let unread = Err(Refusal::Degenerate("the pool's config does not read"));
        assert_eq!(ask(&chain.clone().resized(&CONFIG, 235)), unread);
        assert_eq!(ask(&chain.clone().patched(&CONFIG, 0, &[0])), unread);
        assert_eq!(ask(&chain.clone().patched(&CONFIG, 9, &[2])), unread);
        let pool_bytes = chain.held[&POOL].data.to_vec();
        assert_eq!(
            ask(&chain.clone().with(CONFIG, PROGRAM, pool_bytes)),
            unread
        );
        // A longer config reads the same; its other flag set too.
        assert_eq!(ask(&chain.clone().resized(&CONFIG, 300)), ask(&chain));
        assert_eq!(ask(&chain.clone().patched(&CONFIG, 9, &[1])), ask(&chain));
        assert!(ask(&chain).is_ok());
    }
    // The config before the vaults, the vaults in the pool's order, each
    // way.
    let neither = chain.clone().without(&VAULT_0).without(&VAULT_1);
    for input in [MINT_0, MINT_1] {
        for mode in both {
            assert_eq!(
                ask(
                    &*pool,
                    &neither.clone().without(&CONFIG),
                    input,
                    1_000,
                    mode
                ),
                Err(Refusal::NotHeld(CONFIG))
            );
            assert_eq!(
                ask(&*pool, &neither, input, 1_000, mode),
                Err(Refusal::NotHeld(VAULT_0))
            );
            assert_eq!(
                ask(&*pool, &chain.clone().without(&VAULT_1), input, 1_000, mode),
                Err(Refusal::NotHeld(VAULT_1))
            );
            assert_eq!(
                ask(
                    &*pool,
                    &chain.clone().knowing_absent(VAULT_1),
                    input,
                    1_000,
                    mode
                ),
                Err(Refusal::Absent(VAULT_1))
            );
        }
    }
}

/// **Rates that leave no swap have no quote**, whatever the amount: the
/// whole of the input or more, the whole of the output or more where the
/// creator's fee is taken there, and nothing at all where it is taken
/// from the input, on which the program divides by the sum of the two.
#[test]
fn rates_that_leave_no_swap_have_no_quote() {
    let no_swap = Refusal::Degenerate(
        "the config's fees are the whole of a swap or more, or nothing where the program divides \
         by them",
    );
    let with_rates = |chain: Chain, trade: u64, creator: u64| {
        chain.with(
            CONFIG,
            PROGRAM,
            config_account(trade, 120_000, 40_000, creator),
        )
    };
    // No creator's fee taken, its side either token's: the trade fee
    // alone, of the input.
    let plain = world();
    let pool = open(&plain);
    for (trade, creator, swaps) in [
        (2_500u64, 10_000u64, true),
        (999_999, 10_000, true),
        // The creator's rate is not taken: it can be anything.
        (2_500, u64::MAX, true),
        (1_000_000, 0, false),
        (1_000_001, 0, false),
        (u64::MAX, 0, false),
        (0, 10_000, false),
    ] {
        let chain = with_rates(plain.clone(), trade, creator);
        for input in [MINT_0, MINT_1] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                // Rates that leave a swap leave it its depth to answer
                // for: all but a millionth of a small input pays nothing.
                let quoted = ask(&*pool, &chain, input, 1_000_000, mode);
                assert!(
                    matches!(quoted, Ok(_) | Err(Refusal::NoDepth)) == swaps,
                    "{trade}, {creator}: {quoted:?}"
                );
                if !swaps {
                    assert_eq!(quoted, Err(no_swap.clone()), "{trade}, {creator}");
                }
            }
            let typed = CpmmPool::at(POOL, &chain).unwrap();
            assert_eq!(typed.rates(&input, &chain).is_ok(), swaps);
            assert_eq!(typed.fee_bps(&input, &chain, &CLOCK).is_ok(), swaps);
        }
    }
    // The creator's fee taken in token 0: on the input of a swap that
    // gives token 0, on the output of one that gives token 1.
    let taken = with_creator(world(), 1);
    let pool = open(&taken);
    for (trade, creator, token_0_in, token_1_in) in [
        (2_500u64, 10_000u64, true, true),
        // Together the whole of the input, or more; alone the whole of
        // the output.
        (500_000, 500_000, false, true),
        (500_000, 499_999, true, true),
        (2_500, 1_000_000, false, false),
        (2_500, 999_999, false, true),
        (0, 999_999, true, true),
        (1, u64::MAX, false, false),
        // No trade fee: nothing on the input of a swap that gives token
        // 1, which is a swap; with no creator's rate either, nothing on
        // the input of the other, which is none.
        (0, 0, false, true),
        (0, 1, true, true),
    ] {
        let chain = with_rates(taken.clone(), trade, creator);
        for (input, swaps) in [(MINT_0, token_0_in), (MINT_1, token_1_in)] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let quoted = ask(&*pool, &chain, input, 1_000_000, mode);
                assert!(
                    matches!(quoted, Ok(_) | Err(Refusal::NoDepth)) == swaps,
                    "{trade}, {creator}, {input}: {quoted:?}"
                );
                if !swaps {
                    assert_eq!(quoted, Err(no_swap.clone()), "{trade}, {creator}");
                }
            }
        }
    }
}

/// **A vault is a token account of its side's program and mint, held by
/// the pools' authority, that can move.**
#[test]
fn a_vault_is_its_sides_token_account_and_no_other() {
    let chain = world();
    let pool = open(&chain);
    for (vault, mint, other_mint) in [(VAULT_0, MINT_0, MINT_1), (VAULT_1, MINT_1, MINT_0)] {
        let ask = |chain: &Chain| {
            let answers: Vec<_> = [MINT_0, MINT_1]
                .into_iter()
                .flat_map(|input| {
                    [Mode::ExactIn, Mode::ExactOut]
                        .map(|mode| ask(&*pool, chain, input, 1_000_000, mode))
                })
                .collect();
            assert!(answers.windows(2).all(|pair| match (&pair[0], &pair[1]) {
                (Err(a), Err(b)) => a == b,
                (Ok(_), Ok(_)) => true,
                _ => false,
            }));
            answers[0].clone().map(|_| ())
        };
        assert_eq!(ask(&chain), Ok(()));
        // Under another program, the other token program too.
        for owner in [TOKEN_2022_PROGRAM, PROGRAM] {
            assert_eq!(
                ask(&chain.clone().owned_by(&vault, owner)).map_err(|r| r.label()),
                Err("degenerate"),
                "{owner}"
            );
        }
        // A mint, an account never initialized.
        assert_eq!(
            ask(&chain.clone().resized(&vault, 82)),
            Err(Refusal::Degenerate(
                "a vault of the pool is not a token account"
            ))
        );
        assert_eq!(
            ask(&chain.clone().patched(&vault, 108, &[0])),
            Err(Refusal::Degenerate(
                "a vault of the pool is not a token account"
            ))
        );
        for mint in [other_mint, key(9)] {
            assert_eq!(
                ask(&chain.clone().patched(&vault, 0, mint.as_ref())),
                Err(Refusal::Degenerate(
                    "a vault of the pool is of another mint"
                ))
            );
        }
        assert_eq!(
            ask(&chain.clone().patched(&vault, 32, TRADER.as_ref())),
            Err(Refusal::Degenerate(
                "a vault of the pool is not its authority's"
            ))
        );
        assert_eq!(
            ask(&chain.clone().patched(&vault, 108, &[2])),
            Err(Refusal::Inactive("a vault of the pool is frozen"))
        );
        // The wrong mint is said before the wrong holder, and that before
        // a frozen account.
        let all = chain
            .clone()
            .patched(&vault, 0, key(9).as_ref())
            .patched(&vault, 32, TRADER.as_ref())
            .patched(&vault, 108, &[2]);
        assert_eq!(
            ask(&all),
            Err(Refusal::Degenerate(
                "a vault of the pool is of another mint"
            ))
        );
        let _ = mint;
    }
}

/// **A pool is priced on its vaults less the fees it owes out of them**:
/// the protocol's, the fund's and the creator's, of each token.
#[test]
fn the_reserves_are_the_vaults_less_the_fees_owed() {
    let chain = world()
        .patched(&POOL, AT_PROTOCOL_0, &1_000u64.to_le_bytes())
        .patched(&POOL, AT_FUND_0, &20_000u64.to_le_bytes())
        .patched(&POOL, AT_CREATOR_0, &300_000u64.to_le_bytes())
        .patched(&POOL, AT_PROTOCOL_1, &4_000_000u64.to_le_bytes())
        .patched(&POOL, AT_FUND_1, &50_000_000u64.to_le_bytes())
        .patched(&POOL, AT_CREATOR_1, &600_000_000u64.to_le_bytes());
    let typed = CpmmPool::at(POOL, &chain).unwrap();
    let told = typed.tracked_reserves(&chain).unwrap();
    assert_eq!(
        told,
        Reserves {
            token_0: RESERVE_0 - 321_000,
            token_1: RESERVE_1 - 654_000_000,
            vault_0: RESERVE_0,
            vault_1: RESERVE_1,
        }
    );
    // The quote is the curve on those, and not on the balances.
    let pool = open(&chain);
    for (input, reserve_in, reserve_out, vault_in, vault_out) in [
        (
            MINT_0,
            told.token_0,
            told.token_1,
            told.vault_0,
            told.vault_1,
        ),
        (
            MINT_1,
            told.token_1,
            told.token_0,
            told.vault_1,
            told.vault_0,
        ),
    ] {
        let quoted = ask(&*pool, &chain, input, 10_000_000, Mode::ExactIn).unwrap();
        let on_reserves =
            price::exact_in(10_000_000, reserve_in, reserve_out, &rates(0, true)).unwrap();
        let on_vaults = price::exact_in(10_000_000, vault_in, vault_out, &rates(0, true)).unwrap();
        assert_eq!(quoted.amount, on_reserves.output);
        assert_ne!(quoted.amount, on_vaults.output);
        let pinned = ask(&*pool, &chain, input, 1_000_000, Mode::ExactOut).unwrap();
        assert_eq!(
            pinned.amount,
            price::exact_out(1_000_000, reserve_in, reserve_out, &rates(0, true))
                .unwrap()
                .input
        );
    }
    // All of a vault owed: nothing to price on, either way and in either
    // mode. An atom more: the pool owes what its vault does not hold.
    for (at, vault) in [(AT_PROTOCOL_0, RESERVE_0), (AT_CREATOR_1, RESERVE_1)] {
        for (owed, answer) in [
            (vault, Refusal::NoDepth),
            (
                vault + 1,
                Refusal::Degenerate("a vault holds less than the fees the pool owes"),
            ),
            (
                u64::MAX,
                Refusal::Degenerate("a vault holds less than the fees the pool owes"),
            ),
        ] {
            let written = world().patched(&POOL, at, &owed.to_le_bytes());
            let pool = open(&written);
            for input in [MINT_0, MINT_1] {
                for (mode, amount) in [(Mode::ExactIn, 1_000_000), (Mode::ExactOut, 1_000)] {
                    assert_eq!(
                        ask(&*pool, &written, input, amount, mode),
                        Err(answer.clone()),
                        "{owed} owed at {at}: {input}, {mode:?}"
                    );
                }
            }
            assert_eq!(
                CpmmPool::at(POOL, &written)
                    .unwrap()
                    .tracked_reserves(&written)
                    .is_ok(),
                owed == vault
            );
        }
        // All but an atom: a pool of one atom on that side.
        let written = world().patched(&POOL, at, &(vault - 1).to_le_bytes());
        let told = CpmmPool::at(POOL, &written)
            .unwrap()
            .tracked_reserves(&written)
            .unwrap();
        assert_eq!(told.token_0.min(told.token_1), 1);
    }
}

/// **A quote is the program's arithmetic on the reserves, at the config's
/// rates**, with the creator's fee where the pool takes one, on the side
/// its token is: the fee a quote states is what is taken from the input,
/// and the pool as its own type tells what is taken from the output.
#[test]
fn a_quote_is_the_curve_at_the_configs_rates_and_the_creators_side() {
    let amount = 123_456_789u64;
    for (side, token_0_in, token_1_in) in [(0u8, true, true), (1, true, false), (2, false, true)] {
        let chain = with_creator(world(), side);
        let pool = open(&chain);
        let typed = CpmmPool::at(POOL, &chain).unwrap();
        for (input, reserve_in, reserve_out, on_input) in [
            (MINT_0, RESERVE_0, RESERVE_1, token_0_in),
            (MINT_1, RESERVE_1, RESERVE_0, token_1_in),
        ] {
            let charged = rates(10_000, on_input);
            assert_eq!(typed.rates(&input, &chain), Ok(charged), "side {side}");
            let priced = price::exact_in(amount, reserve_in, reserve_out, &charged).unwrap();
            let quoted = ask(&*pool, &chain, input, amount, Mode::ExactIn).unwrap();
            assert_eq!(
                quoted,
                Quoted {
                    amount: priced.output,
                    fee_amount: priced.input_fee(),
                    fee_mint: input,
                    walk_steps: None,
                },
                "side {side}, {input}"
            );
            let whole = typed
                .swap(&query(&chain, &CLOCK, input, amount, Mode::ExactIn))
                .unwrap();
            assert_eq!(whole, priced);
            assert_eq!(whole.creator_on_input, on_input);
            assert!(whole.creator_fee > 0);
            assert_eq!(whole.output_fee() > 0, !on_input);
            // On the input the fee stated is both fees; on the output it
            // is the trade fee alone, and the creator's is in the other
            // token.
            let trade_fee = (u128::from(amount) * 2_500).div_ceil(1_000_000) as u64;
            if on_input {
                assert_eq!(
                    quoted.fee_amount,
                    (u128::from(amount) * 12_500).div_ceil(1_000_000) as u64
                );
            } else {
                assert_eq!(quoted.fee_amount, trade_fee);
            }
            // Pinned: the same swap from its other end.
            let pinned = ask(&*pool, &chain, input, priced.output, Mode::ExactOut).unwrap();
            let back = price::exact_out(priced.output, reserve_in, reserve_out, &charged).unwrap();
            assert_eq!(
                (pinned.amount, pinned.fee_amount, pinned.fee_mint),
                (back.input, back.input_fee(), input)
            );
            assert!(pinned.amount <= amount);
            // In basis points: 125 on the input; 25 and 100 of what is
            // left on the output, 124.75, told as 125.
            assert_eq!(typed.fee_bps(&input, &chain, &CLOCK), Ok(125));
        }
        // With the creator's fee off the same pool charges the trade fee
        // alone, whatever its side says.
        let off = chain.clone().patched(&POOL, AT_CREATOR_ON, &[0]);
        let pool = open(&off);
        let typed = CpmmPool::at(POOL, &off).unwrap();
        for (input, on_input) in [(MINT_0, token_0_in), (MINT_1, token_1_in)] {
            assert_eq!(typed.rates(&input, &off), Ok(rates(0, on_input)));
            let whole = typed
                .swap(&query(&off, &CLOCK, input, amount, Mode::ExactIn))
                .unwrap();
            assert_eq!((whole.creator_fee, whole.output_fee()), (0, 0));
            assert_eq!(
                ask(&*pool, &off, input, amount, Mode::ExactIn)
                    .unwrap()
                    .fee_amount,
                (u128::from(amount) * 2_500).div_ceil(1_000_000) as u64
            );
            assert_eq!(typed.fee_bps(&input, &off, &CLOCK), Ok(25));
        }
    }
    // The fee in basis points is rounded up: 50 per million is half a
    // basis point, told as one; none is none.
    for (trade, bps) in [(50u64, 1u64), (100, 1), (101, 2), (40_000, 400)] {
        let chain = world().with(CONFIG, PROGRAM, config_account(trade, 120_000, 40_000, 0));
        let typed = CpmmPool::at(POOL, &chain).unwrap();
        assert_eq!(typed.fee_bps(&MINT_0, &chain, &CLOCK), Ok(bps), "{trade}");
    }
    // A pool that does not swap tells no fee, nor one of another mint.
    let typed = CpmmPool::at(POOL, &world()).unwrap();
    assert_eq!(
        typed.fee_bps(&key(9), &world(), &CLOCK),
        Err(Refusal::NotThePool)
    );
    assert_eq!(typed.rates(&key(9), &world()), Err(Refusal::NotThePool));
    let closed = world().patched(&POOL, AT_STATUS, &[4]);
    assert_eq!(
        CpmmPool::at(POOL, &closed)
            .unwrap()
            .fee_bps(&MINT_0, &closed, &CLOCK),
        Err(Refusal::Inactive("the pool's swaps are disabled"))
    );
}

/// **What the amount is, last**: a swap that pays nothing or takes
/// nothing, an output of all the pool holds, an input that would carry
/// its vault past the most a balance can be.
#[test]
fn a_swap_the_pool_cannot_fill_has_no_depth() {
    let chain = world();
    let pool = open(&chain);
    // One atom of token 1 is all fee; four are worth less than an atom
    // of token 0 after it; the first that pays is the least a pinned atom
    // costs.
    assert_eq!(
        ask(&*pool, &chain, MINT_1, 1, Mode::ExactIn),
        Err(Refusal::NoDepth)
    );
    assert_eq!(
        ask(&*pool, &chain, MINT_1, 4, Mode::ExactIn),
        Err(Refusal::NoDepth)
    );
    let least = ask(&*pool, &chain, MINT_1, 1, Mode::ExactOut)
        .unwrap()
        .amount;
    assert_eq!(least, 6);
    assert_eq!(
        ask(&*pool, &chain, MINT_1, least, Mode::ExactIn).map(|q| q.amount),
        Ok(1)
    );
    assert_eq!(
        ask(&*pool, &chain, MINT_1, least - 1, Mode::ExactIn),
        Err(Refusal::NoDepth)
    );
    // One atom in is a swap where no fee is taken on it: with no trade
    // fee and the creator's on the output, an atom of token 0 is paid
    // three of token 1 by the curve, of which the creator's fee is one.
    let free = with_creator(world(), 2).with(CONFIG, PROGRAM, config_account(0, 0, 0, 10_000));
    assert_eq!(
        ask(&*open(&free), &free, MINT_0, 1, Mode::ExactIn).map(|q| (q.amount, q.fee_amount)),
        Ok((2, 0))
    );
    // A pool with nothing left of the token it would pay pays nothing,
    // whatever goes in; with nothing of the token it is paid in there is
    // no swap either, where the curve alone would give all of the other.
    for (at, vault, pays_nothing) in [
        (AT_FUND_1, RESERVE_1, MINT_0),
        (AT_FUND_0, RESERVE_0, MINT_1),
    ] {
        let empty = world().patched(&POOL, at, &vault.to_le_bytes());
        let pool = open(&empty);
        for input in [MINT_0, MINT_1] {
            for amount in [1u64, 1_000_000, u64::MAX / 2] {
                assert_eq!(
                    ask(&*pool, &empty, input, amount, Mode::ExactIn),
                    Err(Refusal::NoDepth),
                    "{input}, {amount}"
                );
            }
        }
        let _ = pays_nothing;
    }
    // All a side holds, and more, has no price; all but an atom has.
    for (input, reserve_out) in [(MINT_0, RESERVE_1), (MINT_1, RESERVE_0)] {
        for want in [reserve_out, reserve_out + 1, u64::MAX] {
            assert_eq!(
                ask(&*pool, &chain, input, want, Mode::ExactOut),
                Err(Refusal::NoDepth),
                "{want}"
            );
        }
        assert!(ask(&*pool, &chain, input, reserve_out - 1, Mode::ExactOut).is_ok());
    }
    // The vault takes the whole input: a balance past the most there is
    // has no swap. The guard is on the vault, which holds the fees owed
    // besides the reserve.
    let owed = 1_000_000u64;
    let near = |room: u64| {
        world()
            .with(
                VAULT_0,
                TOKEN_PROGRAM,
                token_account(MINT_0, AUTHORITY, u64::MAX - room),
            )
            .with(
                VAULT_1,
                TOKEN_PROGRAM,
                token_account(MINT_1, AUTHORITY, u64::MAX / 2),
            )
            .patched(&POOL, AT_FUND_0, &owed.to_le_bytes())
    };
    let chain = near(5_000_000);
    let pool = open(&chain);
    assert!(ask(&*pool, &chain, MINT_0, 5_000_000, Mode::ExactIn).is_ok());
    assert_eq!(
        ask(&*pool, &chain, MINT_0, 5_000_001, Mode::ExactIn),
        Err(Refusal::NoDepth)
    );
    // Pinned: the largest output whose cost the vault can take, to the
    // atom.
    let paid = ask(&*pool, &chain, MINT_0, 5_000_000, Mode::ExactIn)
        .unwrap()
        .amount;
    let fits = ask(&*pool, &chain, MINT_0, paid, Mode::ExactOut).unwrap();
    assert!(fits.amount <= 5_000_000);
    let mut want = paid;
    while ask(&*pool, &chain, MINT_0, want, Mode::ExactOut).is_ok() {
        want += 1;
    }
    let last = ask(&*pool, &chain, MINT_0, want - 1, Mode::ExactOut).unwrap();
    assert!(last.amount <= 5_000_000, "{}", last.amount);
    let reserves = CpmmPool::at(POOL, &chain)
        .unwrap()
        .tracked_reserves(&chain)
        .unwrap();
    let next = price::exact_out(want, reserves.token_0, reserves.token_1, &rates(0, true)).unwrap();
    assert!(next.input > 5_000_000, "{}", next.input);
    // The other way the vault of token 0 pays, and nothing is past it.
    assert!(ask(&*pool, &chain, MINT_1, 5_000_001, Mode::ExactIn).is_ok());
}

/// **The pool's account counts the fees of a swap**: where its count of
/// the protocol's fees, or of the fund's, would pass the most an amount
/// can be, there is no swap. Only a config that gives one of them more
/// than the whole input reaches it short of the vault's own limit: here
/// five hundred times the trade fee, which is the input and a quarter.
#[test]
fn fees_the_pools_account_cannot_count_have_no_swap() {
    // The vault is a million short of the most a balance can be, and the
    // pool owes all of it but a thousand: the count is 1,001,000 short.
    // A trade fee of 2,002 owes 1,001,000 more, to the atom; of 2,003,
    // five hundred more than the count holds.
    let vault = u64::MAX - 1_000_000;
    for (at, protocol, fund) in [
        (AT_FUND_0, 0u64, 500_000_000u64),
        (AT_PROTOCOL_0, 500_000_000, 0),
    ] {
        let chain = world()
            .with(
                CONFIG,
                PROGRAM,
                config_account(2_500, protocol, fund, 10_000),
            )
            .with(
                VAULT_0,
                TOKEN_PROGRAM,
                token_account(MINT_0, AUTHORITY, vault),
            )
            .patched(&POOL, at, &(vault - 1_000).to_le_bytes());
        let pool = open(&chain);
        let typed = CpmmPool::at(POOL, &chain).unwrap();
        let whole = typed
            .swap(&query(&chain, &CLOCK, MINT_0, 800_800, Mode::ExactIn))
            .unwrap();
        assert_eq!(whole.trade_fee, 2_002, "{at}");
        assert_eq!(whole.protocol_fee + whole.fund_fee, 1_001_000, "{at}");
        assert_eq!(
            ask(&*pool, &chain, MINT_0, 800_801, Mode::ExactIn),
            Err(Refusal::NoDepth),
            "{at}"
        );
        // The vault itself would take a million.
        let within = chain
            .clone()
            .with(CONFIG, PROGRAM, config_account(2_500, 0, 0, 10_000));
        assert!(ask(&*pool, &within, MINT_0, 1_000_000, Mode::ExactIn).is_ok());
        assert_eq!(
            ask(&*pool, &within, MINT_0, 1_000_001, Mode::ExactIn),
            Err(Refusal::NoDepth)
        );
        // The other way adds to the counts of token 1: no limit there.
        assert!(ask(&*pool, &chain, MINT_1, 8_000_000_000, Mode::ExactIn).is_ok());
    }
}

// --- a mint that withholds -------------------------------------------------------

/// **What a mint withholds on a transfer is priced where the program
/// prices it**: of what the trader sends, the pool prices what arrives;
/// of what the pool sends, the trader receives what is left; each at the
/// schedule of the clock's epoch, with its maximum.
#[test]
fn a_mint_that_withholds_is_priced_on_both_sides() {
    // 3 % on token 1, in force; nothing on token 0.
    let fee = transfer_fee((0, u64::MAX, 300), (0, u64::MAX, 300));
    let chain = with_2022(world(), true, std::slice::from_ref(&fee));
    let pool = open(&chain);
    let plain = rates(0, true);
    // Token 1 in: 3 % of the amount stays with the mint, and the pool
    // prices the rest.
    let amount = 1_000_000_007u64;
    let withheld = (u128::from(amount) * 300).div_ceil(10_000) as u64;
    let arrived = amount - withheld;
    let priced = price::exact_in(arrived, RESERVE_1, RESERVE_0, &plain).unwrap();
    let quoted = ask(&*pool, &chain, MINT_1, amount, Mode::ExactIn).unwrap();
    assert_eq!(
        (quoted.amount, quoted.fee_amount, quoted.fee_mint),
        (priced.output, priced.input_fee(), MINT_1)
    );
    // Token 0 in: the pool sends what the curve gives, and 3 % of that
    // stays with the mint.
    let priced = price::exact_in(amount, RESERVE_0, RESERVE_1, &plain).unwrap();
    let kept = (u128::from(priced.output) * 300).div_ceil(10_000) as u64;
    let quoted = ask(&*pool, &chain, MINT_0, amount, Mode::ExactIn).unwrap();
    assert_eq!(quoted.amount, priced.output - kept);
    // Pinned, token 0 in: the pool must send the least of which the
    // output is left; an atom less sent leaves an atom less.
    let want = 500_000_003u64;
    let sent = (u128::from(want) * 10_000).div_ceil(9_700) as u64;
    assert_eq!(
        sent - (u128::from(sent) * 300).div_ceil(10_000) as u64,
        want
    );
    let priced = price::exact_out(sent, RESERVE_0, RESERVE_1, &plain).unwrap();
    let pinned = ask(&*pool, &chain, MINT_0, want, Mode::ExactOut).unwrap();
    assert_eq!(pinned.amount, priced.input);
    // Pinned, token 1 in: the trader sends the least of which the pool's
    // cost arrives.
    let priced = price::exact_out(want, RESERVE_1, RESERVE_0, &plain).unwrap();
    let paid = (u128::from(priced.input) * 10_000).div_ceil(9_700) as u64;
    let pinned = ask(&*pool, &chain, MINT_1, want, Mode::ExactOut).unwrap();
    assert_eq!(pinned.amount, paid);
    // And what a swap prices whole is the vaults' amounts, not the
    // trader's.
    let typed = CpmmPool::at(POOL, &chain).unwrap();
    let whole = typed
        .swap(&query(&chain, &CLOCK, MINT_1, want, Mode::ExactOut))
        .unwrap();
    assert_eq!((whole.input, whole.output), (priced.input, want));

    // The schedule is the clock's epoch's: 1 % until epoch 1,090, 7 %
    // from it, to the epoch.
    let fee = transfer_fee((0, u64::MAX, 100), (1_090, u64::MAX, 700));
    let chain = with_2022(world(), false, std::slice::from_ref(&fee));
    let pool = open(&chain);
    for (epoch, bps) in [
        (1_089u64, 100u128),
        (1_090, 700),
        (1_091, 700),
        (0, 100),
        (u64::MAX, 700),
    ] {
        let clock = Clock { epoch, ..CLOCK };
        let arrived = amount - (u128::from(amount) * bps).div_ceil(10_000) as u64;
        let priced = price::exact_in(arrived, RESERVE_0, RESERVE_1, &plain).unwrap();
        let quoted = pool
            .quote(&query(&chain, &clock, MINT_0, amount, Mode::ExactIn))
            .unwrap();
        assert_eq!(quoted.amount, priced.output, "epoch {epoch}");
        // The other way it is taken from what the pool sends.
        let priced = price::exact_in(amount, RESERVE_1, RESERVE_0, &plain).unwrap();
        let quoted = pool
            .quote(&query(&chain, &clock, MINT_1, amount, Mode::ExactIn))
            .unwrap();
        assert_eq!(
            quoted.amount,
            priced.output - (u128::from(priced.output) * bps).div_ceil(10_000) as u64,
            "epoch {epoch}"
        );
    }

    // The maximum: 3 % of a billion is past a maximum of a thousand, and
    // a thousand is withheld; pinned, the pool is sent the output and the
    // maximum.
    let fee = transfer_fee((0, 1_000, 300), (0, 1_000, 300));
    let chain = with_2022(world(), true, std::slice::from_ref(&fee));
    let pool = open(&chain);
    let priced = price::exact_in(amount - 1_000, RESERVE_1, RESERVE_0, &plain).unwrap();
    assert_eq!(
        ask(&*pool, &chain, MINT_1, amount, Mode::ExactIn).map(|q| q.amount),
        Ok(priced.output)
    );
    let priced = price::exact_out(want + 1_000, RESERVE_0, RESERVE_1, &plain).unwrap();
    assert_eq!(
        ask(&*pool, &chain, MINT_0, want, Mode::ExactOut).map(|q| q.amount),
        Ok(priced.input)
    );

    // Both mints withhold, 3 % and 1 %: each on its own transfer.
    let (three, one) = (
        transfer_fee((0, u64::MAX, 300), (0, u64::MAX, 300)),
        transfer_fee((0, u64::MAX, 100), (0, u64::MAX, 100)),
    );
    let chain = with_2022(
        with_2022(world(), false, std::slice::from_ref(&three)),
        true,
        std::slice::from_ref(&one),
    );
    let pool = open(&chain);
    let arrived = amount - (u128::from(amount) * 300).div_ceil(10_000) as u64;
    let priced = price::exact_in(arrived, RESERVE_0, RESERVE_1, &plain).unwrap();
    assert_eq!(
        ask(&*pool, &chain, MINT_0, amount, Mode::ExactIn).map(|q| q.amount),
        Ok(priced.output - (u128::from(priced.output) * 100).div_ceil(10_000) as u64)
    );

    // A mint that withholds everything: nothing arrives, and there is no
    // swap; of what the pool sends nothing is left either.
    let all = transfer_fee((0, u64::MAX, 10_000), (0, u64::MAX, 10_000));
    let chain = with_2022(world(), true, std::slice::from_ref(&all));
    let pool = open(&chain);
    for input in [MINT_0, MINT_1] {
        assert_eq!(
            ask(&*pool, &chain, input, amount, Mode::ExactIn),
            Err(Refusal::NoDepth),
            "{input}"
        );
    }
    // The whole rate with a maximum withholds the maximum: an amount at
    // the maximum or under is all withheld, one past it leaves the rest.
    let capped = transfer_fee((0, 1_000, 10_000), (0, 1_000, 10_000));
    let chain = with_2022(world(), true, std::slice::from_ref(&capped));
    let pool = open(&chain);
    assert_eq!(
        ask(&*pool, &chain, MINT_1, 1_000, Mode::ExactIn),
        Err(Refusal::NoDepth)
    );
    let priced = price::exact_in(999_000, RESERVE_1, RESERVE_0, &plain).unwrap();
    assert_eq!(
        ask(&*pool, &chain, MINT_1, 1_000_000, Mode::ExactIn).map(|q| q.amount),
        Ok(priced.output)
    );
    let priced = price::exact_out(want + 1_000, RESERVE_0, RESERVE_1, &plain).unwrap();
    assert_eq!(
        ask(&*pool, &chain, MINT_0, want, Mode::ExactOut).map(|q| q.amount),
        Ok(priced.input)
    );
}

/// **A mint that can come to stop or to tax a transfer is read at every
/// quote**, and one that cannot is read when the pool is opened and never
/// again. A mint its issuer has paused does not trade; one that calls a
/// program on transfer, or does not transfer, is not priced.
#[test]
fn a_mint_that_stops_a_transfer_has_no_quote() {
    let fee = transfer_fee((0, u64::MAX, 300), (0, u64::MAX, 300));
    for one in [false, true] {
        let mint = if one { MINT_1 } else { MINT_0 };
        // Extensions that neither stop nor tax: the mint is not read
        // again. A metadata pointer (18), a permanent delegate (12).
        let quiet = with_2022(world(), one, &[(18, vec![0; 64]), (12, vec![0; 32])]);
        let pool = open(&quiet);
        assert!(ask(&*pool, &quiet, MINT_0, 1_000_000, Mode::ExactIn).is_ok());
        assert!(!quiet.asked().contains(&mint));
        assert_eq!(pool.reads(&MINT_0, Walk::WIDEST, &quiet).len(), 3);

        for (extensions, answer) in [
            (vec![fee.clone()], None),
            (vec![pausable(false)], None),
            (
                vec![pausable(true)],
                Some(Refusal::Inactive("a mint of the pool is paused")),
            ),
            // A hook with no program calls none.
            (vec![hook([0; 32])], None),
            (
                vec![hook([7; 32])],
                Some(Refusal::Unsupported(
                    "a mint of the pool calls a program on transfer, or does not transfer",
                )),
            ),
            (
                vec![(9, Vec::new())],
                Some(Refusal::Unsupported(
                    "a mint of the pool calls a program on transfer, or does not transfer",
                )),
            ),
            // Paused is said first.
            (
                vec![hook([7; 32]), pausable(true)],
                Some(Refusal::Inactive("a mint of the pool is paused")),
            ),
        ] {
            let chain = with_2022(world(), one, &extensions);
            let pool = open(&chain);
            for input in [MINT_0, MINT_1] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    let quoted = ask(&*pool, &chain, input, 1_000_000, mode);
                    assert!(chain.asked().contains(&mint), "the mint is read");
                    match &answer {
                        None => assert!(quoted.is_ok(), "{extensions:?}: {quoted:?}"),
                        Some(refusal) => assert_eq!(quoted, Err(refusal.clone())),
                    }
                    // A watched mint the caller does not hold.
                    assert_eq!(
                        ask(
                            &*pool,
                            &chain.clone().without(&mint),
                            input,
                            1_000_000,
                            mode
                        ),
                        Err(Refusal::NotHeld(mint))
                    );
                }
                // The mint is listed after the config and the vaults.
                assert_eq!(
                    pool.reads(&input, Walk::WIDEST, &chain),
                    [CONFIG, VAULT_0, VAULT_1, mint]
                );
            }
            // The mint that came to pause after the pool was opened: the
            // same pool answers with what the mint says now.
            let paused = with_2022(world(), one, &[pausable(true)]);
            if extensions == vec![pausable(false)] {
                assert_eq!(
                    ask(&*pool, &paused, MINT_0, 1_000_000, Mode::ExactIn),
                    Err(Refusal::Inactive("a mint of the pool is paused"))
                );
            }
        }
    }
    // Both mints watched: the input's is read first, and listed first.
    let chain = with_2022(
        with_2022(world(), false, std::slice::from_ref(&fee)),
        true,
        &[pausable(false)],
    );
    let pool = open(&chain);
    assert_eq!(
        pool.reads(&MINT_0, Walk::WIDEST, &chain),
        [CONFIG, VAULT_0, VAULT_1, MINT_0, MINT_1]
    );
    assert_eq!(
        pool.reads(&MINT_1, Walk::WIDEST, &chain),
        [CONFIG, VAULT_0, VAULT_1, MINT_1, MINT_0]
    );
    let neither = chain.clone().without(&MINT_0).without(&MINT_1);
    assert_eq!(
        ask(&*pool, &neither, MINT_0, 1_000_000, Mode::ExactIn),
        Err(Refusal::NotHeld(MINT_0))
    );
    assert_eq!(
        ask(&*pool, &neither, MINT_1, 1_000_000, Mode::ExactIn),
        Err(Refusal::NotHeld(MINT_1))
    );
}

// --- the spot answer -------------------------------------------------------------

/// **What an amount is worth before a swap moves the pool** is the rate
/// of the two reserves and the config's fees, with what each mint
/// withholds taken at the amount; it is refused as a quote is for the
/// pool's state, and never for the amount but zero.
#[test]
fn the_spot_answer_is_the_rate_of_the_reserves_and_is_refused_as_a_quote_is() {
    let chain = with_creator(world(), 1);
    let typed = CpmmPool::at(POOL, &chain).unwrap();
    let pool = open(&chain);
    for (input, reserve_in, reserve_out, on_input) in [
        (MINT_0, RESERVE_0, RESERVE_1, true),
        (MINT_1, RESERVE_1, RESERVE_0, false),
    ] {
        let charged = rates(10_000, on_input);
        for amount in [1u64, 999, 1_000_000, 123_456_789_012, u64::MAX] {
            for (mode, exact_in) in [(Mode::ExactIn, true), (Mode::ExactOut, false)] {
                assert_eq!(
                    typed.at_spot(&query(&chain, &CLOCK, input, amount, mode)),
                    Ok(
                        price::at_spot(amount, reserve_in, reserve_out, &charged, exact_in)
                            .unwrap()
                    ),
                    "{input}, {amount}, {mode:?}"
                );
            }
            // No quote beats it, where there is one; and where there is
            // none for the amount, there is an answer all the same.
            let worth = typed
                .at_spot(&query(&chain, &CLOCK, input, amount, Mode::ExactIn))
                .unwrap();
            match ask(&*pool, &chain, input, amount, Mode::ExactIn) {
                Ok(quoted) => assert!(quoted.amount <= worth, "{amount}"),
                Err(refusal) => assert_eq!(refusal, Refusal::NoDepth, "{amount}"),
            }
        }
    }
    // Refused as a quote is, in the same order.
    let nothing = Chain::default();
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        let spot = |chain: &Chain, input: Address, amount: u64| {
            typed.at_spot(&query(chain, &CLOCK, input, amount, mode))
        };
        assert_eq!(
            spot(&nothing, MINT_0, 0),
            Err(Refusal::Degenerate("zero amount"))
        );
        assert_eq!(spot(&nothing, key(9), 5), Err(Refusal::NotThePool));
        assert_eq!(spot(&nothing, MINT_0, 5), Err(Refusal::NotHeld(CONFIG)));
        assert_eq!(
            spot(&chain.clone().without(&VAULT_1), MINT_0, 5),
            Err(Refusal::NotHeld(VAULT_1))
        );
        let closed = chain.clone().patched(&POOL, AT_STATUS, &[4]);
        assert_eq!(
            CpmmPool::at(POOL, &closed)
                .unwrap()
                .at_spot(&query(&closed, &CLOCK, MINT_0, 5, mode)),
            Err(Refusal::Inactive("the pool's swaps are disabled"))
        );
        // Nothing on a side: no depth, at any amount.
        let empty = chain
            .clone()
            .patched(&POOL, AT_FUND_1, &RESERVE_1.to_le_bytes());
        let typed = CpmmPool::at(POOL, &empty).unwrap();
        for amount in [1, 1_000_000, u64::MAX] {
            for input in [MINT_0, MINT_1] {
                assert_eq!(
                    typed.at_spot(&query(&empty, &CLOCK, input, amount, mode)),
                    Err(Refusal::NoDepth)
                );
            }
        }
    }

    // Across a mint that withholds 3 % with a maximum of a thousand:
    // taken at the amount, each way.
    let fee = transfer_fee((0, 1_000, 300), (0, 1_000, 300));
    let chain = with_2022(world(), true, std::slice::from_ref(&fee));
    let typed = CpmmPool::at(POOL, &chain).unwrap();
    let plain = rates(0, true);
    let withheld = |amount: u64| ((u128::from(amount) * 300).div_ceil(10_000) as u64).min(1_000);
    for amount in [1u64, 30, 1_000, 33_334, 1_000_000, 123_456_789_012] {
        // Token 1 in: what arrives is priced.
        let arrived = amount - withheld(amount);
        assert_eq!(
            typed.at_spot(&query(&chain, &CLOCK, MINT_1, amount, Mode::ExactIn)),
            Ok(price::at_spot(arrived, RESERVE_1, RESERVE_0, &plain, true).unwrap()),
            "{amount}"
        );
        // Token 0 in: what is left of what the pool sends.
        let sent = price::at_spot(amount, RESERVE_0, RESERVE_1, &plain, true).unwrap();
        assert_eq!(
            typed.at_spot(&query(&chain, &CLOCK, MINT_0, amount, Mode::ExactIn)),
            Ok(sent - withheld(sent)),
            "{amount}"
        );
        // As an output of token 1: the least sent that leaves it, at the
        // rate.
        let least = if (u128::from(amount) * 10_000).div_ceil(9_700) - u128::from(amount) >= 1_000 {
            amount + 1_000
        } else {
            (u128::from(amount) * 10_000).div_ceil(9_700) as u64
        };
        assert_eq!(
            typed.at_spot(&query(&chain, &CLOCK, MINT_0, amount, Mode::ExactOut)),
            Ok(price::at_spot(least, RESERVE_0, RESERVE_1, &plain, false).unwrap()),
            "{amount}"
        );
    }
    // One atom of which the mint withholds the atom is worth nothing.
    assert_eq!(
        typed.at_spot(&query(&chain, &CLOCK, MINT_1, 1, Mode::ExactIn)),
        Ok(0)
    );
    // Past a u64 the answer is the most one holds, at each step. Token 1
    // withholds 3 % with no maximum, and is worth a quarter of token 0.
    let uncapped = transfer_fee((0, u64::MAX, 300), (0, u64::MAX, 300));
    let chain = with_2022(world(), true, std::slice::from_ref(&uncapped));
    let typed = CpmmPool::at(POOL, &chain).unwrap();
    let spot = |input: Address, amount: u64, mode: Mode| {
        typed.at_spot(&query(&chain, &CLOCK, input, amount, mode))
    };
    // What the pool would send is past a u64: the most, and not what the
    // mint leaves of the most.
    assert_eq!(spot(MINT_0, u64::MAX, Mode::ExactIn), Ok(u64::MAX));
    let sent = price::at_spot(u64::MAX / 4, RESERVE_0, RESERVE_1, &plain, true).unwrap();
    assert!(sent < u64::MAX);
    assert_eq!(
        spot(MINT_0, u64::MAX / 4, Mode::ExactIn),
        Ok(sent - (u128::from(sent) * 300).div_ceil(10_000) as u64)
    );
    // An output of token 0 that costs under a u64 of token 1 at the
    // rate, and more than one once the mint's fee is on it.
    let cost = price::at_spot(
        4_500_000_000_000_000_000,
        RESERVE_1,
        RESERVE_0,
        &plain,
        false,
    )
    .unwrap();
    assert!(cost < u64::MAX && cost > u64::MAX / 100 * 97);
    assert_eq!(
        spot(MINT_1, 4_500_000_000_000_000_000, Mode::ExactOut),
        Ok(u64::MAX)
    );
    assert_eq!(
        spot(MINT_1, 4_000_000_000_000_000_000, Mode::ExactOut),
        Ok((u128::from(
            price::at_spot(
                4_000_000_000_000_000_000,
                RESERVE_1,
                RESERVE_0,
                &plain,
                false
            )
            .unwrap()
        ) * 10_000)
            .div_ceil(9_700) as u64)
    );
    // An output of token 1 that no transfer of a u64 leaves: the most,
    // and where the pool has nothing to price on, no depth all the same.
    assert_eq!(spot(MINT_0, u64::MAX, Mode::ExactOut), Ok(u64::MAX));
    let empty = chain
        .clone()
        .patched(&POOL, AT_FUND_0, &RESERVE_0.to_le_bytes());
    assert_eq!(
        CpmmPool::at(POOL, &empty).unwrap().at_spot(&query(
            &empty,
            &CLOCK,
            MINT_0,
            u64::MAX,
            Mode::ExactOut
        )),
        Err(Refusal::NoDepth)
    );
    // A mint that leaves nothing of any transfer: nothing trades across
    // it.
    let all = transfer_fee((0, u64::MAX, 10_000), (0, u64::MAX, 10_000));
    let chain = with_2022(world(), true, std::slice::from_ref(&all));
    let typed = CpmmPool::at(POOL, &chain).unwrap();
    for input in [MINT_0, MINT_1] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            assert_eq!(
                typed.at_spot(&query(&chain, &CLOCK, input, 1_000_000, mode)),
                Err(Refusal::NoDepth)
            );
        }
    }
}

/// **The spot answer is held to the contract's page** ([`check::spot`])
/// on the pool of these tests, each way, at one, two and five times every
/// power of ten: no quote pays more than its answer nor a pinned one takes
/// less, the answers are one rate rounded once, and the pool's own quotes
/// point to it.
#[test]
fn the_spot_answer_is_held_to_the_contracts_page() {
    let chain = with_creator(world(), 1);
    let pool = open(&chain);
    let held = [MINT_0, MINT_1].map(|input| {
        let held = check::spot(&*pool, &input, &spot_ladder(), Walk::WIDEST, &chain, &CLOCK)
            .unwrap_or_else(|why| panic!("{input}: {why}"));
        (
            held.answered,
            held.quoted,
            held.pinned,
            held.refused,
            held.pointed,
        )
    });
    assert_eq!(held, [(58, 57, 29, 0, 5), (58, 55, 27, 0, 5)]);
}

/// Every power of ten, once, twice and five times, to the most a u64
/// holds: the amounts the contract's page is held on.
fn spot_ladder() -> Vec<u64> {
    (0..=19u32)
        .flat_map(|k| [1u64, 2, 5].map(|m| 10u64.checked_pow(k).and_then(|p| p.checked_mul(m))))
        .flatten()
        .collect()
}

// --- what a call reads and derives -----------------------------------------------

/// **A quote reads the config and the two vaults, in that order, and
/// derives no address.** Opening a pool reads its own account, a leg
/// reads nothing, and listing the reads reads nothing.
#[test]
fn a_quote_reads_the_config_and_the_two_vaults_and_derives_none() {
    use dad_token::pda::count::derived;
    let chain = world();
    let before = derived();
    MODULE.open(&Candidate::account(POOL), &chain).unwrap();
    assert_eq!(chain.asked(), [POOL]);
    let pool = open(&chain);
    pool.reopen(&chain).unwrap().unwrap();
    assert_eq!(chain.asked(), [POOL], "opened again");
    let typed = CpmmPool::at(POOL, &chain).unwrap();
    chain.asked();
    for input in [MINT_0, MINT_1] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            ask(&*pool, &chain, input, 1_000_000, mode).unwrap();
            assert_eq!(
                chain.asked(),
                [CONFIG, VAULT_0, VAULT_1],
                "{input}, {mode:?}"
            );
            typed
                .at_spot(&query(&chain, &CLOCK, input, 1_000_000, mode))
                .unwrap();
            assert_eq!(chain.asked(), [CONFIG, VAULT_0, VAULT_1]);
        }
        assert_eq!(
            pool.reads(&input, Walk::WIDEST, &chain),
            [CONFIG, VAULT_0, VAULT_1]
        );
        assert!(chain.asked().is_empty(), "listing reads nothing");
        typed.tracked_reserves(&chain).unwrap();
        assert_eq!(chain.asked(), [VAULT_0, VAULT_1]);
        typed.rates(&input, &chain).unwrap();
        assert_eq!(chain.asked(), [CONFIG]);
    }
    // A mint that is not the pool's lists what a swap of token 0 reads.
    assert_eq!(pool.reads(&key(9), Walk::WIDEST, &chain).len(), 3);
    assert_eq!(derived(), before, "nothing derived so far");
    for input in [MINT_0, MINT_1] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            let req = LegReq {
                mode,
                ..request(input, 1_000_000, 1_000)
            };
            pool.leg(&req, &chain, &CLOCK).unwrap();
            assert!(chain.asked().is_empty(), "a leg reads nothing");
        }
    }
    // The wallet's two token accounts, for each of the four legs.
    assert_eq!(derived(), before + 8);
    // A leg that is declined derives nothing.
    let odd = LegReq {
        input: key(9),
        ..request(MINT_0, 1_000_000, 1_000)
    };
    assert!(pool.leg(&odd, &chain, &CLOCK).is_err());
    assert_eq!(derived(), before + 8);
}

// --- a leg -----------------------------------------------------------------------

/// **A leg, account by account**: the trader, the pools' authority, the
/// pool's config, the pool, the wallets' two token accounts, the two
/// vaults, the two token programs and the two mints, each by what goes in
/// and what comes out, and the pool's observation account; and the two
/// amounts as the mode says.
#[test]
fn a_leg_names_the_pools_side_and_the_wallets_side() {
    let chain = with_2022(world(), true, &[]);
    let pool = open(&chain);
    for (input, output, vault_in, vault_out, program_in, program_out) in [
        (
            MINT_0,
            MINT_1,
            VAULT_0,
            VAULT_1,
            TOKEN_PROGRAM,
            TOKEN_2022_PROGRAM,
        ),
        (
            MINT_1,
            MINT_0,
            VAULT_1,
            VAULT_0,
            TOKEN_2022_PROGRAM,
            TOKEN_PROGRAM,
        ),
    ] {
        let req = request(input, 1_000_000, 500_000);
        let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
        let source = pda::ata(&TRADER, &program_in, &input).unwrap();
        let destination = pda::ata(&TRADER, &program_out, &output).unwrap();
        assert_eq!(leg.swap.program_id, PROGRAM);
        let metas: Vec<(Address, bool, bool)> = leg
            .swap
            .accounts
            .iter()
            .map(|m| (m.pubkey, m.is_signer, m.is_writable))
            .collect();
        assert_eq!(
            metas,
            [
                (TRADER, true, false),
                (AUTHORITY, false, false),
                (CONFIG, false, false),
                (POOL, false, true),
                (source, false, true),
                (destination, false, true),
                (vault_in, false, true),
                (vault_out, false, true),
                (program_in, false, false),
                (program_out, false, false),
                (input, false, false),
                (output, false, false),
                (OBSERVATION, false, true),
            ],
            "{input}"
        );
        // The input pinned: the amount, and the output less the
        // request's slippage, a hundredth.
        assert_eq!(leg.swap.data.len(), 24);
        assert_eq!(leg.swap.data[..8], program::instruction::SWAP_BASE_INPUT);
        assert_eq!(leg.swap.data[8..16], 1_000_000u64.to_le_bytes());
        assert_eq!(leg.swap.data[16..], 495_000u64.to_le_bytes());
        assert_eq!(leg.amount_in_at, Some(trade::FIRST_AMOUNT_AT));
        assert_eq!((leg.source, leg.destination), (source, destination));
        assert_eq!(
            (leg.input_token_program, leg.output_token_program),
            (program_in, program_out)
        );
        assert!(leg.before.is_empty());
        assert_eq!(leg.payer_rent, 0);
        let needs: Vec<_> = leg
            .token_accounts
            .iter()
            .map(|a| (a.address, a.owner, a.mint, a.token_program))
            .collect();
        assert_eq!(
            needs,
            [
                (source, TRADER, input, program_in),
                (destination, TRADER, output, program_out),
            ]
        );
        // The output pinned: the most to give first, the input and a
        // hundredth, then the output; sent verbatim.
        let pinned = pool
            .leg(
                &LegReq {
                    mode: Mode::ExactOut,
                    ..req
                },
                &chain,
                &CLOCK,
            )
            .unwrap();
        assert_eq!(
            pinned.swap.data[..8],
            program::instruction::SWAP_BASE_OUTPUT
        );
        assert_eq!(pinned.swap.data[8..16], 1_010_000u64.to_le_bytes());
        assert_eq!(pinned.swap.data[16..], 500_000u64.to_le_bytes());
        assert_eq!(pinned.amount_in_at, None);
        assert_eq!(pinned.swap.accounts, leg.swap.accounts);
        // A minimum of zero is the request's, and is written.
        for (amount_out, slippage_bps) in [(0u64, 100u32), (500_000, 10_000), (1, 1)] {
            let asked = LegReq {
                amount_out,
                slippage_bps,
                ..req
            };
            assert_eq!(asked.min_out(), 0);
            let leg = pool.leg(&asked, &chain, &CLOCK).unwrap();
            assert_eq!(leg.swap.data[16..], [0; 8]);
        }
        // For another wallet: its token account of the output, and the
        // trader's of the input. Another payer changes nothing.
        let theirs = pool
            .leg(
                &LegReq {
                    recipient: OTHER_WALLET,
                    payer: PAYER,
                    ..req
                },
                &chain,
                &CLOCK,
            )
            .unwrap();
        let their_account = pda::ata(&OTHER_WALLET, &program_out, &output).unwrap();
        assert_eq!(theirs.destination, their_account);
        assert_eq!(theirs.swap.accounts[5].pubkey, their_account);
        assert_eq!(theirs.source, source);
        assert_eq!(theirs.token_accounts[1].owner, OTHER_WALLET);
        assert_eq!(theirs.token_accounts[0].owner, TRADER);
        assert!(theirs
            .swap
            .accounts
            .iter()
            .all(|m| m.is_signer == (m.pubkey == TRADER)));
        let paid_by_another = pool
            .leg(
                &LegReq {
                    payer: PAYER,
                    ..req
                },
                &chain,
                &CLOCK,
            )
            .unwrap();
        assert_eq!(paid_by_another, leg);
    }
}

/// **A leg is declined for what is wrong first**: mints that are not the
/// pool's pair, then a pool that does not swap, or not yet. It reads no
/// account: a pool whose config or vaults nobody holds has its leg.
#[test]
fn a_leg_is_declined_for_what_is_wrong_first() {
    let chain = world();
    let pool = open(&chain);
    let nothing = Chain::default();
    let mints = Decline::Layout("the mints are not the pool's");
    for (input, output) in [
        (MINT_0, MINT_0),
        (MINT_1, MINT_1),
        (key(9), MINT_0),
        (MINT_0, key(9)),
        (key(9), key(8)),
    ] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            let req = LegReq {
                input,
                output,
                mode,
                ..request(MINT_0, 1_000, 1)
            };
            assert_eq!(pool.leg(&req, &nothing, &CLOCK), Err(mints.clone()));
        }
    }
    assert!(pool
        .leg(&request(MINT_0, 1_000, 1), &nothing, &CLOCK)
        .is_ok());
    assert!(nothing.asked().is_empty());
    let closed = chain.clone().patched(&POOL, AT_STATUS, &[4]);
    let later = chain.clone().patched(
        &POOL,
        AT_OPEN_TIME,
        &(CLOCK.unix_timestamp as u64 + 1).to_le_bytes(),
    );
    for (written, why) in [
        (&closed, "the pool's swaps are disabled"),
        (&later, "the pool is not open yet"),
    ] {
        let pool = open(written);
        for input in [MINT_0, MINT_1] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                let req = LegReq {
                    mode,
                    ..request(input, 1_000, 1)
                };
                assert_eq!(
                    pool.leg(&req, written, &CLOCK),
                    Err(Decline::Layout(why)),
                    "{input}, {mode:?}"
                );
            }
        }
        // The mints are said first.
        let odd = LegReq {
            input: key(9),
            ..request(MINT_0, 1_000, 1)
        };
        assert_eq!(pool.leg(&odd, written, &CLOCK), Err(mints.clone()));
    }
    // A second on, the pool that was not open has its leg.
    let pool = open(&later);
    let clock = Clock {
        unix_timestamp: CLOCK.unix_timestamp + 1,
        ..CLOCK
    };
    assert!(pool.leg(&request(MINT_0, 1_000, 1), &later, &clock).is_ok());
}

/// **A leg declares what its swap burns by the pool's two mints**: the
/// number of two mints of the token program, and for each side under
/// Token-2022 what its transfer adds, what a transfer fee adds where the
/// mint carries one, what each extension of the mint adds, and what each
/// extension adds that a wallet can give its own account of the mint: two
/// that any account can take, and one more for each of the mint's that
/// lets its accounts take a confidential state or confidential fees. The
/// same whichever way and in whichever mode.
#[test]
fn a_leg_declares_its_compute_by_the_pools_two_mints() {
    let fee = transfer_fee((0, u64::MAX, 300), (0, u64::MAX, 300));
    // A metadata pointer and a permanent delegate: two extensions that
    // neither stop nor tax.
    let quiet = [(18u16, vec![0u8; 64]), (12, vec![0; 32])];
    let with_fee = [quiet[0].clone(), fee.clone(), quiet[1].clone()];
    // A side under Token-2022: its transfer, and the two extensions any
    // wallet can give its own account.
    const SIDE: u32 = 3_000 + 2 * 125;
    // The confidential transfer's two extensions of a mint: each lets
    // the mint's accounts take one more.
    let confidential = [(4u16, vec![0u8; 65]), (16, vec![0; 129])];
    let units = |chain: &Chain, input: Address, mode: Mode| {
        let req = LegReq {
            mode,
            ..request(input, 1_000_000, 1)
        };
        open(chain).leg(&req, chain, &CLOCK).unwrap().compute_units
    };
    for (chain, declared) in [
        (world(), 25_500u32),
        // One side under Token-2022, with no extension, and the other.
        (with_2022(world(), true, &[]), 25_500 + SIDE),
        (with_2022(world(), false, &[]), 25_500 + SIDE),
        // Both.
        (
            with_2022(with_2022(world(), false, &[]), true, &[]),
            25_500 + 2 * SIDE,
        ),
        // Two extensions; a transfer fee alone; a transfer fee among two
        // others; a fee that withholds nothing is a fee all the same.
        (with_2022(world(), true, &quiet), 25_500 + SIDE + 2 * 270),
        (
            with_2022(world(), true, std::slice::from_ref(&fee)),
            25_500 + SIDE + 270 + 1_700,
        ),
        (
            with_2022(world(), true, &with_fee),
            25_500 + SIDE + 3 * 270 + 1_700,
        ),
        (
            with_2022(world(), true, &[transfer_fee((0, 0, 0), (0, 0, 0))]),
            25_500 + SIDE + 270 + 1_700,
        ),
        // Each side its own.
        (
            with_2022(with_2022(world(), false, &quiet), true, &with_fee),
            25_500 + (SIDE + 2 * 270) + (SIDE + 3 * 270 + 1_700),
        ),
        // The confidential transfer's two: two extensions of the mint,
        // and two more a wallet's account can take.
        (
            with_2022(world(), true, &confidential),
            25_500 + SIDE + 2 * 270 + 2 * 125,
        ),
        // The same extension written twice is two.
        (
            with_2022(world(), true, &[quiet[0].clone(), quiet[0].clone()]),
            25_500 + SIDE + 2 * 270,
        ),
    ] {
        for input in [MINT_0, MINT_1] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                assert_eq!(units(&chain, input, mode), declared, "{input}, {mode:?}");
            }
        }
        assert_eq!(
            CpmmPool::at(POOL, &chain).unwrap().compute_units(),
            Some(declared)
        );
        // Opened again, the number is the new state's.
        let again = open(&world()).reopen(&chain).unwrap().unwrap();
        let req = request(MINT_0, 1_000_000, 1);
        assert_eq!(
            again.leg(&req, &chain, &CLOCK).unwrap().compute_units,
            declared
        );
    }
}

// --- the descriptor, and a pool opened again ---------------------------------------

/// **What the descriptor says, the pool does**, on a plain pool, on one
/// that takes its creator's fee and on one with a mint that withholds.
#[test]
fn the_descriptor_and_the_pool_are_one_story() {
    let fee = transfer_fee((0, u64::MAX, 300), (0, u64::MAX, 300));
    for chain in [
        world(),
        with_creator(world(), 2),
        with_2022(world(), true, std::slice::from_ref(&fee)),
    ] {
        let pool = open(&chain);
        for input in [MINT_0, MINT_1] {
            let quoted = ask(&*pool, &chain, input, 1_000_000, Mode::ExactIn).unwrap();
            let req = request(input, 1_000_000, quoted.amount);
            check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK)
                .unwrap_or_else(|why| panic!("{input}: {why}"));
            assert!(pool.quotes_exact_out(&input));
        }
        assert!(pool
            .quote_after(&query(&chain, &CLOCK, MINT_0, 1, Mode::ExactIn))
            .is_none());
    }
}

/// Everything a pool answers, as one string: its pair, its reads, and
/// its quotes and legs each way and in each mode.
fn said(pool: &dyn Pool, chain: &Chain, clock: &Clock) -> String {
    let mut out = format!("{:?} {:?}\n", pool.key(), pool.pair());
    for input in [MINT_0, MINT_1] {
        out += &format!("{:?}\n", pool.reads(&input, Walk::WIDEST, chain));
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            for amount in [1u64, 1_000, 1_000_000, 5_000_000_000] {
                out += &format!(
                    "{:?}\n",
                    pool.quote(&query(chain, clock, input, amount, mode))
                );
            }
            let req = LegReq {
                mode,
                ..request(input, 1_000_000, 1_000)
            };
            out += &format!("{:?}\n", pool.leg(&req, chain, clock));
        }
    }
    out
}

/// **A pool opened again answers as one opened from nothing**, at every
/// state its account can come to: a pool for a pool, in every answer, and
/// a refusal for a refusal.
#[test]
fn a_pool_opened_again_answers_as_one_opened_from_nothing() {
    let fee = transfer_fee((0, u64::MAX, 300), (0, u64::MAX, 300));
    let start = world();
    let first = open(&start);
    let states: Vec<Chain> = vec![
        start.clone(),
        start.clone().patched(&POOL, AT_STATUS, &[4]),
        start
            .clone()
            .patched(&POOL, AT_OPEN_TIME, &u64::MAX.to_le_bytes()),
        with_creator(start.clone(), 0),
        with_creator(start.clone(), 1),
        with_creator(start.clone(), 2),
        start
            .clone()
            .patched(&POOL, AT_FUND_0, &123_456u64.to_le_bytes())
            .patched(&POOL, AT_CREATOR_1, &7_890_123u64.to_le_bytes()),
        start
            .clone()
            .patched(&POOL, AT_PROTOCOL_0, &u64::MAX.to_le_bytes()),
        with_2022(start.clone(), true, std::slice::from_ref(&fee)),
        with_2022(start.clone(), false, &[pausable(true)]),
        with_2022(start.clone(), false, &[]),
        start.clone().patched(&POOL, AT_CONFIG, key(77).as_ref()),
        start.clone().patched(&POOL, AT_VAULT_1, key(78).as_ref()),
        start
            .clone()
            .patched(&POOL, AT_OBSERVATION, key(79).as_ref()),
    ];
    for (n, chain) in states.iter().enumerate() {
        let fresh = MODULE.open(&Candidate::account(POOL), chain).unwrap();
        let again = first.reopen(chain).unwrap().unwrap();
        assert_eq!(
            said(&*again, chain, &CLOCK),
            said(&*fresh, chain, &CLOCK),
            "state {n}"
        );
        // And from any state back to the first.
        let back = again.reopen(&start).unwrap().unwrap();
        assert_eq!(said(&*back, &start, &CLOCK), said(&*first, &start, &CLOCK));
    }
    // A refusal for a refusal.
    for chain in [
        start.clone().without(&POOL),
        start.clone().knowing_absent(POOL),
        start.clone().owned_by(&POOL, TOKEN_PROGRAM),
        start.clone().resized(&POOL, 636),
        start.clone().patched(&POOL, AT_CREATOR_SIDE, &[3]),
        start.clone().patched(&POOL, AT_CREATOR_ON, &[2]),
        start.clone().patched(&POOL, AT_BUMP, &[252]),
        with_2022(start.clone(), true, &[]).without(&MINT_1),
    ] {
        let fresh = MODULE.open(&Candidate::account(POOL), &chain).err();
        assert!(fresh.is_some());
        assert_eq!(first.reopen(&chain).unwrap().err(), fresh);
    }
}

/// **A pool worked out answers as it reads, and reads nothing**
/// ([`check::worked_out`]): with no creator's fee and with one on each
/// side it can be of, at rates that leave no swap, with a vault short of
/// what the pool owes, and with its mints under Token-2022, either side,
/// plain, taxed at two schedules, paused, or calling a program.
#[test]
fn a_pool_worked_out_answers_as_it_reads_and_reads_nothing() {
    let amounts = [1, 1_000_000, 300_000_000, u64::MAX];
    let taxed = transfer_fee((0, u64::MAX, 300), (CLOCK.epoch, 5_000, 100));
    let mut chains = vec![
        world(),
        world().with(CONFIG, PROGRAM, config_account(1_000_000, 0, 0, 0)),
        world().with(
            VAULT_1,
            TOKEN_PROGRAM,
            token_account(MINT_1, OTHER_WALLET, 9),
        ),
        with_2022(with_2022(world(), true, &[]), false, &[]),
        with_2022(
            with_2022(world(), true, std::slice::from_ref(&taxed)),
            false,
            &[pausable(false)],
        ),
        with_2022(world(), true, &[pausable(true)]),
        with_2022(world(), false, &[hook([5; 32])]),
        with_2022(world(), false, &[taxed]),
    ];
    chains.extend((0..3).map(|side| with_creator(world(), side)));
    let mut priced = Vec::new();
    for (n, chain) in chains.iter().enumerate() {
        let pool = open(chain);
        let held = check::worked_out(&*pool, &amounts, chain, &CLOCK)
            .unwrap_or_else(|why| panic!("{n}: {why}"));
        priced.push(held.priced > 0);
    }
    assert_eq!(priced.iter().filter(|p| **p).count(), 7, "{priced:?}");
}
