//! The module, from the outside: a registry's view of it, real accounts of
//! mainnet opened as pools (`data/README.md`), and accounts written by
//! hand where a test needs a state the recorded ones do not have.
//!
//! What a swap pays is `price`'s, tested there. Here the questions are the
//! module's own: which accounts it reads and refuses without, which fees
//! it picks, which instruction it builds for whom, and how little of that
//! it does at each quote.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{
    RENT_SYSVAR, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT,
};
use dad_token::pda;
use dad_token::rent::NoRate;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, Image, Inverse, Kind,
    LegReq, Mode, PinsOutput, Pool, Query, Quoted, Refusal, Registry, Role, SignerBound, Venue,
    VenueId, Walk,
};
use dad_venue_pumpswap::accounts::{Fees, PoolState};
use dad_venue_pumpswap::price::{self, Reserves, Trade};
use dad_venue_pumpswap::program::{
    self, account, instruction, FEE_CONFIG, FEE_PROGRAM, GLOBAL_CONFIG, PROGRAM, USDC_MINT,
    WRAPPED_SOL_MINT_2022,
};
use dad_venue_pumpswap::trade::{self, Amounts, FirstFamily};
use dad_venue_pumpswap::{ACCUMULATOR_LEN, MAYHEM_SUPPLY, MODULE};

const GLOBAL_CONFIG_BYTES: &[u8] = include_bytes!("data/global-config.bin");
const FEE_CONFIG_BYTES: &[u8] = include_bytes!("data/fee-config.bin");
const ROW_ON_CHAIN: &[u8; 96] = include_bytes!("data/swap-row.bin");

/// A migrated pool quoted in a token, with a creator rate of its own.
const TOKEN_POOL: &[u8] = include_bytes!("data/pool-token-quoted.bin");
const TOKEN_POOL_BASE_VAULT: &[u8] = include_bytes!("data/pool-token-quoted-base-vault.bin");
const TOKEN_POOL_QUOTE_VAULT: &[u8] = include_bytes!("data/pool-token-quoted-quote-vault.bin");
const TOKEN_POOL_BASE_MINT: &[u8] = include_bytes!("data/pool-token-quoted-base-mint.bin");
const TOKEN_POOL_QUOTE_MINT: &[u8] = include_bytes!("data/pool-token-quoted-quote-mint.bin");
/// A migrated pool quoted in SOL.
const SOL_POOL: &[u8] = include_bytes!("data/pool-sol-quoted.bin");
const SOL_POOL_BASE_VAULT: &[u8] = include_bytes!("data/pool-sol-quoted-base-vault.bin");
const SOL_POOL_QUOTE_VAULT: &[u8] = include_bytes!("data/pool-sol-quoted-quote-vault.bin");
const SOL_POOL_BASE_MINT: &[u8] = include_bytes!("data/pool-sol-quoted-base-mint.bin");

const fn at(s: &str) -> Address {
    Address::from_str_const(s)
}

const TOKEN_POOL_KEY: Address = at("Cb7ZRgPLhji3Th7htXyKEqbXvNjPpeTvckXuWakBUhXu");
const TOKEN_COIN: Address = at("Hg5Ja55T5wESq4vyFoiVCMeHXtGyVA69X2UHq8hgpump");
const TOKEN_QUOTE: Address = at("pumpCmXqMfrsAkQ5r49WcJnRayYRqmXz6ae8H7H9Dfn");
const TOKEN_BASE_VAULT: Address = at("65w5qCPq6nPMLSzn4ZCK3UYfgtVsXNdZAfUXaD6bT4ci");
const TOKEN_QUOTE_VAULT: Address = at("7BzRkishU6Y7tRDM8Fk1upRDghD6nuZLAQ7JdKLGnCnv");
const SOL_POOL_KEY: Address = at("2eSL31JZrUWq6wrtjbWd5ySeaTCMzb3myNy9keLEeCiL");
const SOL_COIN: Address = at("2xgsMbqnsGRcHNpabViQa5GMKFzbAVX5zvDh6MTVpump");
const SOL_BASE_VAULT: Address = at("D6wysm4HJQsne7BELKtM5MJsWqc1KBctEHgRYd7vst77");
const SOL_QUOTE_VAULT: Address = at("EX3wNLmToK51KPGuwkp57ppnUe175a2Vse3Xrsowz424");

/// The recorded pools' reserves and what moves with every swap, as they
/// were at the slot they were recorded at.
const TOKEN_RESERVES: Reserves = Reserves {
    base: 48_273_569_104_274,
    // The vault's 45,402,134,780,711 and a virtual 585,198,130,556.
    quote: 45_987_332_911_267,
    // The vault less the 2,453,790 and 23,201,759 of fees it holds.
    payable: 45_402_109_125_162,
    vault: 45_402_134_780_711,
};
const SOL_RESERVES: Reserves = Reserves {
    base: 944_798_424_583_531,
    // The vault's 1,053,334,876 and a virtual 17,584,505,428.
    quote: 18_637_840_304,
    payable: 1_053_334_876,
    vault: 1_053_334_876,
};
/// The supply of the coin of the pool quoted in SOL: under the billion it
/// was minted at.
const SOL_COIN_SUPPLY: u64 = 945_083_810_587_926;

const CLOCK: Clock = Clock {
    slot: 469_176_470,
    unix_timestamp: 1_794_600_000,
    epoch: 1_086,
};

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

/// **What a leg on the pool quoted in SOL declares for its swap, besides
/// the tries of the addresses the program derives**, for a buy of a
/// pinned spend, a buy of a pinned output and a sale: the program's own
/// units; the coin moved once, a Token-2022 mint of a metadata pointer
/// and metadata, 2,977 units in its program and one for the 391 bytes of
/// the mint handed to it; and wrapped SOL, 112 units under SPL Token,
/// moved twice by the second family and four times by the first. And
/// what a wallet's account costs left at its costliest, on each transfer
/// from or to it: the coin's, under Token-2022, 269 units where it moves
/// to the trader's account and 326 where it moves from it; wrapped
/// SOL's, under SPL Token, 6 where it moves from the trader's, whose
/// owner can be its delegate; once on the account the swap takes from,
/// for the last transfer, which can clear the delegate, 1 under SPL Token
/// and 8 under Token-2022; and 29 for each of the two accounts, which
/// the program reads. A buy moves the coin to the trader and every
/// transfer of wrapped SOL from it, a sale the coin from it and wrapped
/// SOL once to it.
const COIN_MOVED: u32 = 2_977 + 1;
const SOL_MOVED: u32 = 112;
const COIN_TO_A_WALLET: u32 = 269;
const COIN_FROM_A_WALLET: u32 = 326;
const SOL_FROM_A_WALLET: u32 = 6;
const COIN_CLEARED: u32 = 8;
const SOL_CLEARED: u32 = 1;
const WALLETS_READ: u32 = 2 * 29;
/// What a leg declares for the wallets' accounts: a buy, by how many
/// transfers of wrapped SOL it makes from the trader's, and a sale.
const BUY_WALLETS: [u32; 2] = [
    COIN_TO_A_WALLET + 2 * SOL_FROM_A_WALLET + SOL_CLEARED + WALLETS_READ,
    COIN_TO_A_WALLET + 4 * SOL_FROM_A_WALLET + SOL_CLEARED + WALLETS_READ,
];
const SELL_WALLETS: u32 = COIN_FROM_A_WALLET + COIN_CLEARED + WALLETS_READ;
const SECOND_FAMILY: [u32; 3] = [
    50_567 + COIN_MOVED + 2 * SOL_MOVED + BUY_WALLETS[0],
    48_404 + COIN_MOVED + 2 * SOL_MOVED + BUY_WALLETS[0],
    47_428 + COIN_MOVED + 2 * SOL_MOVED + SELL_WALLETS,
];
const FIRST_FAMILY: [u32; 3] = [
    80_419 + COIN_MOVED + 4 * SOL_MOVED + BUY_WALLETS[1],
    78_961 + COIN_MOVED + 4 * SOL_MOVED + BUY_WALLETS[1],
    73_979 + COIN_MOVED + 4 * SOL_MOVED + SELL_WALLETS,
];

const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);
const PAYER: Address = key(52);

const fn fees(lp: u64, protocol: u64, creator: u64) -> Fees {
    Fees {
        lp,
        protocol,
        creator,
    }
}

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
    fn with(mut self, key: Address, owner: Address, data: &[u8], lamports: u64) -> Chain {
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

/// The `Rent` sysvar at 5,080 lamports a byte.
fn rent_sysvar() -> Vec<u8> {
    let mut d = 5_080u64.to_le_bytes().to_vec();
    d.extend_from_slice(&1.0f64.to_le_bytes());
    d.push(50);
    d
}

/// A mint without extensions.
fn plain_mint(supply: u64) -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[36..44].copy_from_slice(&supply.to_le_bytes());
    d[44] = 6;
    d[45] = 1;
    d
}

/// A Token-2022 mint with these extensions, each a type and its value.
fn mint_with(supply: u64, extensions: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut d = plain_mint(supply);
    d.resize(166, 0);
    d[165] = 1;
    for (kind, value) in extensions {
        d.extend_from_slice(&kind.to_le_bytes());
        d.extend_from_slice(&(value.len() as u16).to_le_bytes());
        d.extend_from_slice(value);
    }
    d
}

/// `Pausable`: an authority and the flag.
fn pausable(paused: bool) -> (u16, Vec<u8>) {
    let mut v = vec![0u8; 33];
    v[32] = u8::from(paused);
    (26, v)
}

/// `TransferHook`: an authority and the program, the zero key for none.
fn hook(program: u8) -> (u16, Vec<u8>) {
    let mut v = vec![0u8; 64];
    v[32..].fill(program);
    (14, v)
}

/// `TransferFeeConfig` at `bps` in both of its schedules.
fn transfer_fee(bps: u16) -> (u16, Vec<u8>) {
    transfer_fee_from(0, bps, bps)
}

/// `TransferFeeConfig` at `older` basis points until `epoch`, and at
/// `newer` from it on.
fn transfer_fee_from(epoch: u64, older: u16, newer: u16) -> (u16, Vec<u8>) {
    let mut v = vec![0u8; 72];
    for (from, bps) in [(0, older), (epoch, newer)] {
        v.extend_from_slice(&from.to_le_bytes());
        v.extend_from_slice(&u64::MAX.to_le_bytes());
        v.extend_from_slice(&bps.to_le_bytes());
    }
    (1, v)
}

/// The program's two configs as mainnet holds them, and the `Rent` sysvar.
fn configs() -> Chain {
    Chain::default()
        .with(GLOBAL_CONFIG, PROGRAM, GLOBAL_CONFIG_BYTES, 1)
        .with(FEE_CONFIG, FEE_PROGRAM, FEE_CONFIG_BYTES, 1)
        .with(RENT_SYSVAR, key(0), &rent_sysvar(), 1)
}

/// The pool quoted in a token, as the chain held all of it.
fn token_chain() -> Chain {
    configs()
        .with(TOKEN_POOL_KEY, PROGRAM, TOKEN_POOL, 5_752_474)
        .with(TOKEN_COIN, TOKEN_2022_PROGRAM, TOKEN_POOL_BASE_MINT, 1)
        .with(TOKEN_QUOTE, TOKEN_2022_PROGRAM, TOKEN_POOL_QUOTE_MINT, 1)
        .with(
            TOKEN_BASE_VAULT,
            TOKEN_2022_PROGRAM,
            TOKEN_POOL_BASE_VAULT,
            1,
        )
        .with(
            TOKEN_QUOTE_VAULT,
            TOKEN_2022_PROGRAM,
            TOKEN_POOL_QUOTE_VAULT,
            1,
        )
}

/// The pool quoted in SOL, as the chain held all of it. Wrapped SOL is a
/// mint of the token program, with no extension to read.
fn sol_chain() -> Chain {
    configs()
        .with(SOL_POOL_KEY, PROGRAM, SOL_POOL, 2_985_840)
        .with(SOL_COIN, TOKEN_2022_PROGRAM, SOL_POOL_BASE_MINT, 1)
        .with(WRAPPED_SOL_MINT, TOKEN_PROGRAM, &plain_mint(0), 1)
        .with(SOL_BASE_VAULT, TOKEN_2022_PROGRAM, SOL_POOL_BASE_VAULT, 1)
        .with(SOL_QUOTE_VAULT, TOKEN_PROGRAM, SOL_POOL_QUOTE_VAULT, 1)
}

fn open(chain: &Chain, pool: Address) -> Arc<dyn Pool> {
    let opened = MODULE
        .open(&Candidate::account(pool), chain)
        .unwrap_or_else(|r| panic!("{r}"));
    chain.asked();
    opened
}

fn refused(chain: &Chain, pool: Address) -> Refusal {
    MODULE
        .open(&Candidate::account(pool), chain)
        .err()
        .expect("the pool opened")
}

fn ask(
    pool: &Arc<dyn Pool>,
    chain: &Chain,
    input: Address,
    amount: u64,
    mode: Mode,
) -> Result<Quoted, Refusal> {
    pool.quote(&Query {
        accounts: chain,
        clock: &CLOCK,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    })
}

fn request(pool: &Arc<dyn Pool>, input: Address, amount_in: u64, amount_out: u64) -> LegReq {
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        input,
        output: pool.pair().other(&input).unwrap().mint,
        amount_in,
        amount_out,
        slippage_bps: 100,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    }
}

fn ata(owner: &Address, token_program: &Address, mint: &Address) -> Address {
    pda::ata(owner, token_program, mint).unwrap()
}

/// What `price` says of `trade`, as a quote in `mint`.
fn priced(reserves: &Reserves, f: Fees, trade: Trade, mint: Address) -> Result<Quoted, Refusal> {
    price::price(reserves, f, trade).map(|p| Quoted {
        amount: p.amount,
        fee_amount: p.fee,
        fee_mint: mint,
        walk_steps: None,
    })
}

// --- the module in a registry ---------------------------------------------------

/// **The row the module declares is the row the chain holds** for this
/// venue in the config of the `swap` program's reference deploy, byte for
/// byte.
#[test]
fn the_declared_row_is_the_row_on_chain() {
    let row = MODULE.row().of(MODULE.info()).unwrap();
    assert_eq!(&row.encode(), ROW_ON_CHAIN);
}

#[test]
fn the_module_registers_and_is_found_by_what_it_declares() {
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    let info = MODULE.info();
    assert_eq!(info.id, VenueId(1));
    for spelling in [
        "PumpSwap",
        "pumpswap",
        "pump-swap",
        "PUMP SWAP",
        "Pumpfun AMM",
        "pump.amm",
    ] {
        assert!(registry.by_name(spelling).is_some(), "{spelling}");
    }
    assert!(registry.by_name("pumpfun").is_none());
    assert!(registry.by_program(&PROGRAM).is_some());
    // The accounts a feed sends: a pool, the two configs.
    let role = |owner: &Address, data: &[u8]| registry.roles(owner, data).next().map(|(_, r)| r);
    assert_eq!(role(&PROGRAM, TOKEN_POOL), Some(Role::Pool));
    assert_eq!(role(&PROGRAM, &TOKEN_POOL[..211]), Some(Role::Pool));
    assert_eq!(role(&PROGRAM, GLOBAL_CONFIG_BYTES), Some(Role::Config));
    assert_eq!(role(&FEE_PROGRAM, FEE_CONFIG_BYTES), Some(Role::Config));
    assert_eq!(role(&FEE_PROGRAM, GLOBAL_CONFIG_BYTES), None);
    assert_eq!(role(&PROGRAM, FEE_CONFIG_BYTES), None);
    assert_eq!(role(&PROGRAM, TOKEN_POOL_BASE_MINT), None);
    assert_eq!(role(&TOKEN_2022_PROGRAM, TOKEN_POOL), None);
}

/// **What the module says of its venue**, spelled out: a registry, a
/// search and an assembler read these and nothing else.
#[test]
fn what_the_module_says_of_its_venue() {
    let info = MODULE.info();
    assert_eq!((info.name, info.label), ("PumpSwap", "PumpSwap"));
    assert_eq!(info.program, PROGRAM);
    assert_eq!(info.image, Image::Upgradeable(10_485_760));
    assert_eq!(
        info.also_loads,
        &[(FEE_PROGRAM, Image::Upgradeable(948_989))]
    );
    assert_eq!(info.kind, Kind::Vaults);
    assert_eq!(info.inverse, Inverse::Closed);
    assert_eq!(
        info.pins_output,
        PinsOutput {
            buy: true,
            sell: false
        }
    );
    assert_eq!(info.signer_bound_output, SignerBound::NEITHER);
    assert_eq!(info.watch.len(), 3);
    assert_eq!(info.watch[0].prefix, &account::POOL);
    assert_eq!(info.watch[1].prefix, &account::GLOBAL_CONFIG);
    assert_eq!(
        (info.watch[2].owner, info.watch[2].prefix),
        (FEE_PROGRAM, &account::FEE_CONFIG[..])
    );
    assert!(info.watch.iter().all(|watch| watch.len.is_none()));
    let builds: Vec<(Address, u64)> = info
        .proved
        .iter()
        .map(|build| (build.program, build.deployed_slot))
        .collect();
    // The builds the cases ran before they were recorded again stay named;
    // the last is the build of 04-12, which the cases run.
    assert_eq!(
        builds,
        [
            (PROGRAM, 458_921_517),
            (FEE_PROGRAM, 456_132_171),
            (PROGRAM, 471_854_493),
            (FEE_PROGRAM, 471_854_409),
            (PROGRAM, 477_469_907)
        ]
    );
    assert_eq!(info.proved[0].sha256[..4], [0x51, 0xa5, 0xf6, 0xa7]);
    assert_eq!(info.proved[1].sha256[..4], [0x5b, 0x6c, 0xed, 0xa5]);
    assert_eq!(info.proved[2].sha256[..4], [0x1e, 0x34, 0xf8, 0x39]);
    assert_eq!(info.proved[3].sha256[..4], [0xa2, 0xf8, 0xff, 0xec]);
    assert_eq!(info.proved[4].sha256[..4], [0x74, 0xdb, 0x8c, 0x46]);
    // The row: the whole of a route's slack, an impact bound of five
    // percent, and the three instructions whose second amount is a
    // minimum, the first family's with its last byte clear.
    let row = MODULE.row();
    assert_eq!((row.max_slack_bps, row.max_impact_bps), (10_000, 500));
    let rules: Vec<([u8; 8], u16, u16, u8, u8)> = row
        .rules
        .iter()
        .map(|r| (r.disc, r.data_len, r.min_off, r.zero_off, r.zero_len))
        .collect();
    assert_eq!(
        rules,
        [
            (instruction::BUY_EXACT_QUOTE_IN_V2, 24, 16, 0, 0),
            (instruction::SELL_V2, 24, 16, 0, 0),
            (instruction::BUY_EXACT_QUOTE_IN, 25, 16, 24, 1),
        ]
    );
}

// --- finding and opening a pool ---------------------------------------------------

/// **The pools a coin's curve can migrate into, from the coin alone**:
/// the one quoted in SOL and the one quoted in USDC, neither of which has
/// to exist. For the recorded coin the first is where the chain holds its
/// pool.
#[test]
fn the_pools_of_a_coin_are_derived_from_it() {
    assert_eq!(
        MODULE.derive(&SOL_COIN),
        vec![
            Candidate::of_mint(SOL_POOL_KEY, SOL_COIN),
            Candidate::of_mint(
                program::canonical_pool(&SOL_COIN, &USDC_MINT).unwrap(),
                SOL_COIN
            ),
        ]
    );
    // A pool found that way opens as the pool found by its address, and
    // only for the coin it was derived from.
    let chain = sol_chain();
    let found = MODULE.derive(&SOL_COIN)[0];
    assert_eq!(MODULE.open(&found, &chain).unwrap().key(), SOL_POOL_KEY);
    assert_eq!(
        MODULE
            .open(&Candidate::of_mint(SOL_POOL_KEY, WRAPPED_SOL_MINT), &chain)
            .err(),
        Some(Refusal::Degenerate("the pool is not this mint's"))
    );
    // The second candidate is an address nobody holds.
    let other = MODULE.derive(&SOL_COIN)[1];
    assert_eq!(
        MODULE.open(&other, &chain).err(),
        Some(Refusal::NotHeld(other.pool))
    );
    // A coin quoted in another token is derived with that token.
    assert_eq!(
        program::canonical_pool(&TOKEN_COIN, &TOKEN_QUOTE),
        Some(TOKEN_POOL_KEY)
    );
    assert!(MODULE
        .derive(&TOKEN_COIN)
        .iter()
        .all(|candidate| candidate.pool != TOKEN_POOL_KEY));
}

/// **A curve quoted in another token migrates into the pool of that
/// quote**, which the coin alone does not derive: a mainnet coin whose
/// curve is quoted in a token, and the PumpSwap pool it migrated into
/// (index 0).
/// The router took the pair as migrating for 1,500 slots after every
/// restart, its successor unknown: the pool a stop is measured against is
/// named by the coin and the curve's quote. Nothing for SOL or USDC, which
/// [`Venue::derive`] names, nor for the coin itself.
///
/// Red: no successor for a curve quoted in another token.
#[test]
fn a_curve_quoted_in_another_token_migrates_into_the_pool_of_that_quote() {
    let coin = Address::from_str_const("4jfRNGVvZCCe98hWLPtizGxMAGrCDCVgLzdBHgM2pump");
    let quote = Address::from_str_const("Xs3eBt7uRfJX8QUs4suhyU8p2M6DoUDrJyWBa8LLZsg");
    let pool = Address::from_str_const("CmNhLREBrAe4h5AjXqmq9uYgX4nAcoGwiwA9GSdLpuL6");
    assert!(MODULE.derive(&coin).iter().all(|c| c.pool != pool));
    assert_eq!(
        MODULE.successors_in(&coin, &quote),
        vec![Candidate::of_mint(pool, coin)]
    );
    assert_eq!(
        MODULE.successors_in(&TOKEN_COIN, &TOKEN_QUOTE),
        vec![Candidate::of_mint(TOKEN_POOL_KEY, TOKEN_COIN)]
    );
    for other in [WRAPPED_SOL_MINT, USDC_MINT, coin] {
        assert!(MODULE.successors_in(&coin, &other).is_empty());
    }
}

/// A pool of mainnet, quoted in a token: each side lives under the program
/// that owns its mint, neither side is native, its vaults are the ones its
/// account names, and it trades with the second family.
#[test]
fn a_real_pool_opens_from_its_account() {
    let chain = token_chain();
    let pool = MODULE
        .open(&Candidate::account(TOKEN_POOL_KEY), &chain)
        .unwrap();
    // What opening reads: the pool, its two mints, the program's config.
    assert_eq!(
        chain.asked(),
        [TOKEN_POOL_KEY, TOKEN_COIN, TOKEN_QUOTE, GLOBAL_CONFIG]
    );
    assert_eq!(pool.key(), TOKEN_POOL_KEY);
    let pair = pool.pair();
    assert_eq!((pair.base.mint, pair.quote.mint), (TOKEN_COIN, TOKEN_QUOTE));
    assert_eq!(pair.base.token_program, TOKEN_2022_PROGRAM);
    assert_eq!(pair.quote.token_program, TOKEN_2022_PROGRAM);
    assert!(!pair.base.native && !pair.quote.native);
    assert!(std::ptr::eq(pool.info(), MODULE.info()));
    // The quote is a mint with a transfer hook, armed or not: it is read
    // again at every quote. The pool has a rate of its own: the config
    // says whether it stands.
    assert_eq!(
        pool.reads(&TOKEN_QUOTE, Walk::WIDEST, &chain),
        vec![
            GLOBAL_CONFIG,
            TOKEN_BASE_VAULT,
            TOKEN_QUOTE_VAULT,
            TOKEN_QUOTE,
            FEE_CONFIG,
            RENT_SYSVAR
        ]
    );
    assert!(pool.quotes_exact_out(&TOKEN_QUOTE));
    assert!(!pool.quotes_exact_out(&TOKEN_COIN));

    // Quoted in SOL: the wrapped mint, under the token program, and not
    // native: the pool takes and pays wrapped SOL. The base mint is read
    // for its supply.
    let chain = sol_chain();
    let pool = open(&chain, SOL_POOL_KEY);
    let pair = pool.pair();
    assert_eq!(
        (pair.base.mint, pair.quote.mint),
        (SOL_COIN, WRAPPED_SOL_MINT)
    );
    assert_eq!(
        (pair.base.token_program, pair.quote.token_program),
        (TOKEN_2022_PROGRAM, TOKEN_PROGRAM)
    );
    assert!(!pair.quote.native);
    assert_eq!(
        pool.reads(&SOL_COIN, Walk::WIDEST, &chain),
        vec![
            GLOBAL_CONFIG,
            SOL_BASE_VAULT,
            SOL_QUOTE_VAULT,
            FEE_CONFIG,
            SOL_COIN,
            RENT_SYSVAR
        ]
    );
}

/// What a pool is opened from must be held, be the program's, and read:
/// each missing or wrong piece is refused for what it is.
#[test]
fn a_pool_is_opened_only_from_what_reads_as_one() {
    let chain = token_chain();
    for missing in [TOKEN_POOL_KEY, TOKEN_COIN, TOKEN_QUOTE, GLOBAL_CONFIG] {
        assert_eq!(
            refused(&chain.clone().without(&missing), TOKEN_POOL_KEY),
            Refusal::NotHeld(missing)
        );
        assert_eq!(
            refused(&chain.clone().knowing_absent(missing), TOKEN_POOL_KEY),
            Refusal::Absent(missing)
        );
    }
    let degenerate = |chain: Chain| match refused(&chain, TOKEN_POOL_KEY) {
        Refusal::Degenerate(why) => why,
        other => panic!("{other}"),
    };
    // The same bytes under another owner are not a pool, nor a config.
    assert_eq!(
        degenerate(chain.clone().owned_by(&TOKEN_POOL_KEY, FEE_PROGRAM)),
        "the account is not owned by the expected program"
    );
    assert_eq!(
        degenerate(chain.clone().owned_by(&GLOBAL_CONFIG, FEE_PROGRAM)),
        "the account is not owned by the expected program"
    );
    // Another account of the program, a pool cut short, a config that is
    // none.
    assert_eq!(
        degenerate(
            chain
                .clone()
                .with(TOKEN_POOL_KEY, PROGRAM, GLOBAL_CONFIG_BYTES, 1)
        ),
        "the account is not a pool"
    );
    assert_eq!(
        degenerate(
            chain
                .clone()
                .with(TOKEN_POOL_KEY, PROGRAM, &TOKEN_POOL[..210], 1)
        ),
        "the account is not a pool"
    );
    assert_eq!(
        degenerate(chain.clone().with(GLOBAL_CONFIG, PROGRAM, TOKEN_POOL, 1)),
        "the GlobalConfig account does not read"
    );
    // A mint that is nobody's token, on either side.
    for mint in [TOKEN_COIN, TOKEN_QUOTE] {
        assert_eq!(
            degenerate(chain.clone().owned_by(&mint, SYSTEM_PROGRAM)),
            "the mint is not a token program's"
        );
    }
    // A mint whose extensions do not read cannot be said to move.
    let cut = &TOKEN_POOL_QUOTE_MINT[..TOKEN_POOL_QUOTE_MINT.len() - 200];
    assert_eq!(
        degenerate(chain.clone().with(TOKEN_QUOTE, TOKEN_2022_PROGRAM, cut, 1)),
        "the mint's extensions do not fit its account"
    );
    // A pool whose two mints are one.
    assert_eq!(
        degenerate(
            chain
                .clone()
                .patched(&TOKEN_POOL_KEY, 75, TOKEN_COIN.as_ref())
        ),
        "the pool's two mints are one"
    );
    // A coin that pays cashback with no coin creator is not opened: the
    // program takes none of the lists the module has for such a coin.
    let no_creator =
        chain
            .clone()
            .patched(&TOKEN_POOL_KEY, 244, &[1])
            .patched(&TOKEN_POOL_KEY, 211, &[0; 32]);
    assert_eq!(
        refused(&no_creator, TOKEN_POOL_KEY),
        Refusal::Unsupported("a coin that pays cashback with no coin creator")
    );
    // With either of the two alone it opens.
    open(
        &chain.clone().patched(&TOKEN_POOL_KEY, 244, &[1]),
        TOKEN_POOL_KEY,
    );
    open(
        &chain.clone().patched(&TOKEN_POOL_KEY, 211, &[0; 32]),
        TOKEN_POOL_KEY,
    );
}

// --- a quote ----------------------------------------------------------------------

/// The real pool quoted in a token trades at the fee program's row for
/// such a quote, 20 and 5 basis points, and at its own creator rate of
/// 100; a quote is `price` on its vaults and its virtual reserve at those
/// fees, and its numbers are the ones an independent count gives.
#[test]
fn a_real_pool_is_quoted_on_its_reserves_at_its_own_creator_rate() {
    let chain = token_chain();
    let pool = open(&chain, TOKEN_POOL_KEY);
    let own = fees(20, 5, 100);
    for (input, amount, mode, trade, expected) in [
        (
            TOKEN_QUOTE,
            5_000_000,
            Mode::ExactIn,
            Trade::BuyExactIn(5_000_000),
            (5_183_771, 61_730),
        ),
        (
            TOKEN_QUOTE,
            1_000_000_000,
            Mode::ExactIn,
            Trade::BuyExactIn(1_000_000_000),
            (1_036_732_770, 12_345_681),
        ),
        (
            TOKEN_QUOTE,
            7_000_000_000,
            Mode::ExactOut,
            Trade::BuyExactOut(7_000_000_000),
            (6_752_815_213, 83_368_091),
        ),
        (
            TOKEN_COIN,
            3_000_000_000,
            Mode::ExactIn,
            Trade::Sell(3_000_000_000),
            (2_822_020_623, 35_721_782),
        ),
    ] {
        let quoted = ask(&pool, &chain, input, amount, mode);
        assert_eq!(
            quoted,
            priced(&TOKEN_RESERVES, own, trade, TOKEN_QUOTE),
            "{input} {amount} {mode:?}"
        );
        let quoted = quoted.unwrap();
        assert_eq!((quoted.amount, quoted.fee_amount), expected);
        assert_eq!(quoted.fee_mint, TOKEN_QUOTE);
        assert_eq!(quoted.walk_steps, None);
    }
    // What a quote of this pool reads, each account once: its vaults, its
    // quote mint, the fee config, and the program's config for the switch
    // of its own rate.
    chain.asked();
    ask(&pool, &chain, TOKEN_QUOTE, 5_000_000, Mode::ExactIn).unwrap();
    assert_eq!(
        chain.asked(),
        [
            GLOBAL_CONFIG,
            TOKEN_BASE_VAULT,
            TOKEN_QUOTE_VAULT,
            TOKEN_QUOTE,
            FEE_CONFIG
        ]
    );
}

/// The real pool quoted in SOL: its market cap, on its effective reserve
/// and on its coin's own supply, is 18.6 SOL, in the first tier of the
/// table: 2, 93 and 30 basis points. Written to hold more, the same pool
/// is charged the row of the tier it reaches.
#[test]
fn a_real_pool_is_charged_the_tier_of_its_market_cap() {
    let chain = sol_chain();
    let pool = open(&chain, SOL_POOL_KEY);
    assert_eq!(
        price::market_cap(&SOL_RESERVES, SOL_COIN_SUPPLY),
        Some(18_643_470_053)
    );
    let first = fees(2, 93, 30);
    for (input, amount, mode, trade, expected) in [
        (
            WRAPPED_SOL_MINT,
            5_000_000,
            Mode::ExactIn,
            Trade::BuyExactIn(5_000_000),
            (250_266_863_260, 61_729),
        ),
        (
            WRAPPED_SOL_MINT,
            7_000_000_000,
            Mode::ExactOut,
            Trade::BuyExactOut(7_000_000_000),
            (139_817, 1_728),
        ),
        (
            SOL_COIN,
            3_000_000_000,
            Mode::ExactIn,
            Trade::Sell(3_000_000_000),
            (58_439, 741),
        ),
    ] {
        let quoted = ask(&pool, &chain, input, amount, mode);
        assert_eq!(
            quoted,
            priced(&SOL_RESERVES, first, trade, WRAPPED_SOL_MINT),
            "{input} {amount} {mode:?}"
        );
        let quoted = quoted.unwrap();
        assert_eq!((quoted.amount, quoted.fee_amount), expected);
    }
    // The reads of one quote: the two vaults, the fee config, the coin's
    // mint. Four accounts, and the program's config is not one of them.
    chain.asked();
    ask(&pool, &chain, SOL_COIN, 3_000_000_000, Mode::ExactIn).unwrap();
    assert_eq!(
        chain.asked(),
        [
            GLOBAL_CONFIG,
            SOL_BASE_VAULT,
            SOL_QUOTE_VAULT,
            FEE_CONFIG,
            SOL_COIN
        ]
    );

    // The base vault holding the coin's whole supply, the market cap is
    // the effective reserve: one lamport under 420 SOL is the first tier,
    // 420 SOL the second.
    let virtual_quote = 17_584_505_428u64;
    for (effective, row) in [
        (419_999_999_999u64, fees(2, 93, 30)),
        (420_000_000_000, fees(20, 5, 95)),
        (1_469_999_999_999, fees(20, 5, 95)),
        (1_470_000_000_000, fees(20, 5, 90)),
    ] {
        let chain = sol_chain()
            .patched(&SOL_BASE_VAULT, 64, &SOL_COIN_SUPPLY.to_le_bytes())
            .patched(
                &SOL_QUOTE_VAULT,
                64,
                &(effective - virtual_quote).to_le_bytes(),
            );
        let reserves = Reserves {
            base: SOL_COIN_SUPPLY,
            quote: effective,
            payable: effective - virtual_quote,
            vault: effective - virtual_quote,
        };
        assert_eq!(
            ask(
                &pool,
                &chain,
                WRAPPED_SOL_MINT,
                1_000_000_000,
                Mode::ExactIn
            ),
            priced(
                &reserves,
                row,
                Trade::BuyExactIn(1_000_000_000),
                WRAPPED_SOL_MINT
            ),
            "{effective}"
        );
    }
    // The supply is the mint's as the caller holds it now: burnt down to
    // a tenth, the same reserves are a tenth of the market cap.
    let burnt = sol_chain()
        .patched(&SOL_BASE_VAULT, 64, &SOL_COIN_SUPPLY.to_le_bytes())
        .patched(
            &SOL_QUOTE_VAULT,
            64,
            &(4_200_000_000_000 - virtual_quote).to_le_bytes(),
        );
    let reserves = Reserves {
        base: SOL_COIN_SUPPLY,
        quote: 4_200_000_000_000,
        payable: 4_200_000_000_000 - virtual_quote,
        vault: 4_200_000_000_000 - virtual_quote,
    };
    let at_supply = |supply: u64, row: Fees| {
        let chain = burnt.clone().patched(&SOL_COIN, 36, &supply.to_le_bytes());
        assert_eq!(
            ask(
                &pool,
                &chain,
                WRAPPED_SOL_MINT,
                1_000_000_000,
                Mode::ExactIn
            ),
            priced(
                &reserves,
                row,
                Trade::BuyExactIn(1_000_000_000),
                WRAPPED_SOL_MINT
            ),
            "{supply}"
        );
    };
    at_supply(SOL_COIN_SUPPLY, fees(20, 5, 80));
    at_supply(SOL_COIN_SUPPLY / 10, fees(2, 93, 30));
}

/// A mayhem pool's market cap is on a supply of a billion coins whatever
/// its mint holds, and its mint is not read.
#[test]
fn a_mayhem_pool_is_tiered_on_a_billion_coins() {
    let chain = sol_chain().patched(&SOL_POOL_KEY, 243, &[1]);
    let pool = open(&chain, SOL_POOL_KEY);
    assert_eq!(MAYHEM_SUPPLY, 1_000_000_000_000_000);
    // 18.6 SOL of effective reserve against 944.8 million coins of a
    // billion: 19.7 SOL, the first tier, as on the coin's own supply.
    assert_eq!(
        price::market_cap(&SOL_RESERVES, MAYHEM_SUPPLY),
        Some(19_726_790_201)
    );
    let quoted = ask(&pool, &chain, WRAPPED_SOL_MINT, 5_000_000, Mode::ExactIn);
    assert_eq!(
        quoted,
        priced(
            &SOL_RESERVES,
            fees(2, 93, 30),
            Trade::BuyExactIn(5_000_000),
            WRAPPED_SOL_MINT
        )
    );
    chain.asked();
    ask(&pool, &chain, WRAPPED_SOL_MINT, 5_000_000, Mode::ExactIn).unwrap();
    assert_eq!(
        chain.asked(),
        [GLOBAL_CONFIG, SOL_BASE_VAULT, SOL_QUOTE_VAULT, FEE_CONFIG]
    );
    assert!(!pool
        .reads(&SOL_COIN, Walk::WIDEST, &chain)
        .contains(&SOL_COIN));
    // On a billion coins the threshold is met by another reserve than on
    // the coin's own supply: 420 SOL of effective reserve against the
    // whole of the coin's supply is 444 SOL on a billion.
    let virtual_quote = 17_584_505_428u64;
    let effective = 400_000_000_000u64;
    let written = chain
        .clone()
        .patched(&SOL_BASE_VAULT, 64, &SOL_COIN_SUPPLY.to_le_bytes())
        .patched(
            &SOL_QUOTE_VAULT,
            64,
            &(effective - virtual_quote).to_le_bytes(),
        );
    let reserves = Reserves {
        base: SOL_COIN_SUPPLY,
        quote: effective,
        payable: effective - virtual_quote,
        vault: effective - virtual_quote,
    };
    assert_eq!(
        ask(
            &pool,
            &written,
            WRAPPED_SOL_MINT,
            1_000_000_000,
            Mode::ExactIn
        ),
        priced(
            &reserves,
            fees(20, 5, 95),
            Trade::BuyExactIn(1_000_000_000),
            WRAPPED_SOL_MINT
        )
    );
    let plain = open(&sol_chain(), SOL_POOL_KEY);
    assert_eq!(
        ask(
            &plain,
            &written,
            WRAPPED_SOL_MINT,
            1_000_000_000,
            Mode::ExactIn
        ),
        priced(
            &reserves,
            fees(2, 93, 30),
            Trade::BuyExactIn(1_000_000_000),
            WRAPPED_SOL_MINT
        )
    );
}

/// **Which row, and which creator rate.** A pool no migration made is
/// charged the flat row whatever it is quoted in; a migrated one by its
/// quote; the creator share is the pool's own rate where the config lets
/// it stand, the row's otherwise, and nothing on a pool with no coin
/// creator.
#[test]
fn a_pool_is_charged_by_who_made_it_its_quote_and_its_creator() {
    let buy = |chain: &Chain, pool_key: Address, quote: Address| {
        let pool = open(chain, pool_key);
        ask(&pool, chain, quote, 1_000_000_000, Mode::ExactIn)
    };
    let at = |reserves: &Reserves, row: Fees, quote: Address| {
        priced(reserves, row, Trade::BuyExactIn(1_000_000_000), quote)
    };
    // The pool's own rate, and the switch of the config written off: the
    // row's five basis points.
    let chain = token_chain();
    assert_eq!(
        buy(&chain, TOKEN_POOL_KEY, TOKEN_QUOTE),
        at(&TOKEN_RESERVES, fees(20, 5, 100), TOKEN_QUOTE)
    );
    let off = chain.clone().patched(&GLOBAL_CONFIG, 940, &[0]);
    assert_eq!(
        buy(&off, TOKEN_POOL_KEY, TOKEN_QUOTE),
        at(&TOKEN_RESERVES, fees(20, 5, 5), TOKEN_QUOTE)
    );
    // A config from before the switch has it off.
    let before = chain
        .clone()
        .with(GLOBAL_CONFIG, PROGRAM, &GLOBAL_CONFIG_BYTES[..940], 1);
    assert_eq!(
        buy(&before, TOKEN_POOL_KEY, TOKEN_QUOTE),
        at(&TOKEN_RESERVES, fees(20, 5, 5), TOKEN_QUOTE)
    );
    // No rate of its own: the row's, whatever the switch says.
    let none = chain.clone().patched(&TOKEN_POOL_KEY, 261, &[0; 8]);
    for switch in [1u8, 0] {
        assert_eq!(
            buy(
                &none.clone().patched(&GLOBAL_CONFIG, 940, &[switch]),
                TOKEN_POOL_KEY,
                TOKEN_QUOTE
            ),
            at(&TOKEN_RESERVES, fees(20, 5, 5), TOKEN_QUOTE)
        );
    }
    // A rate of its own and no coin creator: no creator share at all,
    // whatever the switch says.
    let orphan = chain.clone().patched(&TOKEN_POOL_KEY, 211, &[0; 32]);
    for switch in [1u8, 0] {
        assert_eq!(
            buy(
                &orphan.clone().patched(&GLOBAL_CONFIG, 940, &[switch]),
                TOKEN_POOL_KEY,
                TOKEN_QUOTE
            ),
            at(&TOKEN_RESERVES, fees(20, 5, 0), TOKEN_QUOTE)
        );
    }
    // Every quote reads the config: where the caller does not hold it,
    // the quote names it.
    let pool = open(&chain, TOKEN_POOL_KEY);
    assert_eq!(
        ask(
            &pool,
            &chain.clone().without(&GLOBAL_CONFIG),
            TOKEN_QUOTE,
            1_000_000_000,
            Mode::ExactIn
        ),
        Err(Refusal::NotHeld(GLOBAL_CONFIG))
    );
    assert_eq!(
        ask(
            &pool,
            &chain.clone().with(GLOBAL_CONFIG, PROGRAM, TOKEN_POOL, 1),
            TOKEN_QUOTE,
            1_000_000_000,
            Mode::ExactIn
        ),
        Err(Refusal::Degenerate(
            "the GlobalConfig account does not read"
        ))
    );
    assert!(matches!(
        ask(
            &pool,
            &chain.clone().owned_by(&GLOBAL_CONFIG, FEE_PROGRAM),
            TOKEN_QUOTE,
            1_000_000_000,
            Mode::ExactIn
        ),
        Err(Refusal::Degenerate(_))
    ));

    // The same pool created by anybody else: the flat row, 25 and 5, with
    // no creator share in it; and its own rate still stands.
    let foreign = chain.clone().patched(&TOKEN_POOL_KEY, 11, &[9; 32]);
    assert_eq!(
        buy(&foreign, TOKEN_POOL_KEY, TOKEN_QUOTE),
        at(&TOKEN_RESERVES, fees(25, 5, 100), TOKEN_QUOTE)
    );
    let foreign = foreign.patched(&TOKEN_POOL_KEY, 261, &[0; 8]);
    assert_eq!(
        buy(&foreign, TOKEN_POOL_KEY, TOKEN_QUOTE),
        at(&TOKEN_RESERVES, fees(25, 5, 0), TOKEN_QUOTE)
    );
    // The pool quoted in SOL, created by anybody else: flat too, and its
    // coin's supply is not read.
    let foreign = sol_chain().patched(&SOL_POOL_KEY, 11, &[9; 32]);
    let pool = open(&foreign, SOL_POOL_KEY);
    assert_eq!(
        ask(
            &pool,
            &foreign.clone().without(&SOL_COIN),
            WRAPPED_SOL_MINT,
            1_000_000_000,
            Mode::ExactIn
        ),
        at(&SOL_RESERVES, fees(25, 5, 0), WRAPPED_SOL_MINT)
    );
    // The row of the other quotes never set: the flat row.
    let unset = chain.clone().patched(&FEE_CONFIG, 2_073, &[0; 24]);
    assert_eq!(
        buy(&unset, TOKEN_POOL_KEY, TOKEN_QUOTE),
        at(&TOKEN_RESERVES, fees(25, 5, 100), TOKEN_QUOTE)
    );
}

/// The refusals of a quote, each for its own reason, in the order the
/// module meets them.
#[test]
fn a_quote_is_refused_for_what_is_wrong_first() {
    let chain = sol_chain();
    let pool = open(&chain, SOL_POOL_KEY);
    let quote = |chain: &Chain, input: Address, amount: u64, mode: Mode| {
        ask(&pool, chain, input, amount, mode)
    };
    let buy = |chain: &Chain| quote(chain, WRAPPED_SOL_MINT, 1_000_000, Mode::ExactIn);
    // Zero is no swap, whatever else is asked, and nothing is read.
    for (input, mode) in [
        (WRAPPED_SOL_MINT, Mode::ExactIn),
        (SOL_COIN, Mode::ExactOut),
        (key(9), Mode::ExactOut),
    ] {
        assert_eq!(
            quote(&chain, input, 0, mode),
            Err(Refusal::Degenerate("zero amount"))
        );
    }
    // A mint that is not the pool's; a sale with its output pinned.
    assert_eq!(
        quote(&chain, key(9), 1, Mode::ExactIn),
        Err(Refusal::NotThePool)
    );
    assert_eq!(
        quote(&chain, SOL_COIN, 1, Mode::ExactOut),
        Err(Refusal::Unsupported(
            "no instruction pins the output of a sale"
        ))
    );
    assert!(chain.asked().is_empty());
    // An account not held is named, and one the chain does not have.
    for missing in [SOL_BASE_VAULT, SOL_QUOTE_VAULT, FEE_CONFIG, SOL_COIN] {
        assert_eq!(
            buy(&chain.clone().without(&missing)),
            Err(Refusal::NotHeld(missing))
        );
        assert_eq!(
            buy(&chain.clone().knowing_absent(missing)),
            Err(Refusal::Absent(missing))
        );
    }
    // The base vault is asked before the quote vault, and the vaults
    // before the fee config.
    assert_eq!(
        buy(&chain
            .clone()
            .without(&SOL_QUOTE_VAULT)
            .without(&SOL_BASE_VAULT)),
        Err(Refusal::NotHeld(SOL_BASE_VAULT))
    );
    assert_eq!(
        buy(&chain.clone().without(&FEE_CONFIG).without(&SOL_QUOTE_VAULT)),
        Err(Refusal::NotHeld(SOL_QUOTE_VAULT))
    );
    let degenerate = |chain: Chain| match buy(&chain) {
        Err(Refusal::Degenerate(why)) => why,
        other => panic!("{other:?}"),
    };
    // A vault that is no token account, or of another mint.
    assert_eq!(
        degenerate(chain.clone().owned_by(&SOL_BASE_VAULT, PROGRAM)),
        "the account is not a token account"
    );
    for (vault, mint) in [
        (SOL_BASE_VAULT, WRAPPED_SOL_MINT),
        (SOL_QUOTE_VAULT, SOL_COIN),
    ] {
        assert_eq!(
            degenerate(chain.clone().patched(&vault, 0, mint.as_ref())),
            "a vault of the pool is of another mint"
        );
    }
    // A vault that is frozen moves nothing.
    for vault in [SOL_BASE_VAULT, SOL_QUOTE_VAULT] {
        assert_eq!(
            buy(&chain.clone().patched(&vault, 108, &[2])),
            Err(Refusal::Inactive("a vault of the pool is frozen"))
        );
    }
    // A side with nothing in it has no depth: the base, and the effective
    // quote where the vault holds what the virtual reserve takes back.
    assert_eq!(
        buy(&chain.clone().patched(&SOL_BASE_VAULT, 64, &[0; 8])),
        Err(Refusal::NoDepth)
    );
    // An empty side is said before the fee config is asked for.
    assert_eq!(
        buy(&chain
            .clone()
            .patched(&SOL_BASE_VAULT, 64, &[0; 8])
            .without(&FEE_CONFIG)),
        Err(Refusal::NoDepth)
    );
    // One atom of base is a side that is not empty: on a pool whose vault
    // pays it, the sale of an atom is priced.
    let one = token_chain().patched(&TOKEN_BASE_VAULT, 64, &1u64.to_le_bytes());
    let token_pool = open(&one, TOKEN_POOL_KEY);
    assert_eq!(
        ask(&token_pool, &one, TOKEN_COIN, 1, Mode::ExactIn),
        priced(
            &Reserves {
                base: 1,
                ..TOKEN_RESERVES
            },
            fees(20, 5, 100),
            Trade::Sell(1),
            TOKEN_QUOTE
        )
    );
    assert!(ask(&token_pool, &one, TOKEN_COIN, 1, Mode::ExactIn).is_ok());
    // The fee config: another program's, bytes that are none, a table
    // with no row.
    assert_eq!(
        degenerate(chain.clone().owned_by(&FEE_CONFIG, PROGRAM)),
        "the account is not owned by the expected program"
    );
    assert_eq!(
        degenerate(
            chain
                .clone()
                .with(FEE_CONFIG, FEE_PROGRAM, GLOBAL_CONFIG_BYTES, 1)
        ),
        "the fee config does not read"
    );
    assert_eq!(
        degenerate(chain.clone().patched(&FEE_CONFIG, 65, &[0; 4])),
        "the fee config has no row for the pool"
    );
    // The coin's mint, for its supply: another owner than it was opened
    // with, or bytes that are no mint.
    assert_eq!(
        degenerate(chain.clone().owned_by(&SOL_COIN, TOKEN_PROGRAM)),
        "the account is not owned by the expected program"
    );
    assert_eq!(
        degenerate(chain.clone().patched(&SOL_COIN, 45, &[0])),
        "the account is not a mint"
    );
}

/// **The effective reserve is the vault and the pool's virtual reserve,
/// signed**, and what a sale is paid out of is the vault less the fees it
/// holds: pools written with each.
#[test]
fn the_reserves_are_the_vaults_the_virtual_part_and_the_fees_held() {
    let with = |virtual_quote: i128, protocol_fees: u64, creator_fees: u64, vault: u64| {
        let chain = sol_chain()
            .patched(&SOL_POOL_KEY, 245, &virtual_quote.to_le_bytes())
            .patched(&SOL_POOL_KEY, 271, &protocol_fees.to_le_bytes())
            .patched(&SOL_POOL_KEY, 279, &creator_fees.to_le_bytes())
            .patched(&SOL_QUOTE_VAULT, 64, &vault.to_le_bytes());
        let pool = open(&chain, SOL_POOL_KEY);
        (chain, pool)
    };
    let base = SOL_RESERVES.base;
    let row = fees(2, 93, 30);
    // A virtual reserve below zero: the fees the vault holds, taken off.
    let (chain, pool) = with(-3_000_000, 1_000_000, 2_000_000, 10_000_000_000);
    let reserves = Reserves {
        base,
        quote: 9_997_000_000,
        payable: 9_997_000_000,
        vault: 10_000_000_000,
    };
    for (input, trade) in [
        (WRAPPED_SOL_MINT, Trade::BuyExactIn(70_000_000)),
        (SOL_COIN, Trade::Sell(70_000_000_000_000)),
    ] {
        let amount = match trade {
            Trade::BuyExactIn(x) | Trade::Sell(x) | Trade::BuyExactOut(x) => x,
        };
        assert_eq!(
            ask(&pool, &chain, input, amount, Mode::ExactIn),
            priced(&reserves, row, trade, WRAPPED_SOL_MINT)
        );
    }
    // The largest sale the vault pays, and one atom of base past it. The
    // pool prices on 30 SOL and holds 10, of which 3,000,000 lamports are
    // fees: what leaves the vault must fit in 9,997,000,000.
    let (chain, pool) = with(20_000_000_000, 1_000_000, 2_000_000, 10_000_000_000);
    let reserves = Reserves {
        base,
        quote: 30_000_000_000,
        payable: 9_997_000_000,
        vault: 10_000_000_000,
    };
    let sale = |sold: u64| ask(&pool, &chain, SOL_COIN, sold, Mode::ExactIn);
    let (mut yes, mut no) = (1u64, u64::MAX / 4);
    while no - yes > 1 {
        let middle = yes + (no - yes) / 2;
        if sale(middle).is_ok() {
            yes = middle;
        } else {
            no = middle;
        }
    }
    assert_eq!(sale(no), Err(Refusal::NoDepth));
    assert_eq!(
        sale(yes),
        priced(&reserves, row, Trade::Sell(yes), WRAPPED_SOL_MINT)
    );
    // Without the fees held the edge is further: they are not the pool's
    // to pay with.
    let (chain, pool) = with(20_000_000_000, 0, 0, 10_000_000_000);
    assert!(ask(&pool, &chain, SOL_COIN, no, Mode::ExactIn).is_ok());
    // Each of the two fees counts, and more fees than the vault holds
    // leave nothing to pay with.
    for (protocol_fees, creator_fees) in [(3_000_000, 0), (0, 3_000_000)] {
        let (chain, pool) = with(20_000_000_000, protocol_fees, creator_fees, 10_000_000_000);
        assert_eq!(
            ask(&pool, &chain, SOL_COIN, yes, Mode::ExactIn),
            priced(&reserves, row, Trade::Sell(yes), WRAPPED_SOL_MINT)
        );
        assert_eq!(
            ask(&pool, &chain, SOL_COIN, no, Mode::ExactIn),
            Err(Refusal::NoDepth)
        );
    }
    let (chain, pool) = with(20_000_000_000, u64::MAX, u64::MAX, 10_000_000_000);
    assert_eq!(
        ask(&pool, &chain, SOL_COIN, 1_000_000_000, Mode::ExactIn),
        Err(Refusal::NoDepth)
    );
    // A buy needs the vault to hold the fees kept in it, which the vault
    // on chain always does: under them the program refuses every buy.
    // At them the buy is priced, and a sale has nothing to be
    // paid out of; an atom under them, the buy is refused, either mode.
    let under =
        Refusal::Degenerate("the quote vault holds less than the fees the pool keeps in it");
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        assert_eq!(
            ask(&pool, &chain, WRAPPED_SOL_MINT, 1_000_000, mode),
            Err(under.clone())
        );
    }
    let (chain, pool) = with(20_000_000_000, 4_000_000_000, 6_000_000_000, 10_000_000_000);
    let reserves = Reserves {
        base,
        quote: 30_000_000_000,
        payable: 0,
        vault: 10_000_000_000,
    };
    assert_eq!(
        ask(&pool, &chain, WRAPPED_SOL_MINT, 1_000_000, Mode::ExactIn),
        priced(
            &reserves,
            row,
            Trade::BuyExactIn(1_000_000),
            WRAPPED_SOL_MINT
        )
    );
    assert!(ask(&pool, &chain, WRAPPED_SOL_MINT, 1_000_000, Mode::ExactOut).is_ok());
    assert_eq!(
        ask(&pool, &chain, SOL_COIN, 1_000_000_000, Mode::ExactIn),
        Err(Refusal::NoDepth)
    );
    let (chain, pool) = with(20_000_000_000, 4_000_000_000, 6_000_000_001, 10_000_000_000);
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        assert_eq!(
            ask(&pool, &chain, WRAPPED_SOL_MINT, 1_000_000, mode),
            Err(under.clone())
        );
    }
    // A virtual reserve that takes the whole vault back leaves no depth;
    // one that takes more, or that carries the reserve past a balance, is
    // not a pool's.
    let (chain, pool) = with(-10_000_000_000, 0, 0, 10_000_000_000);
    assert_eq!(
        ask(&pool, &chain, WRAPPED_SOL_MINT, 1_000_000, Mode::ExactIn),
        Err(Refusal::NoDepth)
    );
    // It is said before the fee config is asked for.
    assert_eq!(
        ask(
            &pool,
            &chain.clone().without(&FEE_CONFIG),
            WRAPPED_SOL_MINT,
            1_000_000,
            Mode::ExactIn
        ),
        Err(Refusal::NoDepth)
    );
    // One atom of effective reserve is a reserve: a buy is priced on it.
    let (chain, pool) = with(-9_999_999_999, 0, 0, 10_000_000_000);
    assert_eq!(
        ask(&pool, &chain, WRAPPED_SOL_MINT, 1_000_000, Mode::ExactIn),
        priced(
            &Reserves {
                base,
                quote: 1,
                payable: 10_000_000_000,
                vault: 10_000_000_000,
            },
            row,
            Trade::BuyExactIn(1_000_000),
            WRAPPED_SOL_MINT
        )
    );
    assert!(ask(&pool, &chain, WRAPPED_SOL_MINT, 1_000_000, Mode::ExactIn).is_ok());
    for virtual_quote in [
        -10_000_000_001,
        i128::from(u64::MAX) - 9_999_999_999,
        i128::MAX,
        i128::MIN,
    ] {
        let (chain, pool) = with(virtual_quote, 0, 0, 10_000_000_000);
        assert_eq!(
            ask(&pool, &chain, WRAPPED_SOL_MINT, 1_000_000, Mode::ExactIn),
            Err(Refusal::Degenerate(
                "the pool's effective quote reserve is not an amount"
            )),
            "{virtual_quote}"
        );
    }
    // The vault is a balance after a buy too, whatever reserve the pool
    // prices on: a million atoms under the most a balance can be, it takes
    // a buy of a million and no more.
    let room = 1_000_000u64;
    let (chain, pool) = with(-1_000_000_000, 0, 0, u64::MAX - room);
    let reserves = Reserves {
        base,
        quote: u64::MAX - room - 1_000_000_000,
        payable: u64::MAX - room,
        vault: u64::MAX - room,
    };
    assert_eq!(
        ask(&pool, &chain, WRAPPED_SOL_MINT, room, Mode::ExactIn),
        priced(
            &reserves,
            fees(20, 5, 5),
            Trade::BuyExactIn(room),
            WRAPPED_SOL_MINT
        )
    );
    assert!(ask(&pool, &chain, WRAPPED_SOL_MINT, room, Mode::ExactIn).is_ok());
    assert_eq!(
        ask(&pool, &chain, WRAPPED_SOL_MINT, room + 2, Mode::ExactIn),
        Err(Refusal::NoDepth)
    );
    // The most an effective reserve can be is priced.
    let (chain, pool) = with(i128::from(u64::MAX) - 10_000_000_000, 0, 0, 10_000_000_000);
    assert_eq!(
        ask(&pool, &chain, WRAPPED_SOL_MINT, 1_000_000, Mode::ExactIn),
        priced(
            &Reserves {
                base,
                quote: u64::MAX,
                payable: 10_000_000_000,
                vault: 10_000_000_000,
            },
            fees(20, 5, 5),
            Trade::BuyExactIn(1_000_000),
            WRAPPED_SOL_MINT
        )
    );
}

/// **A pool of an earlier layout prices as what it was written as**: no
/// coin creator and so no creator share, no virtual reserve, no fees
/// held, neither mayhem nor cashback.
#[test]
fn a_pool_that_predates_a_field_trades_without_it() {
    for len in [211usize, 243, 245, 261, 269, 271, 279, 287] {
        let chain = sol_chain().with(SOL_POOL_KEY, PROGRAM, &SOL_POOL[..len], 2_985_840);
        let pool = open(&chain, SOL_POOL_KEY);
        // Before the virtual reserve the pool prices on its vault alone.
        let virtual_quote = if len >= 261 { 17_584_505_428 } else { 0 };
        let reserves = Reserves {
            base: SOL_RESERVES.base,
            quote: 1_053_334_876 + virtual_quote,
            payable: 1_053_334_876,
            vault: 1_053_334_876,
        };
        // Before coin creators there is no creator share.
        let row = fees(2, 93, if len >= 243 { 30 } else { 0 });
        assert_eq!(
            ask(&pool, &chain, WRAPPED_SOL_MINT, 5_000_000, Mode::ExactIn),
            priced(
                &reserves,
                row,
                Trade::BuyExactIn(5_000_000),
                WRAPPED_SOL_MINT
            ),
            "{len}"
        );
        // Before fees were kept in the vault it holds none: where the
        // pool prices on more than its vault, the largest sale it pays
        // takes out the vault's whole balance, to the atom.
        if len >= 261 {
            let pays = |sold: u64| price::price(&reserves, row, Trade::Sell(sold));
            let (mut yes, mut no) = (1u64, u64::MAX / 4);
            while no - yes > 1 {
                let middle = yes + (no - yes) / 2;
                if pays(middle).is_ok() {
                    yes = middle;
                } else {
                    no = middle;
                }
            }
            let last = pays(yes).unwrap();
            let stays = (u128::from(last.quote) * 2).div_ceil(10_000) as u64;
            assert_eq!(last.quote - stays, 1_053_334_876, "{len}");
            assert_eq!(
                ask(&pool, &chain, SOL_COIN, yes, Mode::ExactIn),
                priced(&reserves, row, Trade::Sell(yes), WRAPPED_SOL_MINT),
                "{len}"
            );
            assert_eq!(
                ask(&pool, &chain, SOL_COIN, no, Mode::ExactIn),
                Err(Refusal::NoDepth),
                "{len}"
            );
        }
        // Before mayhem a pool is none: its market cap is on its coin's
        // own supply, which a quote reads, and names where it is not held.
        assert!(
            pool.reads(&SOL_COIN, Walk::WIDEST, &chain)
                .contains(&SOL_COIN),
            "{len}"
        );
        assert_eq!(
            ask(
                &pool,
                &chain.clone().without(&SOL_COIN),
                WRAPPED_SOL_MINT,
                5_000_000,
                Mode::ExactIn
            ),
            Err(Refusal::NotHeld(SOL_COIN)),
            "{len}"
        );
    }
}

/// **A mint that can come to stop or to tax a transfer is read at every
/// quote; one that cannot was looked at when the pool was opened.** The
/// base of a migrated pool is its own coin, and is not looked at.
#[test]
fn a_mint_that_can_stop_a_transfer_is_read_at_every_quote() {
    // A pool nobody's migration made, both mints written: such a pool's
    // base is any mint.
    let foreign = |base_mint: Vec<u8>, quote_mint: Vec<u8>| {
        token_chain()
            .patched(&TOKEN_POOL_KEY, 11, &[9; 32])
            .patched(&TOKEN_POOL_KEY, 261, &[0; 8])
            .with(TOKEN_COIN, TOKEN_2022_PROGRAM, &base_mint, 1)
            .with(TOKEN_QUOTE, TOKEN_2022_PROGRAM, &quote_mint, 1)
    };
    let supply = 1_000_000_000_000_000;
    let buy = |pool: &Arc<dyn Pool>, chain: &Chain| {
        ask(pool, chain, TOKEN_QUOTE, 1_000_000, Mode::ExactIn)
    };
    let plain = mint_with(supply, &[(18, vec![0; 64])]);
    // Plain on both sides: neither is read again, held or not.
    let chain = foreign(plain.clone(), plain.clone());
    let pool = open(&chain, TOKEN_POOL_KEY);
    assert!(buy(
        &pool,
        &chain.clone().without(&TOKEN_COIN).without(&TOKEN_QUOTE)
    )
    .is_ok());
    assert_eq!(
        pool.reads(&TOKEN_QUOTE, Walk::WIDEST, &chain),
        vec![
            GLOBAL_CONFIG,
            TOKEN_BASE_VAULT,
            TOKEN_QUOTE_VAULT,
            FEE_CONFIG,
            RENT_SYSVAR
        ]
    );
    chain.asked();
    buy(&pool, &chain).unwrap();
    assert_eq!(
        chain.asked(),
        [
            GLOBAL_CONFIG,
            TOKEN_BASE_VAULT,
            TOKEN_QUOTE_VAULT,
            FEE_CONFIG
        ]
    );
    // Each side with something that can stop it: read, named where it is
    // not held, and refused for what it says now.
    for watched in [TOKEN_COIN, TOKEN_QUOTE] {
        let with = |mint: Vec<u8>| {
            if watched == TOKEN_COIN {
                foreign(mint, plain.clone())
            } else {
                foreign(plain.clone(), mint)
            }
        };
        let quiet = with(mint_with(supply, &[pausable(false)]));
        let pool = open(&quiet, TOKEN_POOL_KEY);
        assert!(buy(&pool, &quiet).is_ok());
        assert!(pool
            .reads(&TOKEN_QUOTE, Walk::WIDEST, &quiet)
            .contains(&watched));
        assert_eq!(
            buy(&pool, &quiet.clone().without(&watched)),
            Err(Refusal::NotHeld(watched))
        );
        // Paused since the pool was opened.
        assert_eq!(
            buy(&pool, &with(mint_with(supply, &[pausable(true)]))),
            Err(Refusal::Inactive("a mint of the pool is paused"))
        );
        // A hook with no program is none; one with a program stops the
        // swap, and so does a mint that does not transfer.
        let unarmed = with(mint_with(supply, &[hook(0)]));
        let pool = open(&unarmed, TOKEN_POOL_KEY);
        assert!(buy(&pool, &unarmed).is_ok());
        for stopped in [
            mint_with(supply, &[hook(7)]),
            mint_with(supply, &[pausable(false), (9, vec![])]),
        ] {
            assert_eq!(
                buy(&pool, &with(stopped)),
                Err(Refusal::Unsupported(
                    "a mint of the pool calls a program on transfer, or does not transfer"
                ))
            );
        }
        // A transfer fee that charges, set since the pool was opened; one
        // of nothing is none.
        let free = with(mint_with(supply, &[transfer_fee(0)]));
        let pool = open(&free, TOKEN_POOL_KEY);
        let untaxed = buy(&pool, &free);
        assert!(untaxed.is_ok());
        let taxed = Err(Refusal::Unsupported("a transfer fee on a mint of the pool"));
        assert_eq!(
            buy(&pool, &with(mint_with(supply, &[transfer_fee(100)]))),
            taxed
        );
        // The fee is the one of the clock's epoch: one that starts at a
        // later epoch, or that ended at this one, withholds nothing now,
        // and the quote is the whole one. From the epoch it starts at, and
        // until the one it ends at, it has none.
        let at = |epoch: u64| Clock { epoch, ..CLOCK };
        let ask_at = |chain: &Chain, epoch: u64| {
            pool.quote(&Query {
                accounts: chain,
                clock: &at(epoch),
                input: TOKEN_QUOTE,
                amount: 1_000_000,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            })
        };
        let later = with(mint_with(
            supply,
            &[transfer_fee_from(CLOCK.epoch + 5, 0, 100)],
        ));
        assert_eq!(buy(&pool, &later), untaxed);
        assert_eq!(ask_at(&later, CLOCK.epoch + 4), untaxed);
        assert_eq!(ask_at(&later, CLOCK.epoch + 5), taxed);
        let ended = with(mint_with(supply, &[transfer_fee_from(CLOCK.epoch, 100, 0)]));
        assert_eq!(buy(&pool, &ended), untaxed);
        assert_eq!(ask_at(&ended, CLOCK.epoch - 1), taxed);
        // A mint that does not transfer is watched too, and refused from
        // the first quote.
        let fixed = with(mint_with(supply, &[(9, vec![])]));
        let pool = open(&fixed, TOKEN_POOL_KEY);
        assert!(matches!(buy(&pool, &fixed), Err(Refusal::Unsupported(_))));
    }
    // The base is asked before the quote.
    let both = foreign(
        mint_with(supply, &[pausable(true)]),
        mint_with(supply, &[transfer_fee(100)]),
    );
    let pool = open(&both, TOKEN_POOL_KEY);
    assert_eq!(
        buy(&pool, &both),
        Err(Refusal::Inactive("a mint of the pool is paused"))
    );
    // A migrated pool's own coin is looked at as any other mint is: the
    // program asks nothing of the mint a pool is made on.
    let own = |extensions: &[(u16, Vec<u8>)]| {
        token_chain().with(
            TOKEN_COIN,
            TOKEN_2022_PROGRAM,
            &mint_with(supply, extensions),
            1,
        )
    };
    for (extensions, answer) in [
        (
            vec![transfer_fee(100)],
            Refusal::Unsupported("a transfer fee on a mint of the pool"),
        ),
        (
            vec![pausable(true)],
            Refusal::Inactive("a mint of the pool is paused"),
        ),
        (
            vec![hook(7)],
            Refusal::Unsupported(
                "a mint of the pool calls a program on transfer, or does not transfer",
            ),
        ),
    ] {
        let chain = own(&extensions);
        let pool = open(&chain, TOKEN_POOL_KEY);
        assert_eq!(buy(&pool, &chain), Err(answer.clone()));
        assert!(pool
            .reads(&TOKEN_QUOTE, Walk::WIDEST, &chain)
            .contains(&TOKEN_COIN));
        // Set since the pool was opened, on a coin that could be stopped.
        let quiet = own(&[pausable(false), transfer_fee(0)]);
        let pool = open(&quiet, TOKEN_POOL_KEY);
        assert!(buy(&pool, &quiet).is_ok());
        assert_eq!(buy(&pool, &chain), Err(answer));
    }
    // A mint of the token program has no extension to read.
    let spl = foreign(plain.clone(), plain_mint(supply)).owned_by(&TOKEN_QUOTE, TOKEN_PROGRAM);
    let pool = open(&spl, TOKEN_POOL_KEY);
    assert_eq!(pool.pair().quote.token_program, TOKEN_PROGRAM);
    assert!(!pool
        .reads(&TOKEN_QUOTE, Walk::WIDEST, &spl)
        .contains(&TOKEN_QUOTE));
}

/// **A quote reads four accounts, five or six, and derives no address.**
/// The program's config, the pool's two vaults and the fee program's
/// config, always; the base mint where its supply picks the tier; and
/// each mint that can come to stop or tax a transfer. What the pool lists
/// is what its quotes ask for, in their order, then the `Rent` sysvar for
/// a leg.
#[test]
fn a_quote_reads_four_to_six_accounts_and_derives_none() {
    use dad_token::pda::count::derived;
    let supply = 1_000_000_000_000_000;
    let plain = mint_with(supply, &[(18, vec![0; 64])]);
    let stoppable = mint_with(supply, &[pausable(false)]);
    // The pool quoted in a token as nobody's migration: its creator
    // written, its coin creator and its own rate as recorded.
    let foreign = |base_mint: &[u8], quote_mint: &[u8]| {
        token_chain()
            .patched(&TOKEN_POOL_KEY, 11, &[9; 32])
            .with(TOKEN_COIN, TOKEN_2022_PROGRAM, base_mint, 1)
            .with(TOKEN_QUOTE, TOKEN_2022_PROGRAM, quote_mint, 1)
    };
    let token = |more: &[Address]| {
        let mut keys = vec![GLOBAL_CONFIG, TOKEN_BASE_VAULT, TOKEN_QUOTE_VAULT];
        keys.extend_from_slice(more);
        keys
    };
    let sol = |more: &[Address]| {
        let mut keys = vec![GLOBAL_CONFIG, SOL_BASE_VAULT, SOL_QUOTE_VAULT];
        keys.extend_from_slice(more);
        keys
    };
    let mut counts = Vec::new();
    for (name, chain, at, base, quote, asked) in [
        (
            "no migration, both mints plain",
            foreign(&plain, &plain),
            TOKEN_POOL_KEY,
            TOKEN_COIN,
            TOKEN_QUOTE,
            token(&[FEE_CONFIG]),
        ),
        (
            "migrated, quoted in SOL: the tier is picked on the coin's supply",
            sol_chain(),
            SOL_POOL_KEY,
            SOL_COIN,
            WRAPPED_SOL_MINT,
            sol(&[FEE_CONFIG, SOL_COIN]),
        ),
        (
            "migrated, quoted in a token that can be stopped",
            token_chain(),
            TOKEN_POOL_KEY,
            TOKEN_COIN,
            TOKEN_QUOTE,
            token(&[TOKEN_QUOTE, FEE_CONFIG]),
        ),
        (
            "no migration, a coin that can be stopped",
            foreign(&stoppable, &plain),
            TOKEN_POOL_KEY,
            TOKEN_COIN,
            TOKEN_QUOTE,
            token(&[TOKEN_COIN, FEE_CONFIG]),
        ),
        (
            "no migration, both mints that can be stopped, a coin creator and a rate of its own",
            foreign(&stoppable, &stoppable),
            TOKEN_POOL_KEY,
            TOKEN_COIN,
            TOKEN_QUOTE,
            token(&[TOKEN_COIN, TOKEN_QUOTE, FEE_CONFIG]),
        ),
    ] {
        let pool = open(&chain, at);
        let before = derived();
        for (input, mode) in [
            (quote, Mode::ExactIn),
            (quote, Mode::ExactOut),
            (base, Mode::ExactIn),
        ] {
            chain.asked();
            ask(&pool, &chain, input, 1_000_000, mode)
                .unwrap_or_else(|refusal| panic!("{name}: {refusal}"));
            assert_eq!(chain.asked(), asked, "{name}: {input}, {mode:?}");
        }
        assert_eq!(derived(), before, "{name}: a quote derives no address");
        let mut listed = pool.reads(&quote, Walk::WIDEST, &chain);
        assert_eq!(listed.pop(), Some(RENT_SYSVAR), "{name}");
        assert_eq!(listed, asked, "{name}: what the pool lists");
        counts.push(asked.len());
    }
    assert_eq!(counts, [4, 5, 5, 5, 6]);
    // The recorded pool quoted in a token has a coin creator and a rate of
    // its own, which the last pool keeps: six reads.
    let state = PoolState::decode(TOKEN_POOL).unwrap();
    assert!(state
        .coin_creator
        .is_some_and(|creator| creator != Address::default()));
    assert!(state.creator_fee_bps.is_some_and(|rate| rate > 0));
}

/// A migrated pool quoted in the Token-2022 wrapped SOL is one this
/// module has seen no fee of: it opens, and has no quote.
#[test]
fn a_migrated_pool_quoted_in_the_other_wrapped_sol_is_not_priced() {
    // The coin's pool in that quote is another address: the recorded
    // account is written there, with that quote.
    let pool_key = program::canonical_pool(&SOL_COIN, &WRAPPED_SOL_MINT_2022).unwrap();
    let chain = sol_chain()
        .with(pool_key, PROGRAM, SOL_POOL, 2_985_840)
        .patched(&pool_key, 75, WRAPPED_SOL_MINT_2022.as_ref())
        .with(
            WRAPPED_SOL_MINT_2022,
            TOKEN_2022_PROGRAM,
            &mint_with(0, &[]),
            1,
        )
        .patched(&SOL_QUOTE_VAULT, 0, WRAPPED_SOL_MINT_2022.as_ref());
    let pool = open(&chain, pool_key);
    assert_eq!(
        ask(
            &pool,
            &chain,
            WRAPPED_SOL_MINT_2022,
            1_000_000,
            Mode::ExactIn
        ),
        Err(Refusal::Unsupported(
            "a migrated pool quoted in the Token-2022 wrapped SOL"
        ))
    );
    // A pool that is not priced reads no supply for a tier.
    assert_eq!(
        pool.reads(&SOL_COIN, Walk::WIDEST, &chain),
        vec![
            GLOBAL_CONFIG,
            SOL_BASE_VAULT,
            SOL_QUOTE_VAULT,
            FEE_CONFIG,
            RENT_SYSVAR
        ]
    );
    // Created by anybody else it is charged the flat row, as any pool.
    let foreign = chain.patched(&pool_key, 11, &[9; 32]);
    let pool = open(&foreign, pool_key);
    assert!(ask(
        &pool,
        &foreign,
        WRAPPED_SOL_MINT_2022,
        1_000_000,
        Mode::ExactIn
    )
    .is_ok());
}

// --- a leg -------------------------------------------------------------------------

/// The buyback wallet the recorded config lists for a pool, and its token
/// account of `quote`.
fn buyback(pool: &Address, quote_program: &Address, quote: &Address) -> (Address, Address) {
    let wallet = dad_venue_pumpswap::accounts::GlobalConfig::decode(GLOBAL_CONFIG_BYTES)
        .unwrap()
        .buyback_recipient(pool)
        .unwrap();
    (wallet, ata(&wallet, quote_program, quote))
}

/// **A leg of the second family, account by account**: the pool's side as
/// its account names it, the trader's token accounts, the accumulator
/// derived from the trader, and the buyback wallet the config lists for
/// the pool.
#[test]
fn a_leg_names_the_pools_side_and_the_wallets_side() {
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let chain = sol_chain().with(accumulator, PROGRAM, &[0; ACCUMULATOR_LEN], 1);
    let pool = open(&chain, SOL_POOL_KEY);
    let (wallet, buyback_quote) = buyback(&SOL_POOL_KEY, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT);
    let user_base = ata(&TRADER, &TOKEN_2022_PROGRAM, &SOL_COIN);
    let user_quote = ata(&TRADER, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT);
    let named = trade::Accounts {
        pool: SOL_POOL_KEY,
        trader: TRADER,
        base_mint: SOL_COIN,
        quote_mint: WRAPPED_SOL_MINT,
        base_token_program: TOKEN_2022_PROGRAM,
        quote_token_program: TOKEN_PROGRAM,
        user_base,
        user_quote,
        pool_base: SOL_BASE_VAULT,
        pool_quote: SOL_QUOTE_VAULT,
        user_volume_accumulator: accumulator,
        buyback_quote,
    };
    let needs = |address: Address, owner: Address, mint: Address, token_program: Address| {
        dad_venue::TokenAccount {
            address,
            owner,
            mint,
            token_program,
        }
    };
    // The trader's two: the buyback wallet holds its wrapped-SOL account,
    // as every wallet of the list does, and the leg does not ask for it.
    let accounts = vec![
        needs(user_base, TRADER, SOL_COIN, TOKEN_2022_PROGRAM),
        needs(user_quote, TRADER, WRAPPED_SOL_MINT, TOKEN_PROGRAM),
    ];
    let _ = wallet;

    // A buy: 1% under the quoted output is its minimum.
    let req = request(&pool, WRAPPED_SOL_MINT, 5_000_000, 250_266_863_260);
    chain.asked();
    let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
    // What a leg reads: the program's config, the trader's accumulator,
    // the rent.
    assert_eq!(chain.asked(), [GLOBAL_CONFIG, accumulator, RENT_SYSVAR]);
    assert_eq!(
        leg.swap,
        trade::second_family(
            &named,
            Amounts::BuyExactIn {
                quote: 5_000_000,
                min_base: 247_764_194_627,
            }
        )
    );
    assert_eq!(leg.amount_in_at, Some(8));
    assert_eq!((leg.source, leg.destination), (user_quote, user_base));
    assert_eq!(
        (leg.input_token_program, leg.output_token_program),
        (TOKEN_PROGRAM, TOKEN_2022_PROGRAM)
    );
    assert!(leg.before.is_empty());
    assert_eq!(leg.token_accounts, accounts);
    // A buy of a pinned spend of the second family, and 1,500 units for
    // each of the three tries its addresses take beyond their first.
    assert_eq!(
        (leg.payer_rent, leg.compute_units),
        (0, SECOND_FAMILY[0] + 3 * 1_500)
    );

    // The same buy with its output pinned: the base wanted, and 1% over
    // the quoted input as its ceiling. It goes verbatim.
    let pinned = LegReq {
        mode: Mode::ExactOut,
        ..req
    };
    let leg = pool.leg(&pinned, &chain, &CLOCK).unwrap();
    assert_eq!(
        leg.swap,
        trade::second_family(
            &named,
            Amounts::BuyExactOut {
                base: 250_266_863_260,
                max_quote: 5_050_000,
            }
        )
    );
    assert_eq!(leg.amount_in_at, None);
    assert_eq!((leg.source, leg.destination), (user_quote, user_base));

    // A sale: the other way round.
    let req = request(&pool, SOL_COIN, 3_000_000_000, 58_439);
    let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
    assert_eq!(
        leg.swap,
        trade::second_family(
            &named,
            Amounts::Sell {
                base: 3_000_000_000,
                min_quote: 57_854,
            }
        )
    );
    assert_eq!(leg.amount_in_at, Some(8));
    assert_eq!((leg.source, leg.destination), (user_base, user_quote));
    assert_eq!(
        (leg.input_token_program, leg.output_token_program),
        (TOKEN_2022_PROGRAM, TOKEN_PROGRAM)
    );
    assert_eq!(leg.token_accounts, accounts);

    // The limit is the request's own. The program refuses a buy that
    // asks for no coin, and a buy asks one atom at least; a sale carries
    // a minimum of zero, which the program takes.
    for (input, least) in [(WRAPPED_SOL_MINT, 1u64), (SOL_COIN, 0)] {
        let nothing = LegReq {
            slippage_bps: 10_000,
            ..request(&pool, input, 1_000, 1_000)
        };
        assert_eq!(nothing.min_out(), 0);
        let leg = pool.leg(&nothing, &chain, &CLOCK).unwrap();
        assert_eq!(leg.swap.data[16..24], least.to_le_bytes(), "{input}");
        let tight = LegReq {
            slippage_bps: 0,
            ..request(&pool, input, 1_000, 1_000)
        };
        let leg = pool.leg(&tight, &chain, &CLOCK).unwrap();
        assert_eq!(leg.swap.data[16..24], 1_000u64.to_le_bytes(), "{input}");
    }
    check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
    let buy = request(&pool, WRAPPED_SOL_MINT, 5_000_000, 250_266_863_260);
    check::descriptor(&MODULE, &*pool, &buy, &OTHER_WALLET, &chain, &CLOCK).unwrap();
}

/// A leg for another wallet pays into that wallet's token account, which
/// it asks to exist, and names nobody else to sign; another payer pays
/// for what is created.
#[test]
fn a_leg_pays_the_recipient_and_charges_the_payer() {
    let chain = sol_chain();
    let pool = open(&chain, SOL_POOL_KEY);
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    for (input, output, output_program) in [
        (WRAPPED_SOL_MINT, SOL_COIN, TOKEN_2022_PROGRAM),
        (SOL_COIN, WRAPPED_SOL_MINT, TOKEN_PROGRAM),
    ] {
        let own = pool
            .leg(&request(&pool, input, 1_000_000, 1_000), &chain, &CLOCK)
            .unwrap();
        let req = LegReq {
            recipient: OTHER_WALLET,
            payer: PAYER,
            ..request(&pool, input, 1_000_000, 1_000)
        };
        let leg = pool
            .leg(&req, &chain.clone().knowing_absent(accumulator), &CLOCK)
            .unwrap();
        let theirs = ata(&OTHER_WALLET, &output_program, &output);
        assert_eq!(leg.destination, theirs, "{input}");
        assert_eq!(leg.source, own.source, "{input}");
        assert_ne!(leg.destination, own.destination);
        // The swap differs from the trader's own by that one account.
        let differing: Vec<_> = leg
            .swap
            .accounts
            .iter()
            .zip(&own.swap.accounts)
            .filter(|(theirs, own)| theirs != own)
            .collect();
        assert_eq!(differing.len(), 1, "{input}");
        assert_eq!(differing[0].0.pubkey, theirs);
        assert_eq!(leg.swap.data, own.swap.data);
        assert!(leg
            .token_accounts
            .iter()
            .any(|a| a.address == theirs && a.owner == OTHER_WALLET && a.mint == output));
        assert!(leg
            .token_accounts
            .iter()
            .any(|a| a.address == leg.source && a.owner == TRADER && a.mint == input));
        // The trader signs the swap, the payer the creation before it.
        let signers: Vec<Address> = leg
            .swap
            .accounts
            .iter()
            .filter(|meta| meta.is_signer)
            .map(|meta| meta.pubkey)
            .collect();
        assert_eq!(signers, [TRADER]);
        assert_eq!(
            leg.before,
            [trade::init_user_volume_accumulator(
                &PAYER,
                &TRADER,
                &accumulator
            )]
        );
    }
}

/// **The trader's volume accumulator, as the caller knows it**: the
/// program's account there, nothing there, lamports somebody sent there,
/// or an address the caller does not hold.
#[test]
fn the_accumulator_is_created_first_where_it_is_known_missing() {
    let chain = sol_chain();
    let pool = open(&chain, SOL_POOL_KEY);
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let req = request(&pool, WRAPPED_SOL_MINT, 1_000_000, 1_000);
    let init = trade::init_user_volume_accumulator(&TRADER, &TRADER, &accumulator);
    // 137 bytes at 5,080 lamports a byte, with the 128 the runtime counts.
    let rent = 1_346_200;
    assert_eq!(dad_token::rent::exempt(ACCUMULATOR_LEN, 5_080), rent);
    let leg = |chain: &Chain| pool.leg(&req, chain, &CLOCK).unwrap();
    // The program's account: nothing to do.
    let there = leg(&chain.clone().with(accumulator, PROGRAM, &[0; 137], 1));
    let swap = SECOND_FAMILY[0] + 3 * 1_500;
    assert_eq!(
        (there.before.len(), there.payer_rent, there.compute_units),
        (0, 0, swap)
    );
    // The trader's account is at an address of one try: its creation,
    // which derives the address once more, is declared at what one burns
    // there ([`a_leg_counts_the_tries_of_every_address_its_swap_derives`]
    // has the traders whose address takes more).
    assert_eq!(tries_beyond(&accumulator_seeds(&TRADER), &PROGRAM), 0);
    // Known absent: created first, at the payer's cost.
    let absent = leg(&chain.clone().knowing_absent(accumulator));
    assert_eq!(absent.before, std::slice::from_ref(&init));
    assert_eq!(
        (absent.payer_rent, absent.compute_units),
        (rent, swap + 15_497)
    );
    // Paid ahead, by the creation first: none of it in the swap.
    assert_eq!((absent.rent_ahead, absent.rent_in_swap()), (rent, 0));
    // An address somebody sent lamports to is not the account: it is
    // created, for what its rent still lacks, the longer way.
    for (funded, lacking) in [(1u64, rent - 1), (rent - 1, 1), (rent, 0), (rent + 9, 0)] {
        let sent = leg(&chain.clone().with(accumulator, SYSTEM_PROGRAM, &[], funded));
        assert_eq!(sent.before, std::slice::from_ref(&init), "{funded}");
        assert_eq!(
            (sent.payer_rent, sent.compute_units),
            (lacking, swap + 19_051),
            "{funded}"
        );
        assert_eq!(sent.rent_ahead, lacking, "{funded}");
    }
    // Not held: created first all the same, which creates nothing where
    // the account is there; its rent and its compute are declared, at
    // the most a creation burns.
    let unknown = leg(&chain);
    assert_eq!(
        (
            unknown.before.len(),
            unknown.payer_rent,
            unknown.compute_units
        ),
        (1, rent, swap + 19_051)
    );
    // Paid ahead, never inside the swap, where it would be room in a
    // native floor when the account is there (`route_slack.rs`).
    assert_eq!((unknown.rent_ahead, unknown.rent_in_swap()), (rent, 0));
    // The swap is the same instruction whatever the accumulator is.
    for other in [&absent, &unknown] {
        assert_eq!(other.swap, there.swap);
    }
    // A caller without the `Rent` sysvar is budgeted at the most the
    // chain has charged; one whose sysvar does not read has no budget.
    let ceiling = leg(&chain.clone().without(&RENT_SYSVAR));
    assert_eq!(ceiling.payer_rent, (137 + 128) * 6_960);
    assert_eq!(
        pool.leg(
            &req,
            &chain.clone().with(RENT_SYSVAR, key(0), &[1, 2, 3], 1),
            &CLOCK
        ),
        Err(Decline::Config("the Rent sysvar does not read"))
    );
}

/// The declines of a leg, each for its own reason.
#[test]
fn a_leg_is_declined_for_what_is_wrong_first() {
    let chain = sol_chain();
    let pool = open(&chain, SOL_POOL_KEY);
    let buy = request(&pool, WRAPPED_SOL_MINT, 1_000_000, 1_000);
    let sale = request(&pool, SOL_COIN, 1_000_000, 1_000);
    // The mints, before anything is read: a stranger on either side, the
    // same mint on both.
    for (input, output) in [
        (key(9), SOL_COIN),
        (WRAPPED_SOL_MINT, key(9)),
        (SOL_COIN, SOL_COIN),
        (WRAPPED_SOL_MINT, WRAPPED_SOL_MINT),
    ] {
        let odd = LegReq {
            input,
            output,
            ..buy
        };
        assert_eq!(
            pool.leg(&odd, &(), &CLOCK),
            Err(Decline::Layout("the mints are not the pool's"))
        );
    }
    // A sale with its output pinned: the venue has no such instruction,
    // said before anything is read.
    let pinned = LegReq {
        mode: Mode::ExactOut,
        ..sale
    };
    assert_eq!(
        pool.leg(&pinned, &(), &CLOCK),
        Err(Decline::ExactOutShape(
            "no instruction pins the output of a sale"
        ))
    );
    assert!(pool
        .leg(
            &LegReq {
                mode: Mode::ExactOut,
                ..buy
            },
            &chain,
            &CLOCK
        )
        .is_ok());
    // The program's config: not held, not on chain, another owner's,
    // bytes that are none.
    assert_eq!(
        pool.leg(&buy, &chain.clone().without(&GLOBAL_CONFIG), &CLOCK),
        Err(Decline::NotHeld(GLOBAL_CONFIG))
    );
    assert_eq!(
        pool.leg(&buy, &chain.clone().knowing_absent(GLOBAL_CONFIG), &CLOCK),
        Err(Decline::Absent(GLOBAL_CONFIG))
    );
    assert!(matches!(
        pool.leg(
            &buy,
            &chain.clone().owned_by(&GLOBAL_CONFIG, FEE_PROGRAM),
            &CLOCK
        ),
        Err(Decline::Layout(_))
    ));
    assert_eq!(
        pool.leg(
            &buy,
            &chain.clone().with(GLOBAL_CONFIG, PROGRAM, SOL_POOL, 1),
            &CLOCK
        ),
        Err(Decline::Config("the GlobalConfig account does not read"))
    );
    // Swaps switched off, each side by its own bit.
    for (flags, buys_off, sales_off) in [
        (0b0_1000u8, true, false),
        (0b1_0000, false, true),
        (0b0_0111, false, false),
    ] {
        let off = chain.clone().patched(&GLOBAL_CONFIG, 56, &[flags]);
        for (req, is_off) in [(&buy, buys_off), (&sale, sales_off)] {
            let leg = pool.leg(req, &off, &CLOCK);
            if is_off {
                assert_eq!(
                    leg,
                    Err(Decline::Layout("the program's swaps are switched off")),
                    "{flags:#b}"
                );
            } else {
                assert!(leg.is_ok(), "{flags:#b}");
            }
        }
    }
    // A config that lists no buyback wallet: never a wallet from
    // somewhere else.
    let unlisted = chain
        .clone()
        .with(GLOBAL_CONFIG, PROGRAM, &GLOBAL_CONFIG_BYTES[..643], 1);
    assert_eq!(
        pool.leg(&buy, &unlisted, &CLOCK),
        Err(Decline::Config(
            "the GlobalConfig account lists no buyback recipient"
        ))
    );
}

/// **The buyback wallet is the config's as it is when the leg is built.**
/// A pool keeps the wallet the config listed for it when it was opened,
/// with its token account; where the config has moved on, the leg names
/// the wallet now in that place.
#[test]
fn the_buyback_wallet_is_the_one_the_config_lists_now() {
    let chain = sol_chain();
    let pool = open(&chain, SOL_POOL_KEY);
    let req = request(&pool, WRAPPED_SOL_MINT, 1_000_000, 1_000);
    let (wallet, account) = buyback(&SOL_POOL_KEY, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT);
    let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
    assert_eq!(leg.swap.accounts[14].pubkey, account);
    // The pick is the pool's: another pool of the same quote names
    // another wallet of the list.
    let (other_wallet, _) = buyback(&TOKEN_POOL_KEY, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT);
    assert_ne!(wallet, other_wallet);
    // The list turned by one place: the same pool names its neighbour.
    let mut turned = GLOBAL_CONFIG_BYTES[643..643 + 32 * 8].to_vec();
    turned.rotate_left(32);
    let moved = chain.clone().patched(&GLOBAL_CONFIG, 643, &turned);
    let now = dad_venue_pumpswap::accounts::GlobalConfig::decode(&moved.held[&GLOBAL_CONFIG].data)
        .unwrap()
        .buyback_recipient(&SOL_POOL_KEY)
        .unwrap();
    assert_ne!(now, wallet);
    let leg = pool.leg(&req, &moved, &CLOCK).unwrap();
    let named = ata(&now, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT);
    assert_eq!(leg.swap.accounts[14].pubkey, named);
    // On a quote of wrapped SOL neither wallet's account is asked for:
    // each wallet of the list holds one.
    assert!(!leg
        .token_accounts
        .iter()
        .any(|a| a.owner == now || a.owner == wallet));
    // On a quote that is not, the wallet the config names is asked for its
    // account of the quote.
    let tokens = token_chain();
    let token_pool = open(&tokens, TOKEN_POOL_KEY);
    let (token_wallet, token_account) = buyback(&TOKEN_POOL_KEY, &TOKEN_2022_PROGRAM, &TOKEN_QUOTE);
    let token_req = request(&token_pool, TOKEN_QUOTE, 1_000_000, 1_000);
    let token_leg = token_pool.leg(&token_req, &tokens, &CLOCK).unwrap();
    assert!(token_leg
        .token_accounts
        .iter()
        .any(|a| a.address == token_account && a.owner == token_wallet));
    // A pool opened on a config with no list has no wallet kept, and
    // names the one of the config it is built on.
    let unlisted = chain
        .clone()
        .with(GLOBAL_CONFIG, PROGRAM, &GLOBAL_CONFIG_BYTES[..643], 1);
    let late = open(&unlisted, SOL_POOL_KEY);
    assert_eq!(
        late.leg(&req, &chain, &CLOCK).unwrap().swap.accounts[14].pubkey,
        account
    );
}

/// The seeds of the account the program keeps of `trader`'s volume.
fn accumulator_seeds(trader: &Address) -> [&[u8]; 2] {
    [program::seed::USER_VOLUME_ACCUMULATOR, trader.as_ref()]
}

/// How many addresses a program tries beyond the first on its way to the
/// one `seeds` give under `program`, by the chain's own derivation.
fn tries_beyond(seeds: &[&[u8]], program: &Address) -> u32 {
    255 - u32::from(dad_token::pda::find(seeds, program).unwrap().1)
}

/// The same of `owner`'s token account of wrapped SOL.
fn quote_account_tries_beyond(owner: &Address) -> u32 {
    tries_beyond(
        &[
            owner.as_ref(),
            TOKEN_PROGRAM.as_ref(),
            WRAPPED_SOL_MINT.as_ref(),
        ],
        &dad_token::address::ASSOCIATED_TOKEN_PROGRAM,
    )
}

/// The tries beyond the first of the three addresses a swap of the second
/// family derives on the pool quoted in SOL, for `trader`: the authority
/// a migration of the coin signs with, the buyback wallet's token account
/// of the quote, the account of the trader's volume.
fn second_family_tries_beyond(trader: &Address) -> u32 {
    let (wallet, _) = buyback(&SOL_POOL_KEY, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT);
    tries_beyond(
        &[program::seed::POOL_AUTHORITY, SOL_COIN.as_ref()],
        &program::CURVE_PROGRAM,
    ) + quote_account_tries_beyond(&wallet)
        + tries_beyond(&accumulator_seeds(trader), &PROGRAM)
}

/// The same of the eight a swap of the first family derives there: those
/// three, the pool's second address, the coin creator's vault authority
/// and its token account, the protocol fee recipient's, and the volume
/// account's own.
fn first_family_tries_beyond(chain: &Chain, trader: &Address) -> u32 {
    let on_chain = PoolState::decode(&chain.held[&SOL_POOL_KEY].data).unwrap();
    let creator = on_chain.coin_creator.unwrap();
    let vault_authority = program::creator_vault_authority(&creator).unwrap();
    let fee_recipient = dad_venue_pumpswap::accounts::GlobalConfig::decode(GLOBAL_CONFIG_BYTES)
        .unwrap()
        .protocol_fee_recipient()
        .unwrap();
    let accumulator = program::user_volume_accumulator(trader).unwrap();
    second_family_tries_beyond(trader)
        + tries_beyond(&[program::seed::POOL_V2, SOL_COIN.as_ref()], &PROGRAM)
        + tries_beyond(&[program::seed::CREATOR_VAULT, creator.as_ref()], &PROGRAM)
        + quote_account_tries_beyond(&vault_authority)
        + quote_account_tries_beyond(&fee_recipient)
        + quote_account_tries_beyond(&accumulator)
}

/// **A leg's number is its instruction's and 1,500 units for each try
/// beyond the first of every address the program derives for the swap**:
/// three for the second family, eight for the first. Each count is the
/// chain's own derivation of the address, made here apart from the
/// module's; it holds for a pool opened again, which keeps what was
/// derived for it; and what a trader's own two token accounts take moves
/// nothing.
#[test]
fn a_leg_counts_the_tries_of_every_address_its_swap_derives() {
    let second = sol_chain();
    let first = sol_chain().patched(&SOL_POOL_KEY, 244, &[1]);
    // Twenty traders: their accounts are at one try to five and more.
    let traders: Vec<Address> = (60..80).map(key).collect();
    let mut tries_seen = std::collections::BTreeSet::new();
    for (chain, bases, beyond) in [
        (
            &second,
            SECOND_FAMILY,
            &second_family_tries_beyond as &dyn Fn(&Address) -> u32,
        ),
        (&first, FIRST_FAMILY, &|trader: &Address| {
            first_family_tries_beyond(&first, trader)
        }),
    ] {
        let opened = open(chain, SOL_POOL_KEY);
        let again = opened.reopen(chain).unwrap().unwrap();
        for trader in &traders {
            let accumulator = program::user_volume_accumulator(trader).unwrap();
            let held = chain
                .clone()
                .with(accumulator, PROGRAM, &[0; ACCUMULATOR_LEN], 1);
            let of = |input: Address, mode: Mode| LegReq {
                trader: *trader,
                recipient: *trader,
                payer: *trader,
                mode,
                ..request(&opened, input, 1_000_000, 1_000)
            };
            for (base, req) in bases.iter().zip([
                of(WRAPPED_SOL_MINT, Mode::ExactIn),
                of(WRAPPED_SOL_MINT, Mode::ExactOut),
                of(SOL_COIN, Mode::ExactIn),
            ]) {
                let expected = base + 1_500 * beyond(trader);
                // The creation of the trader's account derives its
                // address once more: where nothing is at the address,
                // where lamports are, and for a caller that does not hold
                // it, who is declared the most.
                let its_tries = 1_500 * tries_beyond(&accumulator_seeds(trader), &PROGRAM);
                let absent = chain.clone().knowing_absent(accumulator);
                let sent = chain.clone().with(accumulator, SYSTEM_PROGRAM, &[], 1);
                for pool in [&opened, &again] {
                    let declared =
                        |chain: &Chain| pool.leg(&req, chain, &CLOCK).unwrap().compute_units;
                    assert_eq!(declared(&held), expected, "{trader}: {req:?}");
                    assert_eq!(declared(&absent), expected + 15_497 + its_tries, "{trader}");
                    assert_eq!(declared(&sent), expected + 19_051 + its_tries, "{trader}");
                    assert_eq!(declared(chain), expected + 19_051 + its_tries, "{trader}");
                }
            }
            tries_seen.insert(tries_beyond(&accumulator_seeds(trader), &PROGRAM));
        }
    }
    // The traders' accounts are not all at one address's tries: the count
    // was seen to move.
    assert!(tries_seen.len() >= 4, "{tries_seen:?}");
    assert!(tries_seen.contains(&0), "{tries_seen:?}");
}

/// **A leg counts each transfer by its mint, and what the program does
/// besides by what the pool is.** Besides its own units and the tries
/// of its addresses, a swap burns:
///
/// - for each transfer, what the token program burns for the mint, and
///   a unit for every 250 bytes of the mint, which the program is
///   handed: the base once, the quote twice, four times under the first
///   family;
/// - for a quote under Token-2022, the program's own look through its
///   mint for a fee: 23 units an extension, 3 where bytes follow the
///   last, and what it computes where the mint has one;
/// - for a mayhem coin, one transfer of the quote and 3,364 units less;
/// - on a pool of an earlier layout, what extending its account burns,
///   and what moving the rent it lacks does.
///
/// Each is read off the accounts when the pool is opened, and again
/// when it is opened again.
#[test]
fn a_leg_counts_its_transfers_by_their_mints_and_what_the_pool_is() {
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let there = |chain: Chain| chain.with(accumulator, PROGRAM, &[0; ACCUMULATOR_LEN], 1);
    // What a buy of a pinned spend, a buy of a pinned output and a sale
    // declare on the pool at `key`.
    let declared = |chain: &Chain, key: Address, coin: Address, quote: Address| -> [u32; 3] {
        let pool = open(chain, key);
        let again = pool.reopen(chain).unwrap().unwrap();
        let of = |input: Address, mode: Mode| LegReq {
            mode,
            ..request(&pool, input, 1_000_000, 1_000)
        };
        [
            of(quote, Mode::ExactIn),
            of(quote, Mode::ExactOut),
            of(coin, Mode::ExactIn),
        ]
        .map(|req| {
            let units = pool.leg(&req, chain, &CLOCK).unwrap().compute_units;
            assert_eq!(
                again.leg(&req, chain, &CLOCK).unwrap().compute_units,
                units,
                "a pool opened again"
            );
            units
        })
    };
    let more = |units: [u32; 3], by: i64| units.map(|units| i64::from(units) + by);
    let wide = |units: [u32; 3]| units.map(i64::from);

    // The pool quoted in SOL: the coin under Token-2022, wrapped SOL
    // under SPL Token.
    let sol = there(sol_chain());
    let on_sol = |chain: &Chain| declared(chain, SOL_POOL_KEY, SOL_COIN, WRAPPED_SOL_MINT);
    let tries = 1_500 * second_family_tries_beyond(&TRADER);
    let as_recorded = on_sol(&sol);
    assert_eq!(as_recorded, SECOND_FAMILY.map(|units| units + tries));
    let coin = |owner: Address, data: &[u8]| sol.clone().with(SOL_COIN, owner, data, 1);
    for (what, chain, moved) in [
        // Under Token-2022 with no extension.
        (
            "no extension",
            coin(TOKEN_2022_PROGRAM, &plain_mint(7)),
            2_031,
        ),
        // Three extensions a transfer does not look for: 2,545 units
        // and four looks through the three, and a unit for 318 bytes.
        (
            "three extensions",
            coin(
                TOKEN_2022_PROGRAM,
                &mint_with(7, &[(3, vec![1; 32]), (25, vec![0; 56]), (10, vec![0; 52])]),
            ),
            2_545 + 54 * 12 + 1,
        ),
        // A pause that is off: four looks at it, an entry more on each
        // of the two accounts, looked past twice on each, and the flag
        // read.
        (
            "a pause, off",
            coin(TOKEN_2022_PROGRAM, &mint_with(7, &[pausable(false)])),
            2_545 + 54 * 8 + 14,
        ),
        // The recorded mint with 5,000 bytes after its extensions: each
        // of the four looks ends on them, and the mint is 21 times 250
        // bytes.
        (
            "5,000 bytes more",
            coin(
                TOKEN_2022_PROGRAM,
                &[SOL_POOL_BASE_MINT, &[0u8; 5_000][..]].concat(),
            ),
            2_977 + 4 * 39 + 21,
        ),
    ] {
        assert_eq!(
            wide(on_sol(&chain)),
            more(as_recorded, moved - i64::from(COIN_MOVED)),
            "{what}"
        );
    }
    // A coin under SPL Token: 105 units, as any mint there but wrapped
    // SOL; and a wallet's account of it carries no extension, its owner
    // its delegate 6 units and 1 for clearing it where they were 326 and
    // 8, which only a sale moves the coin from.
    let by = |units: u32, wallets: u32| {
        i64::from(units) + 105 - i64::from(COIN_MOVED) - i64::from(wallets)
    };
    assert_eq!(
        wide(on_sol(&coin(TOKEN_PROGRAM, &plain_mint(7)))),
        [
            by(as_recorded[0], COIN_TO_A_WALLET),
            by(as_recorded[1], COIN_TO_A_WALLET),
            by(
                as_recorded[2],
                COIN_FROM_A_WALLET + COIN_CLEARED - SOL_FROM_A_WALLET - SOL_CLEARED
            ),
        ],
        "a coin under SPL Token"
    );
    // A mayhem coin: one transfer of wrapped SOL less, from the trader's
    // account on a buy, and 2,994 units less.
    let mayhem = sol.clone().patched(&SOL_POOL_KEY, 243, &[1]);
    let less = -2_994 - i64::from(SOL_MOVED);
    assert_eq!(
        wide(on_sol(&mayhem)),
        [
            i64::from(as_recorded[0]) + less - i64::from(SOL_FROM_A_WALLET),
            i64::from(as_recorded[1]) + less - i64::from(SOL_FROM_A_WALLET),
            i64::from(as_recorded[2]) + less,
        ]
    );
    // A coin that pays cashback: the first family's numbers and its
    // four transfers of wrapped SOL.
    let first = sol.clone().patched(&SOL_POOL_KEY, 244, &[1]);
    let first_tries = 1_500 * first_family_tries_beyond(&first, &TRADER);
    assert_eq!(
        on_sol(&first),
        FIRST_FAMILY.map(|units| units + first_tries)
    );
    // A pool of an earlier layout, 245 bytes of its 287: the swap that
    // finds it short extends it, and moves the rent it lacks where its
    // lamports do not cover the longer account's: 415 bytes at 5,080
    // lamports. Both are declared from the pool as it was opened, the
    // extension by its length: 544 units up to 269 bytes, 624 from 270.
    let rent = 2_108_200;
    assert_eq!(dad_token::rent::exempt(287, 5_080), rent);
    for (len, extending) in [(245, 544), (269, 544), (270, 624), (286, 624)] {
        for (lamports, burns) in [
            (rent, extending),
            (rent + 5, extending),
            (rent - 1, extending + 1_978),
            (1, extending + 1_978),
        ] {
            let short = sol
                .clone()
                .with(SOL_POOL_KEY, PROGRAM, &SOL_POOL[..len], lamports);
            assert_eq!(
                wide(on_sol(&short)),
                more(as_recorded, burns),
                "a pool of {len} bytes holding {lamports}"
            );
        }
    }

    // The pool quoted in a token: both mints under Token-2022, the
    // quote's with a hook that names no program, a metadata pointer and
    // metadata. A leg declares the quote's transfer twice, and 23 units
    // for each of its three extensions the program looks past.
    let token = there(token_chain());
    let on_token = |chain: &Chain| declared(chain, TOKEN_POOL_KEY, TOKEN_COIN, TOKEN_QUOTE);
    let as_recorded = on_token(&token);
    let quote = |data: &[u8]| token.clone().with(TOKEN_QUOTE, TOKEN_2022_PROGRAM, data, 1);
    let with = |entry: (u16, Vec<u8>)| {
        let mut data = TOKEN_POOL_QUOTE_MINT.to_vec();
        data.extend_from_slice(&entry.0.to_le_bytes());
        data.extend_from_slice(&(entry.1.len() as u16).to_le_bytes());
        data.extend_from_slice(&entry.1);
        data
    };
    // What a transfer of the recorded quote is declared at: a look of
    // three entries for the fee, the pause and the delegate, of one for
    // the hook, an entry more on each account, the hook read; and a
    // unit for its 474 bytes.
    let recorded_quote = 2_545 + 54 * (3 * 3 + 1 + 4) + 19 + 1;
    for (what, chain, moved, look) in [
        // No extension: 2,031 units, and nothing to look through.
        ("no extension", quote(&plain_mint(7)), 2_031, 0),
        // A fee neither schedule of which takes anything, after the
        // three: the fee's look goes to the fourth, the others past it,
        // each account carries an entry more, and the mint is 586
        // bytes; the program looks to it too, and computes it.
        (
            "a fee that takes nothing",
            quote(&with(transfer_fee(0))),
            2_545 + 54 * (3 * 4 + 1 + 8) + 206 + 19 + 2,
            23 * 4 + 113,
        ),
        // A fee that names a rate from a later epoch on: declared at the
        // most the token program and the venue's burn for a fee.
        (
            "a fee from a later epoch",
            quote(&with(transfer_fee_from(CLOCK.epoch + 5, 0, 100))),
            2_545 + 54 * (3 * 4 + 1 + 8) + 592 + 54 + 19 + 2,
            23 * 4 + 1_265,
        ),
        // Eight bytes after the last extension: the three looks that
        // find nothing end on them, and the program's own does.
        (
            "eight bytes more",
            quote(&[TOKEN_POOL_QUOTE_MINT, &[0u8; 8][..]].concat()),
            recorded_quote + 3 * 39,
            23 * 3 + 3,
        ),
    ] {
        let by = 2 * (moved - recorded_quote) + look - 23 * 3;
        assert_eq!(wide(on_token(&chain)), more(as_recorded, by), "{what}");
    }
    // Under the first family the quote moves four times.
    let first = token.clone().patched(&TOKEN_POOL_KEY, 244, &[1]);
    let cashback = on_token(&first);
    let heavier = first
        .clone()
        .with(TOKEN_QUOTE, TOKEN_2022_PROGRAM, &with(transfer_fee(0)), 1);
    let moved = 2_545 + 54 * (3 * 4 + 1 + 8) + 206 + 19 + 2;
    assert_eq!(
        wide(on_token(&heavier)),
        more(cashback, 4 * (moved - recorded_quote) + 23 + 113)
    );
    // A pool opened before its mint was written with more declares
    // what it read then, until it is opened again.
    let opened = open(&token, TOKEN_POOL_KEY);
    let since = quote(&with(transfer_fee(0)));
    let req = request(&opened, TOKEN_QUOTE, 1_000_000, 1_000);
    assert_eq!(
        opened.leg(&req, &since, &CLOCK).unwrap().compute_units,
        as_recorded[0]
    );
    let again = opened.reopen(&since).unwrap().unwrap();
    assert_eq!(
        i64::from(again.leg(&req, &since, &CLOCK).unwrap().compute_units),
        i64::from(as_recorded[0]) + 2 * (moved - recorded_quote) + 23 + 113
    );
}

/// **A pool of a coin that pays cashback trades with the first family**:
/// the pool's side of it is derived when the pool is opened, the
/// accumulator's token account with the wallet's side, and every token
/// account the program would otherwise create inside the swap is asked
/// for, but the wrapped-SOL accounts of the wallets the config lists,
/// which each of them holds.
#[test]
fn a_cashback_pool_is_traded_with_the_first_family() {
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let chain = sol_chain().patched(&SOL_POOL_KEY, 244, &[1]).with(
        accumulator,
        PROGRAM,
        &[0; ACCUMULATOR_LEN],
        1,
    );
    let pool = open(&chain, SOL_POOL_KEY);
    let on_chain = PoolState::decode(&chain.held[&SOL_POOL_KEY].data).unwrap();
    let creator = on_chain.coin_creator.unwrap();
    let (wallet, buyback_quote) = buyback(&SOL_POOL_KEY, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT);
    let quote_ata = |owner: &Address| ata(owner, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT);
    let user_base = ata(&TRADER, &TOKEN_2022_PROGRAM, &SOL_COIN);
    let user_quote = quote_ata(&TRADER);
    let named = trade::Accounts {
        pool: SOL_POOL_KEY,
        trader: TRADER,
        base_mint: SOL_COIN,
        quote_mint: WRAPPED_SOL_MINT,
        base_token_program: TOKEN_2022_PROGRAM,
        quote_token_program: TOKEN_PROGRAM,
        user_base,
        user_quote,
        pool_base: SOL_BASE_VAULT,
        pool_quote: SOL_QUOTE_VAULT,
        user_volume_accumulator: accumulator,
        buyback_quote,
    };
    let fee_recipient = at("62qc2CNXwrYqQScmEdiZFFAnJR262PxWEuNQtxfafNgV");
    let vault_authority = program::creator_vault_authority(&creator).unwrap();
    let more = FirstFamily {
        protocol_fee_recipient: fee_recipient,
        protocol_fee_recipient_quote: quote_ata(&fee_recipient),
        creator_vault_authority: vault_authority,
        creator_vault_quote: quote_ata(&vault_authority),
        buyback_wallet: wallet,
        accumulator_quote: Some(quote_ata(&accumulator)),
        pool_v2: program::pool_v2(&SOL_COIN),
    };
    let buy = request(&pool, WRAPPED_SOL_MINT, 5_000_000, 1_000_000);
    let leg = pool.leg(&buy, &chain, &CLOCK).unwrap();
    assert_eq!(
        leg.swap,
        trade::first_family(
            &named,
            &more,
            Amounts::BuyExactIn {
                quote: 5_000_000,
                min_base: 990_000,
            }
        )
    );
    assert_eq!(leg.swap.data.len(), 25);
    assert_eq!(leg.amount_in_at, Some(8));
    // A buy of a pinned spend of the first family, and 1,500 units for
    // each try beyond the first of the eight addresses the program
    // derives for it ([`a_leg_counts_the_tries_of_every_address_its_swap_derives`]).
    // It asks for twice the token accounts of the second family, and
    // what their creations burn is not in a leg's number.
    let swap = FIRST_FAMILY[0] + 1_500 * first_family_tries_beyond(&chain, &TRADER);
    assert_eq!((leg.payer_rent, leg.compute_units), (0, swap));
    let first = pool
        .leg(&buy, &chain.clone().knowing_absent(accumulator), &CLOCK)
        .unwrap();
    assert_eq!(
        (first.before.len(), first.payer_rent, first.compute_units),
        (1, 1_346_200, swap + 15_497)
    );
    let asked: Vec<(Address, Address)> = leg
        .token_accounts
        .iter()
        .map(|a| (a.address, a.owner))
        .collect();
    assert_eq!(
        asked,
        [
            (user_base, TRADER),
            (user_quote, TRADER),
            (more.creator_vault_quote, vault_authority),
            (quote_ata(&accumulator), accumulator),
        ]
    );
    assert!(leg
        .token_accounts
        .iter()
        .skip(1)
        .all(|a| a.mint == WRAPPED_SOL_MINT && a.token_program == TOKEN_PROGRAM));
    let sale = request(&pool, SOL_COIN, 3_000_000_000, 50_000);
    let leg = pool.leg(&sale, &chain, &CLOCK).unwrap();
    assert_eq!(
        leg.swap,
        trade::first_family(
            &named,
            &more,
            Amounts::Sell {
                base: 3_000_000_000,
                min_quote: 49_500,
            }
        )
    );
    // The trader's two, the creator vault's and the accumulator's: on a
    // quote of wrapped SOL the listed wallets hold their accounts.
    assert_eq!(leg.token_accounts.len(), 4);
    let pinned = LegReq {
        mode: Mode::ExactOut,
        ..buy
    };
    let leg = pool.leg(&pinned, &chain, &CLOCK).unwrap();
    assert_eq!(
        leg.swap,
        trade::first_family(
            &named,
            &more,
            Amounts::BuyExactOut {
                base: 1_000_000,
                max_quote: 5_050_000,
            }
        )
    );
    assert_eq!(leg.amount_in_at, None);
    check::descriptor(&MODULE, &*pool, &buy, &OTHER_WALLET, &chain, &CLOCK).unwrap();
    check::descriptor(&MODULE, &*pool, &sale, &OTHER_WALLET, &chain, &CLOCK).unwrap();

    // A mayhem pool pays its protocol fee to another wallet of the config.
    let mayhem = chain.clone().patched(&SOL_POOL_KEY, 243, &[1]);
    let pool = open(&mayhem, SOL_POOL_KEY);
    let reserved = at("GesfTA3X2arioaHp8bbKdjG9vJtskViWACZoYvxp4twS");
    let leg = pool.leg(&buy, &mayhem, &CLOCK).unwrap();
    assert_eq!(leg.swap.accounts[9].pubkey, reserved);
    assert_eq!(leg.swap.accounts[10].pubkey, quote_ata(&reserved));
    // The recipient is the config's as it is now, as the buyback wallet
    // is: the config's first recipient written anew.
    let moved = chain.clone().patched(&GLOBAL_CONFIG, 57, &[8; 32]);
    let pool = open(&chain, SOL_POOL_KEY);
    let leg = pool.leg(&buy, &moved, &CLOCK).unwrap();
    assert_eq!(leg.swap.accounts[9].pubkey, key(8));
    assert_eq!(leg.swap.accounts[10].pubkey, quote_ata(&key(8)));
    // A config that names none has no leg of this family.
    let unnamed = chain
        .clone()
        .with(GLOBAL_CONFIG, PROGRAM, &GLOBAL_CONFIG_BYTES[..57], 1);
    assert!(matches!(
        pool.leg(&buy, &unnamed, &CLOCK),
        Err(Decline::Config(_))
    ));
    let mayhem_pool = open(&mayhem, SOL_POOL_KEY);
    let short = mayhem
        .clone()
        .with(GLOBAL_CONFIG, PROGRAM, &GLOBAL_CONFIG_BYTES[..385], 1);
    assert!(matches!(
        mayhem_pool.leg(&buy, &short, &CLOCK),
        Err(Decline::Config(_))
    ));
}

/// **A pool of an earlier, shorter layout is extended by the swap**, and
/// what its lamports lack for the rent of its whole length is the leg's
/// to declare: a pool cut to each length it has had, holding more than
/// that rent, exactly it, and less.
#[test]
fn a_short_pool_declares_what_its_account_lacks() {
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    // 287 bytes and the 128 the runtime counts, at 5,080 lamports a byte.
    let whole = 2_108_200;
    assert_eq!(dad_token::rent::exempt(PoolState::LEN, 5_080), whole);
    for len in [211usize, 245, 286, 287, 301] {
        for lamports in [whole + 1, whole, whole - 1, 1_722_120, 0] {
            let chain = sol_chain()
                .with(SOL_POOL_KEY, PROGRAM, &SOL_POOL[..len], lamports)
                .with(accumulator, PROGRAM, &[0; ACCUMULATOR_LEN], 1);
            let pool = open(&chain, SOL_POOL_KEY);
            let lacking = if len < PoolState::LEN {
                whole.saturating_sub(lamports)
            } else {
                0
            };
            let req = request(&pool, WRAPPED_SOL_MINT, 1_000_000, 1_000);
            let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
            assert_eq!(leg.payer_rent, lacking, "{len} bytes, {lamports} lamports");
            // With the accumulator to create too, the two add up.
            let first = pool
                .leg(&req, &chain.clone().knowing_absent(accumulator), &CLOCK)
                .unwrap();
            assert_eq!(first.payer_rent, lacking + 1_346_200, "{len} {lamports}");
            // At the ceiling where the caller does not hold the rate.
            let unknown = pool
                .leg(&req, &chain.clone().without(&RENT_SYSVAR), &CLOCK)
                .unwrap();
            let at_ceiling = if len < PoolState::LEN {
                ((287 + 128) * 6_960u64).saturating_sub(lamports)
            } else {
                0
            };
            assert_eq!(unknown.payer_rent, at_ceiling, "{len} {lamports}");
        }
    }
}

/// **Another payer creates the accumulator ahead of the swap unless the
/// caller holds one that is there**: also for a caller that does not hold
/// it, whose leg the trader's own swap would otherwise create it in, out
/// of the trader's lamports. The swap is the trader's own instruction.
#[test]
fn another_payer_creates_the_accumulator_it_is_not_known_to_have() {
    let chain = sol_chain();
    let pool = open(&chain, SOL_POOL_KEY);
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let own = request(&pool, WRAPPED_SOL_MINT, 1_000_000, 1_000);
    let req = LegReq {
        payer: PAYER,
        ..own
    };
    let init = trade::init_user_volume_accumulator(&PAYER, &TRADER, &accumulator);
    let rent = 1_346_200;
    let leg = |chain: &Chain| pool.leg(&req, chain, &CLOCK).unwrap();
    // The swap, and its three addresses at the tries they take; the
    // creation at what it meets, at an address of one try.
    let swap = SECOND_FAMILY[0] + 3 * 1_500;
    assert_eq!(tries_beyond(&accumulator_seeds(&TRADER), &PROGRAM), 0);
    let there = leg(&chain.clone().with(accumulator, PROGRAM, &[0; 137], 1));
    assert_eq!(
        (there.before.len(), there.payer_rent, there.compute_units),
        (0, 0, swap)
    );
    let absent = leg(&chain.clone().knowing_absent(accumulator));
    assert_eq!(absent.before, std::slice::from_ref(&init));
    assert_eq!(
        (absent.payer_rent, absent.compute_units),
        (rent, swap + 15_497)
    );
    // Paid ahead, by the creation first: none of it in the swap.
    assert_eq!((absent.rent_ahead, absent.rent_in_swap()), (rent, 0));
    for (funded, lacking) in [(1u64, rent - 1), (rent - 1, 1), (rent, 0), (rent + 9, 0)] {
        let sent = leg(&chain.clone().with(accumulator, SYSTEM_PROGRAM, &[], funded));
        assert_eq!(sent.before, std::slice::from_ref(&init), "{funded}");
        assert_eq!(
            (sent.payer_rent, sent.compute_units),
            (lacking, swap + 19_051),
            "{funded}"
        );
        assert_eq!(sent.rent_ahead, lacking, "{funded}");
    }
    // Not held: created first all the same, its whole rent declared and
    // its compute at the most a creation burns.
    let unknown = leg(&chain);
    assert_eq!(unknown.before, std::slice::from_ref(&init));
    assert_eq!(
        (unknown.payer_rent, unknown.compute_units),
        (rent, swap + 19_051)
    );
    // Created first: all of it ahead.
    assert_eq!(unknown.rent_ahead, rent);
    // The trader's own leg for that caller has the trader create it
    // first, the same way.
    let the_traders = pool.leg(&own, &chain, &CLOCK).unwrap();
    assert_eq!(the_traders.before.len(), 1);
    assert_eq!(the_traders.rent_ahead, rent);
    assert_eq!(
        (the_traders.payer_rent, the_traders.compute_units),
        (rent, swap + 19_051)
    );
    // One swap, whoever pays and whatever is held of the accumulator.
    for other in [&there, &absent, &unknown] {
        assert_eq!(other.swap, the_traders.swap);
    }
    // The payer never signs the swap, and the trader never the creation.
    assert!(unknown
        .swap
        .accounts
        .iter()
        .all(|meta| meta.pubkey != PAYER));
    assert!(!unknown.before[0].accounts[1].is_signer);
}

/// **Another payer sends a pool of an earlier layout what its account
/// lacks**, ahead of the swap and of the accumulator's creation: the rent
/// of the whole length less what the caller's copy of the account holds,
/// never more than that rent, and nothing to a pool of the whole length
/// or one that holds its rent. The number needs the chain's rate, and a
/// caller that does not hold it is told the sysvar's address. The trader
/// paying, nothing is sent: the swap takes it.
#[test]
fn another_payer_sends_a_short_pool_what_its_account_lacks() {
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    // 287 bytes and the 128 the runtime counts, at 5,080 lamports a byte.
    let whole = 2_108_200;
    assert_eq!(dad_token::rent::exempt(PoolState::LEN, 5_080), whole);
    for len in [211usize, 245, 269, 270, 286, 287, 301] {
        for lamports in [u64::MAX, whole + 1, whole, whole - 1, 1_722_120, 1, 0] {
            let what = format!("{len} bytes, {lamports} lamports");
            let chain = sol_chain()
                .with(SOL_POOL_KEY, PROGRAM, &SOL_POOL[..len], lamports)
                .with(accumulator, PROGRAM, &[0; ACCUMULATOR_LEN], 1);
            let pool = open(&chain, SOL_POOL_KEY);
            let short = len < PoolState::LEN;
            let lacking = if short {
                whole.saturating_sub(lamports)
            } else {
                0
            };
            assert!(lacking <= whole, "{what}");
            // The swap, its three addresses at the tries they take, and
            // on a short pool what extending it burns, by its length, and
            // moving the rent where the copy says its lamports do not
            // cover it.
            let extending = if len < 270 { 544 } else { 624 };
            let swap = SECOND_FAMILY[0]
                + 3 * 1_500
                + match (short, lacking) {
                    (false, _) => 0,
                    (true, 0) => extending,
                    (true, _) => extending + 1_978,
                };
            let own = request(&pool, WRAPPED_SOL_MINT, 1_000_000, 1_000);
            let req = LegReq {
                payer: PAYER,
                ..own
            };
            let sent = trade::pay_the_pools_rent(&PAYER, &SOL_POOL_KEY, lacking);
            let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
            if lacking > 0 {
                assert_eq!(leg.before, std::slice::from_ref(&sent), "{what}");
                assert_eq!(leg.compute_units, swap + 150, "{what}");
            } else {
                assert!(leg.before.is_empty(), "{what}");
                assert_eq!(leg.compute_units, swap, "{what}");
            }
            assert_eq!(leg.payer_rent, lacking, "{what}");
            // Sent ahead: none of it in the swap.
            assert_eq!(leg.rent_ahead, lacking, "{what}");
            // With the accumulator to create too: after the transfer.
            let init = trade::init_user_volume_accumulator(&PAYER, &TRADER, &accumulator);
            // Known absent, the creation of an empty address; not held, the
            // most a creation burns.
            for (held, creation) in [
                (chain.clone().knowing_absent(accumulator), 15_497),
                (chain.clone().without(&accumulator), 19_051),
            ] {
                let first = pool.leg(&req, &held, &CLOCK).unwrap();
                if lacking > 0 {
                    assert_eq!(first.before, [sent.clone(), init.clone()], "{what}");
                    assert_eq!(first.compute_units, swap + creation + 150, "{what}");
                } else {
                    assert_eq!(first.before, std::slice::from_ref(&init), "{what}");
                    assert_eq!(first.compute_units, swap + creation, "{what}");
                }
                assert_eq!(first.payer_rent, lacking + 1_346_200, "{what}");
                assert_eq!(first.rent_ahead, first.payer_rent, "{what}");
                assert_eq!(first.swap, leg.swap, "{what}");
            }
            // The trader paying: the same swap, the same rent declared,
            // and nothing sent.
            let the_traders = pool.leg(&own, &chain, &CLOCK).unwrap();
            assert!(the_traders.before.is_empty(), "{what}");
            assert_eq!(
                (the_traders.payer_rent, the_traders.compute_units),
                (lacking, swap),
                "{what}"
            );
            // Taken inside the swap.
            assert_eq!(the_traders.rent_ahead, 0, "{what}");
            assert_eq!(the_traders.swap, leg.swap, "{what}");
            // Without the chain's rate: no number to send to a pool of
            // an earlier layout, and none needed for one of the whole
            // length.
            let unrated = pool.leg(&req, &chain.clone().without(&RENT_SYSVAR), &CLOCK);
            let no_sysvar = pool.leg(&req, &chain.clone().knowing_absent(RENT_SYSVAR), &CLOCK);
            let unread = pool.leg(
                &req,
                &chain.clone().with(RENT_SYSVAR, key(0), &[1, 2, 3], 1),
                &CLOCK,
            );
            assert_eq!(
                unread,
                Err(Decline::Config("the Rent sysvar does not read")),
                "{what}"
            );
            if short {
                assert_eq!(unrated, Err(Decline::NotHeld(RENT_SYSVAR)), "{what}");
                assert_eq!(no_sysvar, Err(Decline::Absent(RENT_SYSVAR)), "{what}");
            } else {
                for leg in [unrated, no_sysvar] {
                    let leg = leg.unwrap();
                    assert!(leg.before.is_empty(), "{what}");
                    assert_eq!(leg.payer_rent, 0, "{what}");
                }
            }
        }
    }
}

/// **What is paid ahead of the swap follows the payer, and not the
/// recipient.** On a pool of an earlier layout that lacks some of its
/// rent, for a caller that does not hold the trader's accumulator, a buy
/// with its spend pinned, a buy with its coins pinned and a sale: a leg
/// the trader pays for carries nothing ahead of the swap, whoever
/// receives, and needs no rate; a leg another wallet pays for carries the
/// transfer and the creation, whoever receives: the trader, the payer
/// itself, or a third wallet.
#[test]
fn what_is_paid_ahead_of_the_swap_follows_the_payer_and_not_the_recipient() {
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let (whole, held, rent) = (2_108_200u64, 1_722_120u64, 1_346_200u64);
    let lacking = whole - held;
    let chain = sol_chain().with(SOL_POOL_KEY, PROGRAM, &SOL_POOL[..211], held);
    let unrated = chain.clone().without(&RENT_SYSVAR);
    let pool = open(&chain, SOL_POOL_KEY);
    let sent = trade::pay_the_pools_rent(&PAYER, &SOL_POOL_KEY, lacking);
    let init = trade::init_user_volume_accumulator(&PAYER, &TRADER, &accumulator);
    for ((input, mode), own_units) in [
        (WRAPPED_SOL_MINT, Mode::ExactIn),
        (WRAPPED_SOL_MINT, Mode::ExactOut),
        (SOL_COIN, Mode::ExactIn),
    ]
    .into_iter()
    .zip(SECOND_FAMILY)
    {
        // The swap, its three addresses at the tries they take, what
        // extending the pool burns and moving the rent it lacks; and the
        // creation of an address the caller does not hold, at the most
        // one burns.
        let declared = own_units + 3 * 1_500 + 544 + 1_978 + 19_051;
        let own = LegReq {
            mode,
            ..request(&pool, input, 1_000_000, 1_000)
        };
        for recipient in [TRADER, OTHER_WALLET, PAYER] {
            let what = format!("{input} {mode:?} for {recipient}");
            // The trader pays: the swap takes what the pool lacks, the
            // accumulator not held is created first, and the leg declares
            // both, at the ceiling for a caller without the rate.
            let req = LegReq { recipient, ..own };
            let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
            assert_eq!(leg.before.len(), 1, "{what}");
            assert_eq!(
                (leg.payer_rent, leg.compute_units),
                (lacking + rent, declared),
                "{what}"
            );
            let at_the_ceiling = pool.leg(&req, &unrated, &CLOCK).unwrap();
            assert_eq!(at_the_ceiling.before.len(), 1, "{what}");
            assert_eq!(
                at_the_ceiling.payer_rent,
                (287 + 128) * 6_960 - held + (137 + 128) * 6_960,
                "{what}"
            );
            // Another wallet pays: both ahead of the swap, and the rate
            // needed.
            let req = LegReq {
                payer: PAYER,
                recipient,
                ..own
            };
            let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
            assert_eq!(leg.before, [sent.clone(), init.clone()], "{what}");
            assert_eq!(
                (leg.payer_rent, leg.compute_units),
                (lacking + rent, declared + 150),
                "{what}"
            );
            assert_eq!(
                pool.leg(&req, &unrated, &CLOCK),
                Err(Decline::NotHeld(RENT_SYSVAR)),
                "{what}"
            );
        }
    }
}

/// **A `Rent` sysvar that gives no rate gives no leg, whoever pays; at
/// the highest rate it is read at, the payer sends what the copy says.**
/// What another payer sends a pool is counted at the rate of the caller's
/// copy of the sysvar, and the program keeps what it is sent: so the
/// sysvar is read at no more than the highest rate mainnet has charged,
/// and the most a wrong copy costs is what that rate says. The pools are
/// of each earlier layout, holding the rent of their own length at 6,960
/// lamports a byte, and one of the whole length: at the chain's 5,080
/// they lack nothing.
///
/// No rate is a rate above 6,960, however the sysvar spells it; a
/// threshold the runtime needs floating point for; and bytes that are
/// not the sysvar's. The decline says which of the three it is, in the
/// reader's words, the same for another payer and for the trader, on a
/// pool of any length: the leg's rent is budgeted at the rate too.
#[test]
fn a_rent_sysvar_that_gives_no_rate_has_no_leg_and_the_highest_rate_sends_what_it_says() {
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let sysvar = |rate: u64, threshold: f64| {
        let mut d = rate.to_le_bytes().to_vec();
        d.extend_from_slice(&threshold.to_le_bytes());
        d.push(50);
        d
    };
    // Three reasons, three sentences: a rate above the ceiling, which a
    // stale ceiling gives mainnet's own sysvar too, is not said as bytes
    // that do not read.
    let (above, threshold, not_the_sysvar) = (
        "the Rent sysvar's rate is above the highest mainnet has charged, \
         LAMPORTS_PER_BYTE_CEILING",
        "the Rent sysvar's threshold is neither one nor two",
        "the Rent sysvar does not read",
    );
    assert_eq!(
        [
            NoRate::AboveTheCeiling.reason(),
            NoRate::Threshold.reason(),
            NoRate::NotTheSysvar.reason()
        ],
        [above, threshold, not_the_sysvar]
    );
    for (len, at_the_highest) in [
        (211usize, 528_960u64),
        (245, 292_320),
        (261, 180_960),
        (287, 0),
    ] {
        let held = (len as u64 + 128) * 6_960;
        let chain = sol_chain()
            .with(SOL_POOL_KEY, PROGRAM, &SOL_POOL[..len], held)
            .with(accumulator, PROGRAM, &[0; ACCUMULATOR_LEN], 1);
        let pool = open(&chain, SOL_POOL_KEY);
        let own = request(&pool, WRAPPED_SOL_MINT, 1_000_000, 1_000);
        let req = LegReq {
            payer: PAYER,
            ..own
        };
        // At the chain's rate nothing is lacking, and nothing is sent.
        let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
        assert!(leg.before.is_empty(), "{len}");
        assert_eq!(leg.payer_rent, 0, "{len}");
        // At the highest rate, spelt either way: what the copy says.
        for (rate, threshold) in [(6_960, 1.0), (3_480, 2.0)] {
            let what = format!("{len} bytes, {rate} at a threshold of {threshold}");
            let copy = chain
                .clone()
                .with(RENT_SYSVAR, key(0), &sysvar(rate, threshold), 1);
            let leg = pool.leg(&req, &copy, &CLOCK).unwrap();
            if at_the_highest > 0 {
                assert_eq!(
                    leg.before,
                    [trade::pay_the_pools_rent(
                        &PAYER,
                        &SOL_POOL_KEY,
                        at_the_highest
                    )],
                    "{what}"
                );
            } else {
                assert!(leg.before.is_empty(), "{what}");
            }
            assert_eq!(leg.payer_rent, at_the_highest, "{what}");
            // The trader paying declares it and sends nothing.
            let the_traders = pool.leg(&own, &copy, &CLOCK).unwrap();
            assert!(the_traders.before.is_empty(), "{what}");
            assert_eq!(the_traders.payer_rent, at_the_highest, "{what}");
        }
        // No rate, and no leg, whoever pays and whatever the pool's
        // length.
        let (mut a_byte_short, mut a_byte_over) = (sysvar(5_080, 1.0), sysvar(5_080, 1.0));
        a_byte_short.pop();
        a_byte_over.push(0);
        for (why, bytes, said) in [
            ("6,961 a byte", sysvar(6_961, 1.0), above),
            ("3,481 at a threshold of two", sysvar(3_481, 2.0), above),
            ("1,000,000,000 a byte", sysvar(1_000_000_000, 1.0), above),
            ("the most a number can be", sysvar(u64::MAX, 1.0), above),
            (
                "the most a number can be, twice",
                sysvar(u64::MAX, 2.0),
                above,
            ),
            (
                "a threshold of one and a half",
                sysvar(5_080, 1.5),
                threshold,
            ),
            ("a threshold of nothing", sysvar(5_080, 0.0), threshold),
            (
                "a rate above the highest at a threshold of one and a half",
                sysvar(6_961, 1.5),
                threshold,
            ),
            ("a byte short of the sysvar", a_byte_short, not_the_sysvar),
            ("a byte over it", a_byte_over, not_the_sysvar),
            ("no bytes", Vec::new(), not_the_sysvar),
        ] {
            let copy = chain.clone().with(RENT_SYSVAR, key(0), &bytes, 1);
            for req in [req, own] {
                assert_eq!(
                    pool.leg(&req, &copy, &CLOCK),
                    Err(Decline::Config(said)),
                    "{len} bytes, {why}, {} paying",
                    req.payer
                );
            }
        }
        // A caller that does not hold the sysvar is not one whose sysvar
        // gives no rate: its leg is budgeted at the highest rate, and only
        // a number to send a pool is missing.
        for chain in [
            chain.clone().without(&RENT_SYSVAR),
            chain.clone().knowing_absent(RENT_SYSVAR),
        ] {
            let the_traders = pool.leg(&own, &chain, &CLOCK).unwrap();
            assert_eq!(the_traders.payer_rent, at_the_highest, "{len}");
            assert_eq!(
                pool.leg(&req, &chain, &CLOCK).is_ok(),
                len >= PoolState::LEN,
                "{len}"
            );
        }
    }
}

// --- a pool opened again ---------------------------------------------------------

/// A list of swaps, as quotes on `pool`: each way, both modes, from
/// nothing to more than a pool holds.
fn quotes(pool: &dyn Pool, chain: &Chain) -> Vec<Result<Quoted, Refusal>> {
    let pair = pool.pair();
    let mut all = Vec::new();
    for input in [pair.quote.mint, pair.base.mint] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            for amount in [
                0,
                1,
                1_000,
                5_000_000,
                1_000_000_000,
                3_000_000_000_000,
                u64::MAX / 3,
            ] {
                all.push(pool.quote(&Query {
                    accounts: chain,
                    clock: &CLOCK,
                    input,
                    amount,
                    mode,
                    walk: Walk::WIDEST,
                }));
            }
        }
    }
    all
}

/// The legs of a pool: each way and in each mode, for another wallet and
/// with another payer.
fn legs(pool: &dyn Pool, chain: &Chain) -> Vec<Result<dad_venue::Leg, Decline>> {
    let pair = pool.pair();
    let mut all = Vec::new();
    for input in [pair.quote.mint, pair.base.mint] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            all.push(pool.leg(
                &LegReq {
                    trader: TRADER,
                    recipient: OTHER_WALLET,
                    payer: PAYER,
                    input,
                    output: pair.other(&input).unwrap().mint,
                    amount_in: 1_000_000,
                    amount_out: 1_000,
                    slippage_bps: 50,
                    mode,
                    walk_steps: None,
                    walk: Walk::WIDEST,
                },
                chain,
                &CLOCK,
            ));
        }
    }
    all
}

/// What a pool answers besides its quotes and its legs: who it is, and
/// what a swap each way reads.
fn answers(pool: &dyn Pool, chain: &Chain) -> String {
    let pair = pool.pair();
    let each: Vec<String> = [pair.base.mint, pair.quote.mint]
        .into_iter()
        .map(|input| {
            format!(
                "{:?} {:?}",
                pool.quotes_exact_out(&input),
                pool.reads(&input, Walk::WIDEST, chain)
            )
        })
        .collect();
    format!("{} {pair:?} {each:?}", pool.key())
}

/// Everything a pool says on `chain`.
fn said(pool: &dyn Pool, chain: &Chain) -> String {
    format!(
        "{:?} {} {:?}",
        quotes(pool, chain),
        answers(pool, chain),
        legs(pool, chain)
    )
}

/// **The pool opened again from `first`, and the pool opened from
/// nothing, on the same accounts**: both a pool that says the same in
/// everything, or both the same refusal.
fn opened_again(
    first: &Arc<dyn Pool>,
    candidate: &Candidate,
    chain: &Chain,
) -> Result<String, Refusal> {
    let again = first.reopen(chain).expect("the module opens a pool again");
    let fresh = MODULE.open(candidate, chain);
    match (again, fresh) {
        (Ok(again), Ok(fresh)) => {
            let says = said(&*again, chain);
            assert_eq!(says, said(&*fresh, chain));
            Ok(says)
        }
        (Err(again), Err(fresh)) => {
            assert_eq!(again, fresh);
            Err(again)
        }
        (again, fresh) => panic!(
            "opened again: {:?}, from nothing: {:?}",
            again.map(|_| ()),
            fresh.map(|_| ())
        ),
    }
}

/// The token program that is not `program`.
fn other_token_program(program: &Address) -> Address {
    if *program == TOKEN_PROGRAM {
        TOKEN_2022_PROGRAM
    } else {
        TOKEN_PROGRAM
    }
}

/// The recorded pool quoted in SOL, written as a coin that pays cashback:
/// the pool the first family trades.
fn cashback_chain() -> Chain {
    sol_chain().patched(&SOL_POOL_KEY, 244, &[1])
}

/// The buyback list of the recorded config, turned by one place.
fn list_turned() -> Vec<u8> {
    let mut turned = GLOBAL_CONFIG_BYTES[643..643 + 32 * 8].to_vec();
    turned.rotate_left(32);
    turned
}

/// **A pool opened again answers as one opened from nothing**, on the same
/// accounts: the same quotes, the same reads, the same legs. And it is the
/// accounts as they are now that are read: at another state of the pool's
/// account or of the program's config, under another owner, not held, or
/// with a mint or the config not held, both answer the same pool or the
/// same refusal. What was derived from something the accounts no longer
/// say is not carried over: the pool names the address of what they say
/// now. The pool it was opened from still answers its own state.
#[test]
fn a_pool_opened_again_answers_as_one_opened_from_nothing() {
    let another_mint = key(0xB1);
    // The written states at which a pool says nothing it did not say.
    let mut unchanged = Vec::new();
    for (name, chain, at, base, quote) in [
        (
            "quoted in a token",
            token_chain(),
            TOKEN_POOL_KEY,
            TOKEN_COIN,
            TOKEN_QUOTE,
        ),
        (
            "quoted in SOL",
            sol_chain(),
            SOL_POOL_KEY,
            SOL_COIN,
            WRAPPED_SOL_MINT,
        ),
        (
            "cashback",
            cashback_chain(),
            SOL_POOL_KEY,
            SOL_COIN,
            WRAPPED_SOL_MINT,
        ),
    ] {
        // A mint that is neither of the pool's, held: an account that came
        // to name it is a pool of it.
        let chain = chain.with(
            another_mint,
            TOKEN_2022_PROGRAM,
            &mint_with(1_000_000_000_000_000, &[]),
            1,
        );
        let candidate = Candidate::account(at);
        let first = MODULE.open(&candidate, &chain).unwrap();
        let told = said(&*first, &chain);
        assert!(quotes(&*first, &chain).iter().any(Result::is_ok), "{name}");
        assert!(legs(&*first, &chain).iter().any(Result::is_ok), "{name}");
        assert_eq!(
            opened_again(&first, &candidate, &chain),
            Ok(told.clone()),
            "{name}"
        );

        // The accounts written since, one way at a time: the numbers a
        // swap moves, the pool's own rate, its coin creator, its kind, its
        // layout, its lamports, and the wallets the config names. Each
        // changes what the pool says, and the pool opened again says what
        // one opened from nothing does.
        let mut written: Vec<(&str, Chain)> = vec![
            (
                "the virtual reserve",
                chain
                    .clone()
                    .patched(&at, 245, &1_000_000_000_000i128.to_le_bytes()),
            ),
            (
                "the fees the vault holds",
                chain
                    .clone()
                    .patched(&at, 271, &u64::MAX.to_le_bytes())
                    .patched(&at, 279, &500_000_000u64.to_le_bytes()),
            ),
            (
                "a rate of its own",
                chain.clone().patched(&at, 261, &777u64.to_le_bytes()),
            ),
            (
                "another coin creator",
                chain.clone().patched(&at, 211, &[0xC7; 32]),
            ),
            (
                "mayhem, or no more",
                chain
                    .clone()
                    .patched(&at, 243, &[chain.held[&at].data[243] ^ 1]),
            ),
            (
                "an earlier layout, short of its rent",
                chain
                    .clone()
                    .with(at, PROGRAM, &chain.held[&at].data[..245], 1_000),
            ),
            (
                "the buyback list turned",
                chain.clone().patched(&GLOBAL_CONFIG, 643, &list_turned()),
            ),
            (
                "other fee recipients",
                chain
                    .clone()
                    .patched(&GLOBAL_CONFIG, 57, &[0xF1; 32])
                    .patched(&GLOBAL_CONFIG, 385, &[0xF2; 32]),
            ),
            (
                "a config with no buyback list",
                chain.clone().patched(&GLOBAL_CONFIG, 643, &[0; 32 * 8]),
            ),
            (
                "another base mint",
                chain.clone().patched(&at, 43, another_mint.as_ref()),
            ),
            (
                "another quote mint",
                chain.clone().patched(&at, 75, another_mint.as_ref()),
            ),
            // No mint changes hands between the token programs on chain.
            // Were one to, the token accounts derived for it under the
            // one program are not its accounts under the other.
            (
                "the quote mint under the other token program",
                chain
                    .clone()
                    .owned_by(&quote, other_token_program(&chain.held[&quote].owner)),
            ),
            (
                "the base mint under the other token program",
                chain
                    .clone()
                    .owned_by(&base, other_token_program(&chain.held[&base].owner)),
            ),
        ];
        // A coin that pays cashback, or no more: the other family.
        let flipped = chain.held[&at].data[244] ^ 1;
        written.push((
            "the other family",
            chain.clone().patched(&at, 244, &[flipped]),
        ));
        for (how, written) in &written {
            let now = opened_again(&first, &candidate, written)
                .unwrap_or_else(|refusal| panic!("{name}, {how}: {refusal}"));
            if now == said(&*first, written) {
                unchanged.push((name, *how));
            }
            // The pool it was opened from still answers its own state.
            assert_eq!(said(&*first, &chain), told, "{name}, {how}");
        }

        // Opened again from a pool that was itself opened again, at yet
        // another state: what the first one kept is not what the third
        // says where the accounts say otherwise.
        let (_, moved) = &written[3];
        let second = first.reopen(moved).unwrap().unwrap();
        for (how, written) in &written {
            assert!(
                opened_again(&second, &candidate, written).is_ok(),
                "{name}, {how}, from another coin creator"
            );
        }
        assert_eq!(
            opened_again(&second, &candidate, &chain),
            Ok(told.clone()),
            "{name}: back to the first state"
        );

        // A refusal for a refusal.
        let refused = |chain: Chain| opened_again(&first, &candidate, &chain).err();
        assert!(matches!(
            refused(chain.clone().owned_by(&at, TOKEN_PROGRAM)),
            Some(Refusal::Degenerate(_))
        ));
        assert_eq!(
            refused(chain.clone().without(&at)),
            Some(Refusal::NotHeld(at)),
            "{name}"
        );
        assert_eq!(
            refused(chain.clone().knowing_absent(at)),
            Some(Refusal::Absent(at)),
            "{name}"
        );
        assert_eq!(
            refused(chain.clone().with(at, PROGRAM, GLOBAL_CONFIG_BYTES, 1)),
            Some(Refusal::Degenerate("the account is not a pool")),
            "{name}"
        );
        for missing in [base, quote, GLOBAL_CONFIG] {
            assert_eq!(
                refused(chain.clone().without(&missing)),
                Some(Refusal::NotHeld(missing)),
                "{name}"
            );
        }
        assert_eq!(
            refused(
                chain
                    .clone()
                    .with(GLOBAL_CONFIG, PROGRAM, FEE_CONFIG_BYTES, 1)
            ),
            Some(Refusal::Degenerate(
                "the GlobalConfig account does not read"
            )),
            "{name}"
        );
        assert_eq!(
            refused(chain.clone().owned_by(&quote, SYSTEM_PROGRAM)),
            Some(Refusal::Degenerate("the mint is not a token program's")),
            "{name}"
        );
        assert_eq!(
            refused(chain.clone().patched(&at, 75, base.as_ref())),
            Some(Refusal::Degenerate("the pool's two mints are one")),
            "{name}"
        );
        // A coin that pays cashback with no coin creator is not a pool
        // opened, from a pool either.
        assert_eq!(
            refused(
                chain
                    .clone()
                    .patched(&at, 244, &[1])
                    .patched(&at, 211, &[0; 32])
            ),
            Some(Refusal::Unsupported(
                "a coin that pays cashback with no coin creator"
            )),
            "{name}"
        );
        assert_eq!(refused(chain.clone()), None, "{name}");

        // A pool found from a mint is held to that mint again: at a state
        // that names another base, it is not that mint's pool, where the
        // pool found by its address is the other mint's.
        let found = Candidate::of_mint(at, base);
        let from_mint = MODULE.open(&found, &chain).unwrap();
        assert_eq!(opened_again(&from_mint, &found, &chain), Ok(told.clone()));
        let (_, other_base) = &written[9];
        assert_eq!(
            opened_again(&from_mint, &found, other_base),
            Err(Refusal::Degenerate("the pool is not this mint's")),
            "{name}"
        );
        assert!(
            opened_again(&first, &candidate, other_base).is_ok(),
            "{name}"
        );
    }
    // Every written state changes what a pool says, but two kinds. What
    // is nothing to its family of swaps: the second names no vault of the
    // coin creator. And what the config names: a leg reads the config
    // when it is built, so the pool opened before the config moved
    // already names the wallets it has now. A coin in mayhem, or no
    // more, changes what every pool says: its swap makes one transfer of
    // the quote fewer and burns less, and its leg declares it so, also
    // where the pool is not charged by its market cap and reads no
    // supply.
    assert_eq!(
        unchanged,
        [
            ("quoted in a token", "another coin creator"),
            ("quoted in a token", "the buyback list turned"),
            ("quoted in a token", "other fee recipients"),
            ("quoted in a token", "a config with no buyback list"),
            ("quoted in SOL", "another coin creator"),
            ("quoted in SOL", "the buyback list turned"),
            ("quoted in SOL", "other fee recipients"),
            ("quoted in SOL", "a config with no buyback list"),
            ("cashback", "the buyback list turned"),
            ("cashback", "other fee recipients"),
            ("cashback", "a config with no buyback list"),
        ]
    );
}

/// **A pool derives an address once.** Opening one derives the pool's side
/// of a swap: two addresses, and six for a coin that pays cashback. After
/// it no quote, no list of reads and no pool opened again from this one
/// derives anything, while the accounts say what they said; a leg derives
/// the wallet's three or four, and nothing of the pool's. Where the
/// accounts come to say otherwise, what follows from it is derived, and
/// nothing else. A pool opened from nothing starts over.
#[test]
fn a_pool_derives_an_address_once() {
    use dad_token::pda::count::derived;
    for (name, chain, at, opening, wallets) in [
        // The pool authority of its base mint, and the buyback wallet's
        // token account.
        ("quoted in a token", token_chain(), TOKEN_POOL_KEY, 2, 3),
        ("quoted in SOL", sol_chain(), SOL_POOL_KEY, 2, 3),
        // And the fee recipient's token account, the creator vault and its
        // token account, the pool's second address; a leg also derives
        // the accumulator's token account.
        ("cashback", cashback_chain(), SOL_POOL_KEY, 6, 4),
    ] {
        let cashback = name == "cashback";
        let chain = chain.with(
            key(0xB1),
            TOKEN_2022_PROGRAM,
            &mint_with(1_000_000_000_000_000, &[]),
            1,
        );
        let candidate = Candidate::account(at);
        let mut before = derived();
        let mut since = || {
            let now = derived();
            let delta = now - before;
            before = now;
            delta
        };
        let first = MODULE.open(&candidate, &chain).unwrap();
        assert_eq!(since(), opening, "{name}: opened");
        let told = quotes(&*first, &chain);
        assert!(told.iter().any(Result::is_ok), "{name}");
        let read = answers(&*first, &chain);
        assert_eq!(since(), 0, "{name}: quoted and read");
        // A leg derives what is the wallet's, each time: the trader's and
        // the recipient's token accounts, the trader's accumulator.
        let built = legs(&*first, &chain);
        let built_legs = built.iter().filter(|leg| leg.is_ok()).count() as u64;
        assert_eq!(built_legs, 3, "{name}: a sale has no pinned output");
        // The one leg that is declined is declined before it derives.
        assert_eq!(since(), wallets * built_legs, "{name}: three legs");

        // Opened again, twice over: nothing is derived, and neither the
        // quotes nor the reads derive.
        let again = first.reopen(&chain).unwrap().unwrap();
        let again = again.reopen(&chain).unwrap().unwrap();
        assert_eq!(since(), 0, "{name}: opened again");
        assert_eq!(quotes(&*again, &chain), told, "{name}");
        assert_eq!(answers(&*again, &chain), read, "{name}");
        assert_eq!(since(), 0, "{name}: quoted after opening again");
        assert_eq!(legs(&*again, &chain), built, "{name}");
        assert_eq!(since(), wallets * built_legs, "{name}: its legs");

        // At another state of its numbers: nothing.
        let moved = chain
            .clone()
            .patched(&at, 245, &1_000_000_000_000i128.to_le_bytes())
            .patched(&at, 261, &777u64.to_le_bytes())
            .patched(&at, 271, &400_000_000u64.to_le_bytes());
        first.reopen(&moved).unwrap().unwrap();
        assert_eq!(since(), 0, "{name}: other numbers");
        // Another coin creator: its vault and the vault's token account,
        // on a pool that names them.
        let creator = chain.clone().patched(&at, 211, &[0xC7; 32]);
        let with_creator = first.reopen(&creator).unwrap().unwrap();
        assert_eq!(
            since(),
            if cashback { 2 } else { 0 },
            "{name}: another coin creator"
        );
        // And back: from the pool that kept the other creator's.
        with_creator.reopen(&chain).unwrap().unwrap();
        assert_eq!(since(), if cashback { 2 } else { 0 }, "{name}: back");
        // The config names another buyback wallet: its token account.
        let turned = chain.clone().patched(&GLOBAL_CONFIG, 643, &list_turned());
        let with_wallet = first.reopen(&turned).unwrap().unwrap();
        assert_eq!(since(), 1, "{name}: another buyback wallet");
        // A leg of a pool the config has moved under derives that token
        // account at every call, until the pool is opened again.
        assert_eq!(legs(&*first, &turned).len(), 4);
        assert_eq!(
            since(),
            (wallets + 1) * built_legs,
            "{name}: legs built on a config that moved"
        );
        assert_eq!(
            legs(&*with_wallet, &turned),
            legs(&*first, &turned),
            "{name}"
        );
        since();
        assert_eq!(legs(&*with_wallet, &turned).len(), 4);
        assert_eq!(since(), wallets * built_legs, "{name}: opened again on it");
        // Other fee recipients: a token account, where the pool names one.
        let recipients = chain
            .clone()
            .patched(&GLOBAL_CONFIG, 57, &[0xF1; 32])
            .patched(&GLOBAL_CONFIG, 385, &[0xF2; 32]);
        first.reopen(&recipients).unwrap().unwrap();
        assert_eq!(
            since(),
            u64::from(cashback),
            "{name}: another fee recipient"
        );
        // Another base mint: its pool authority, and the second address
        // of a pool that names one.
        let other_base = chain.clone().patched(&at, 43, key(0xB1).as_ref());
        first.reopen(&other_base).unwrap().unwrap();
        assert_eq!(
            since(),
            if cashback { 2 } else { 1 },
            "{name}: another base mint"
        );
        // Another quote mint: every token account of the quote.
        let other_quote = chain.clone().patched(&at, 75, key(0xB1).as_ref());
        first.reopen(&other_quote).unwrap().unwrap();
        assert_eq!(
            since(),
            if cashback { 3 } else { 1 },
            "{name}: another quote mint"
        );
        // The other family: what the first one names of the pool's side.
        let flipped = chain.held[&at].data[244] ^ 1;
        let other_family = chain.clone().patched(&at, 244, &[flipped]);
        first.reopen(&other_family).unwrap().unwrap();
        assert_eq!(
            since(),
            if cashback { 0 } else { 4 },
            "{name}: the other family"
        );
        // A refusal derives nothing.
        assert!(first
            .reopen(&chain.clone().without(&GLOBAL_CONFIG))
            .unwrap()
            .is_err());
        assert_eq!(since(), 0, "{name}: refused");

        // From nothing, it is all derived again.
        let fresh = MODULE.open(&candidate, &chain).unwrap();
        assert_eq!(since(), opening, "{name}: opened from nothing");
        assert_eq!(quotes(&*fresh, &chain), told, "{name}");
        assert_eq!(since(), 0, "{name}: a new pool's quotes");
    }
}

// --- the admin's switches, and what a pool says of itself -------------------------

/// **A side the program's admin has switched off does not trade**: its
/// quote is `inactive`, each side by its own bit of the config and no
/// other bit of it. The switch is the first account a quote reads, after
/// what the request itself says.
#[test]
fn a_side_switched_off_has_no_quote() {
    let off = Err(Refusal::Inactive("the program's swaps are switched off"));
    for (chain, at, quote, base) in [
        (sol_chain(), SOL_POOL_KEY, WRAPPED_SOL_MINT, SOL_COIN),
        (cashback_chain(), SOL_POOL_KEY, WRAPPED_SOL_MINT, SOL_COIN),
        (token_chain(), TOKEN_POOL_KEY, TOKEN_QUOTE, TOKEN_COIN),
    ] {
        let pool = open(&chain, at);
        for (flags, buys_off, sales_off) in [
            (0b0_1000u8, true, false),
            (0b1_0000, false, true),
            (0b1_1000, true, true),
            // Creating pools, deposits and withdrawals.
            (0b0_0111, false, false),
            (0b1110_0111, false, false),
        ] {
            let switched = chain.clone().patched(&GLOBAL_CONFIG, 56, &[flags]);
            for (input, mode, is_off) in [
                (quote, Mode::ExactIn, buys_off),
                (quote, Mode::ExactOut, buys_off),
                (base, Mode::ExactIn, sales_off),
            ] {
                let quoted = ask(&pool, &switched, input, 1_000_000, mode);
                if is_off {
                    assert_eq!(quoted, off, "{flags:#b} {input} {mode:?}");
                } else {
                    assert_eq!(
                        quoted,
                        ask(&pool, &chain, input, 1_000_000, mode),
                        "{flags:#b} {input} {mode:?}"
                    );
                    assert!(quoted.is_ok(), "{flags:#b} {input} {mode:?}");
                }
            }
            // What the request says is answered first, and nothing else
            // is read before the switch: a pool whose vaults nobody holds
            // is inactive all the same.
            assert_eq!(
                ask(&pool, &switched, quote, 0, Mode::ExactIn),
                Err(Refusal::Degenerate("zero amount"))
            );
            assert_eq!(
                ask(&pool, &switched, key(9), 1, Mode::ExactIn),
                Err(Refusal::NotThePool)
            );
            assert!(matches!(
                ask(&pool, &switched, base, 1, Mode::ExactOut),
                Err(Refusal::Unsupported(_))
            ));
            let bare = Chain::default().with(
                GLOBAL_CONFIG,
                PROGRAM,
                &switched.held[&GLOBAL_CONFIG].data,
                1,
            );
            for (input, is_off) in [(quote, buys_off), (base, sales_off)] {
                let quoted = ask(&pool, &bare, input, 1_000_000, Mode::ExactIn);
                if is_off {
                    assert_eq!(quoted, off, "{flags:#b} {input}");
                } else {
                    assert!(matches!(quoted, Err(Refusal::NotHeld(_))), "{quoted:?}");
                }
            }
        }
    }
}

/// **What a pool says of itself beyond the contract**: opened as its own
/// type it is the pool the venue opens, and it tells the reserves a swap
/// is priced on and the whole fee a swap is charged, in basis points.
#[test]
fn a_pool_tells_its_reserves_and_its_fee_rate() {
    use dad_venue_pumpswap::PumpSwapPool;
    let chain = token_chain();
    let pool = PumpSwapPool::at(TOKEN_POOL_KEY, &chain).unwrap();
    // The same pool as the venue's: the same quotes, reads and legs.
    let opened = open(&chain, TOKEN_POOL_KEY);
    assert_eq!(said(&pool, &chain), said(&*opened, &chain));
    // And the same refusal.
    for missing in [TOKEN_POOL_KEY, TOKEN_QUOTE, GLOBAL_CONFIG] {
        let without = chain.clone().without(&missing);
        assert_eq!(
            PumpSwapPool::at(TOKEN_POOL_KEY, &without).err(),
            Some(refused(&without, TOKEN_POOL_KEY))
        );
    }
    // Priced on more than its vault holds, and paying sales out of less.
    assert_eq!(pool.tracked_reserves(&chain), Ok(TOKEN_RESERVES));
    assert_ne!(TOKEN_RESERVES.quote, TOKEN_RESERVES.vault);
    assert_ne!(TOKEN_RESERVES.payable, TOKEN_RESERVES.vault);
    // 20, 5 and its own 100: the same whichever mint goes in.
    for input in [TOKEN_QUOTE, TOKEN_COIN] {
        assert_eq!(pool.fee_bps(&input, &chain, &CLOCK), Ok(Some(125)));
    }
    assert_eq!(
        pool.fee_bps(&key(9), &chain, &CLOCK),
        Err(Refusal::NotThePool)
    );
    // With the config's switch off, the row's 5 for the creator.
    let off = chain.clone().patched(&GLOBAL_CONFIG, 940, &[0]);
    assert_eq!(pool.fee_bps(&TOKEN_QUOTE, &off, &CLOCK), Ok(Some(30)));
    // The rate is the one a quote is charged: the fee of a buy whose net
    // is 10,000,000 is that many basis points of it.
    let spend = 10_000_000 + 125_000;
    let quoted = ask(&opened, &chain, TOKEN_QUOTE, spend, Mode::ExactIn).unwrap();
    assert_eq!(quoted.fee_amount, 10_000_000 * 125 / 10_000);
    // What a quote would refuse for the pool's state is refused here.
    assert_eq!(
        pool.fee_bps(&TOKEN_QUOTE, &chain.clone().without(&FEE_CONFIG), &CLOCK),
        Err(Refusal::NotHeld(FEE_CONFIG))
    );
    assert_eq!(
        pool.fee_bps(&TOKEN_QUOTE, &chain.clone().without(&GLOBAL_CONFIG), &CLOCK),
        Err(Refusal::NotHeld(GLOBAL_CONFIG))
    );
    for vault in [TOKEN_BASE_VAULT, TOKEN_QUOTE_VAULT] {
        let without = chain.clone().without(&vault);
        assert_eq!(
            pool.fee_bps(&TOKEN_QUOTE, &without, &CLOCK),
            Err(Refusal::NotHeld(vault))
        );
        assert_eq!(
            pool.tracked_reserves(&without),
            Err(Refusal::NotHeld(vault))
        );
    }
    let empty = chain.clone().patched(&TOKEN_BASE_VAULT, 64, &[0; 8]);
    assert_eq!(
        pool.fee_bps(&TOKEN_QUOTE, &empty, &CLOCK),
        Err(Refusal::NoDepth)
    );
    assert_eq!(
        pool.tracked_reserves(&empty),
        Ok(Reserves {
            base: 0,
            ..TOKEN_RESERVES
        })
    );
    // A rate does not wait for the admin's switches: a side that is off
    // has no quote, and the pool still says what it charges.
    let switched = chain.clone().patched(&GLOBAL_CONFIG, 56, &[0b1_1000]);
    assert_eq!(pool.fee_bps(&TOKEN_QUOTE, &switched, &CLOCK), Ok(Some(125)));

    // The pool quoted in SOL is charged by its market cap: 2, 93 and 30
    // in the first tier, 20, 5 and 95 from 420 SOL.
    let chain = sol_chain();
    let pool = PumpSwapPool::at(SOL_POOL_KEY, &chain).unwrap();
    assert_eq!(pool.tracked_reserves(&chain), Ok(SOL_RESERVES));
    assert_eq!(pool.fee_bps(&SOL_COIN, &chain, &CLOCK), Ok(Some(125)));
    let second = chain
        .clone()
        .patched(&SOL_BASE_VAULT, 64, &SOL_COIN_SUPPLY.to_le_bytes())
        .patched(
            &SOL_QUOTE_VAULT,
            64,
            &(420_000_000_000u64 - 17_584_505_428).to_le_bytes(),
        );
    assert_eq!(pool.fee_bps(&SOL_COIN, &second, &CLOCK), Ok(Some(120)));
    assert_eq!(
        pool.tracked_reserves(&second)
            .map(|reserves| reserves.quote),
        Ok(420_000_000_000)
    );
    assert_eq!(
        pool.fee_bps(&SOL_COIN, &chain.clone().without(&SOL_COIN), &CLOCK),
        Err(Refusal::NotHeld(SOL_COIN))
    );
}

// --- the spot price ------------------------------------------------------------------

/// The amounts a pool is asked for at its spot rate: from an atom to more
/// than a balance holds twice.
const SPOT_LADDER: [u64; 11] = [
    1,
    7,
    1_000,
    123_457,
    1_000_000,
    10_000_000,
    1_000_000_000,
    50_000_000_000,
    500_000_000_000,
    7_000_000_000_000_000,
    u64::MAX / 2 + 1,
];

fn at_spot(
    pool: &Arc<dyn Pool>,
    chain: &Chain,
    input: Address,
    amount: u64,
    mode: Mode,
) -> Result<u64, Refusal> {
    pool.at_spot(&Query {
        accounts: chain,
        clock: &CLOCK,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    })
}

/// **What an amount is worth before a swap moves the pool is the reserves
/// the swap is priced on and the three rates the fee program picks for
/// them**, on the two recorded pools, each way: the ladder is held to the
/// contract's page ([`check::spot`]), each answer is `price::at_spot` on
/// the reserves and the rates as recorded, and a few are worked by hand.
/// The effective quote reserve prices, not the vault: on the pool quoted
/// in SOL they differ eighteen times over.
#[test]
fn the_spot_answer_is_the_reserves_and_the_rates_of_a_real_pool() {
    let mut total = (0, 0, 0);
    for (chain, at, quote, base, reserves, rates) in [
        (
            token_chain(),
            TOKEN_POOL_KEY,
            TOKEN_QUOTE,
            TOKEN_COIN,
            TOKEN_RESERVES,
            fees(20, 5, 100),
        ),
        (
            sol_chain(),
            SOL_POOL_KEY,
            WRAPPED_SOL_MINT,
            SOL_COIN,
            SOL_RESERVES,
            fees(2, 93, 30),
        ),
    ] {
        let pool = open(&chain, at);
        for (input, buy) in [(quote, true), (base, false)] {
            let held = check::spot(&*pool, &input, &SPOT_LADDER, Walk::WIDEST, &chain, &CLOCK)
                .unwrap_or_else(|why| panic!("{at}: {why}"));
            assert_eq!((held.answered, held.refused), (11, 0), "{at}");
            total = (
                total.0 + held.answered,
                total.1 + held.quoted,
                total.2 + held.pinned,
            );
            for amount in SPOT_LADDER {
                for (mode, exact_in) in [(Mode::ExactIn, true), (Mode::ExactOut, false)] {
                    assert_eq!(
                        at_spot(&pool, &chain, input, amount, mode),
                        price::at_spot(&reserves, rates, buy, amount, exact_in),
                        "{at}: {amount} of {input}, {mode:?}"
                    );
                }
            }
        }
    }
    assert_eq!(
        total,
        (44, 33, 18),
        "answered, quotes held, pinned quotes held"
    );
    // By hand, on the pool quoted in SOL: 944,798,424,583,531 of the coin
    // against an effective 18,637,840,304 lamports, at 125 basis points.
    // A SOL buys 10⁹ · 944,798,424,583,531 · 10⁴ / (18,637,840,304 ·
    // 10,125) of the coin, and a billion atoms of the coin sell for 10⁹ ·
    // 18,637,840,304 · 9,875 / (944,798,424,583,531 · 10⁴) lamports.
    let chain = sol_chain();
    let pool = open(&chain, SOL_POOL_KEY);
    let (base, quote) = (944_798_424_583_531u128, 18_637_840_304u128);
    assert_eq!(
        at_spot(
            &pool,
            &chain,
            WRAPPED_SOL_MINT,
            1_000_000_000,
            Mode::ExactIn
        ),
        Ok((1_000_000_000 * base * 10_000).div_ceil(quote * 10_125) as u64)
    );
    assert_eq!(
        at_spot(&pool, &chain, SOL_COIN, 1_000_000_000, Mode::ExactIn),
        Ok((1_000_000_000 * quote * 9_875).div_ceil(base * 10_000) as u64)
    );
    assert_eq!(
        at_spot(&pool, &chain, SOL_COIN, 1_000_000_000, Mode::ExactIn),
        Ok(19_481)
    );
    // Priced on the vault alone it would be worth eighteen times less.
    assert!((1_000_000_000 * 1_053_334_876u128 * 9_875).div_ceil(base * 10_000) < 1_200);
    // A sale with its output pinned has no quote, and has its cost.
    assert!(matches!(
        ask(&pool, &chain, SOL_COIN, 19_481, Mode::ExactOut),
        Err(Refusal::Unsupported(_))
    ));
    assert_eq!(
        at_spot(&pool, &chain, SOL_COIN, 19_481, Mode::ExactOut),
        Ok((19_481 * base * 10_000 / (quote * 9_875)) as u64)
    );
}

/// **The fees in the rate are the ones the pool is charged as it is
/// now**: the tier of its market cap, the pool's own creator rate while
/// the config lets it stand, no creator's share without a coin creator.
/// Each moves the spot answer as it moves a quote's fee.
#[test]
fn the_spot_rate_takes_the_fees_of_the_pools_state() {
    let chain = sol_chain();
    let pool = open(&chain, SOL_POOL_KEY);
    let worth = |chain: &Chain, pool: &Arc<dyn Pool>, input: Address| {
        at_spot(pool, chain, input, 1_000_000_000, Mode::ExactIn).unwrap()
    };
    let at_rates = |reserves: Reserves, rates: Fees, buy: bool| {
        price::at_spot(&reserves, rates, buy, 1_000_000_000, true).unwrap()
    };
    // The first tier: 2, 93 and 30.
    assert_eq!(
        worth(&chain, &pool, SOL_COIN),
        at_rates(SOL_RESERVES, fees(2, 93, 30), false)
    );
    // From 420 SOL of market cap, 20, 5 and 95: the reserves written to
    // it.
    let vault = 420_000_000_000u64 - 17_584_505_428;
    let second = chain
        .clone()
        .patched(&SOL_BASE_VAULT, 64, &SOL_COIN_SUPPLY.to_le_bytes())
        .patched(&SOL_QUOTE_VAULT, 64, &vault.to_le_bytes());
    let reserves = Reserves {
        base: SOL_COIN_SUPPLY,
        quote: 420_000_000_000,
        payable: vault,
        vault,
    };
    for (input, buy) in [(SOL_COIN, false), (WRAPPED_SOL_MINT, true)] {
        assert_eq!(
            worth(&second, &pool, input),
            at_rates(reserves, fees(20, 5, 95), buy)
        );
        assert_ne!(
            worth(&second, &pool, input),
            at_rates(reserves, fees(2, 93, 30), buy)
        );
    }
    // The pool's own creator rate, 100, and the row's 5 with the config's
    // switch off.
    let chain = token_chain();
    let pool = open(&chain, TOKEN_POOL_KEY);
    let off = chain.clone().patched(&GLOBAL_CONFIG, 940, &[0]);
    for (input, buy) in [(TOKEN_COIN, false), (TOKEN_QUOTE, true)] {
        assert_eq!(
            worth(&chain, &pool, input),
            at_rates(TOKEN_RESERVES, fees(20, 5, 100), buy)
        );
        assert_eq!(
            worth(&off, &pool, input),
            at_rates(TOKEN_RESERVES, fees(20, 5, 5), buy)
        );
    }
    // No coin creator: no creator's share.
    let orphan = chain.clone().patched(&TOKEN_POOL_KEY, 211, &[0; 32]);
    let pool = open(&orphan, TOKEN_POOL_KEY);
    assert_eq!(
        worth(&orphan, &pool, TOKEN_COIN),
        at_rates(TOKEN_RESERVES, fees(20, 5, 0), false)
    );
}

/// **A small swap is paid the spot rate**: a millionth of the reserve it
/// pays into is quoted the spot answer less a millionth of it and the
/// atoms of a swap, and no less. A buy's atoms are four of the quote,
/// worth what the rate makes them, and one of the base; a sale's are four
/// of the quote.
#[test]
fn a_swap_small_against_the_pool_is_paid_the_spot_rate() {
    for (chain, at, quote, base, reserves) in [
        (
            token_chain(),
            TOKEN_POOL_KEY,
            TOKEN_QUOTE,
            TOKEN_COIN,
            TOKEN_RESERVES,
        ),
        (
            sol_chain(),
            SOL_POOL_KEY,
            WRAPPED_SOL_MINT,
            SOL_COIN,
            SOL_RESERVES,
        ),
    ] {
        let pool = open(&chain, at);
        for (input, reserve_in, atoms) in [
            (
                quote,
                reserves.quote,
                4 * reserves.base.div_ceil(reserves.quote) + 1,
            ),
            (base, reserves.base, 4),
        ] {
            let amount = reserve_in / 1_000_000;
            assert!(amount >= 1_000, "{at}");
            let quoted = ask(&pool, &chain, input, amount, Mode::ExactIn).unwrap();
            let worth = at_spot(&pool, &chain, input, amount, Mode::ExactIn).unwrap();
            let bound = worth.div_ceil(1_000_000) + atoms;
            assert!(
                quoted.amount <= worth && worth - quoted.amount <= bound,
                "{at}: {amount} of {input} is quoted {} and worth {worth}",
                quoted.amount
            );
        }
    }
}

/// **The spot answer is refused as a quote is, for what is wrong first**,
/// and reads what a quote of its direction reads, in a quote's order: on
/// every state a quote is refused for, both answers are the one refusal,
/// either way and in either mode; a sale with its output pinned, which
/// has no quote, is answered and refused with the buy of that state.
#[test]
fn the_spot_answer_is_refused_as_a_quote_is() {
    use dad_token::pda::count::derived;
    let chain = sol_chain();
    let pool = open(&chain, SOL_POOL_KEY);
    let token = token_chain();
    let token_pool = open(&token, TOKEN_POOL_KEY);
    let before = derived();
    // Zero, and a mint that is not the pool's: nothing is read.
    for (input, mode) in [
        (WRAPPED_SOL_MINT, Mode::ExactIn),
        (SOL_COIN, Mode::ExactOut),
        (key(9), Mode::ExactOut),
    ] {
        assert_eq!(
            at_spot(&pool, &chain, input, 0, mode),
            Err(Refusal::Degenerate("zero amount"))
        );
    }
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        assert_eq!(
            at_spot(&pool, &chain, key(9), 1, mode),
            Err(Refusal::NotThePool)
        );
    }
    assert!(chain.asked().is_empty());
    // Every state a quote is refused for.
    let broken = [
        ("the config not held", chain.clone().without(&GLOBAL_CONFIG)),
        (
            "the config another program's",
            chain.clone().owned_by(&GLOBAL_CONFIG, FEE_PROGRAM),
        ),
        (
            "swaps switched off",
            chain.clone().patched(&GLOBAL_CONFIG, 56, &[0b1_1000]),
        ),
        (
            "the base vault not held",
            chain.clone().without(&SOL_BASE_VAULT),
        ),
        (
            "the quote vault absent",
            chain.clone().knowing_absent(SOL_QUOTE_VAULT),
        ),
        (
            "a vault that is no token account",
            chain.clone().owned_by(&SOL_BASE_VAULT, PROGRAM),
        ),
        (
            "a vault of another mint",
            chain
                .clone()
                .patched(&SOL_QUOTE_VAULT, 0, SOL_COIN.as_ref()),
        ),
        (
            "a frozen vault",
            chain.clone().patched(&SOL_BASE_VAULT, 108, &[2]),
        ),
        (
            "an empty side",
            chain.clone().patched(&SOL_BASE_VAULT, 64, &[0; 8]),
        ),
        (
            "an empty side, and no fee config",
            chain
                .clone()
                .patched(&SOL_BASE_VAULT, 64, &[0; 8])
                .without(&FEE_CONFIG),
        ),
        (
            "the fee config not held",
            chain.clone().without(&FEE_CONFIG),
        ),
        (
            "a fee table with no row",
            chain.clone().patched(&FEE_CONFIG, 65, &[0; 4]),
        ),
        ("the coin's mint not held", chain.clone().without(&SOL_COIN)),
        (
            "the coin's mint no mint",
            chain.clone().patched(&SOL_COIN, 45, &[0]),
        ),
    ];
    let mut refusals = 0;
    for (what, held) in &broken {
        for input in [WRAPPED_SOL_MINT, SOL_COIN] {
            let refusal = ask(&pool, held, input, 1_000_000, Mode::ExactIn)
                .err()
                .unwrap_or_else(|| panic!("{what}: quoted"));
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                held.asked();
                let quoted = ask(&pool, held, input, 1_000_000, Mode::ExactIn);
                let read = held.asked();
                assert_eq!(
                    at_spot(&pool, held, input, 1_000_000, mode),
                    Err(refusal.clone()),
                    "{what}: {input}, {mode:?}"
                );
                assert_eq!(held.asked(), read, "{what}: {input}, {mode:?}");
                assert!(quoted.is_err());
                refusals += 1;
            }
        }
    }
    assert_eq!(refusals, 56);
    // One side switched off: that side has no answer, and the other has.
    for (flags, input) in [(0b0_1000u8, WRAPPED_SOL_MINT), (0b1_0000, SOL_COIN)] {
        let switched = chain.clone().patched(&GLOBAL_CONFIG, 56, &[flags]);
        let other = pool.pair().other(&input).unwrap().mint;
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            assert_eq!(
                at_spot(&pool, &switched, input, 1_000_000, mode),
                Err(Refusal::Inactive("the program's swaps are switched off"))
            );
            assert!(at_spot(&pool, &switched, other, 1_000_000, mode).is_ok());
        }
    }
    // A mint that withholds a fee on a transfer, is paused, or calls a
    // program: no quote, and no spot answer, for the one reason.
    for (what, mint) in [
        ("taxed", mint_with(1, &[transfer_fee(100)])),
        ("paused", mint_with(1, &[pausable(true)])),
        ("hooked", mint_with(1, &[pausable(false), hook(7)])),
    ] {
        let held = token
            .clone()
            .with(TOKEN_QUOTE, TOKEN_2022_PROGRAM, &mint, 1);
        for input in [TOKEN_QUOTE, TOKEN_COIN] {
            let refusal = ask(&token_pool, &held, input, 1_000_000, Mode::ExactIn).unwrap_err();
            assert!(
                matches!(refusal, Refusal::Unsupported(_) | Refusal::Inactive(_)),
                "{what}"
            );
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                assert_eq!(
                    at_spot(&token_pool, &held, input, 1_000_000, mode),
                    Err(refusal.clone()),
                    "{what}"
                );
            }
        }
    }
    // What it reads where it answers: what the quote of that direction
    // reads, in its order; and it derives no address.
    for (held, pool, quote, base) in [
        (&chain, &pool, WRAPPED_SOL_MINT, SOL_COIN),
        (&token, &token_pool, TOKEN_QUOTE, TOKEN_COIN),
    ] {
        for input in [quote, base] {
            held.asked();
            ask(pool, held, input, 1_000_000, Mode::ExactIn).unwrap();
            let read = held.asked();
            assert!(read.len() >= 5);
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                at_spot(pool, held, input, 1_000_000, mode).unwrap();
                assert_eq!(held.asked(), read, "{input}, {mode:?}");
            }
        }
    }
    assert_eq!(derived(), before);
    // An amount the pool cannot fill, and one too small to be paid an
    // atom, have the rate all the same.
    for amount in [1, u64::MAX] {
        assert!(ask(&pool, &chain, SOL_COIN, amount, Mode::ExactIn).is_err());
        assert!(at_spot(&pool, &chain, SOL_COIN, amount, Mode::ExactIn).is_ok());
    }
}

/// **A pool worked out answers as it reads, and reads nothing**
/// ([`check::worked_out`]): the recorded pools, tiered on the base mint's
/// supply and not; a mayhem one; with no coin creator, a cashback coin, a
/// rate of its own let stand and not; a side switched off; a quote reserve
/// that is no amount; and with mints that can stop or tax a transfer, at
/// either side of the epoch their fee starts at.
#[test]
fn a_pool_worked_out_answers_as_it_reads_and_reads_nothing() {
    let amounts = [1, 5_000_000, 3_000_000_000, 900_000_000_000];
    let foreign = |base_mint: Vec<u8>, quote_mint: Vec<u8>| {
        token_chain()
            .patched(&TOKEN_POOL_KEY, 11, &[9; 32])
            .patched(&TOKEN_POOL_KEY, 261, &[0; 8])
            .with(TOKEN_COIN, TOKEN_2022_PROGRAM, &base_mint, 1)
            .with(TOKEN_QUOTE, TOKEN_2022_PROGRAM, &quote_mint, 1)
    };
    let supply = 1_000_000_000_000_000;
    let mint = |extension| mint_with(supply, &[extension]);
    let epoch = CLOCK.epoch;
    let sol = |chain: Chain| (SOL_POOL_KEY, chain);
    let token = |chain: Chain| (TOKEN_POOL_KEY, chain);
    let chains = [
        sol(sol_chain()),
        sol(sol_chain().patched(&SOL_POOL_KEY, 243, &[1])),
        sol(sol_chain().patched(&GLOBAL_CONFIG, 940, &[0])),
        sol(sol_chain().with(GLOBAL_CONFIG, PROGRAM, &GLOBAL_CONFIG_BYTES[..940], 1)),
        sol(sol_chain().patched(&GLOBAL_CONFIG, 56, &[1 << 3])),
        token(token_chain()),
        token(foreign(mint(pausable(false)), mint(hook(0)))),
        token(foreign(mint(pausable(true)), mint(hook(0)))),
        token(foreign(mint(pausable(false)), mint(hook(4)))),
        token(foreign(mint(transfer_fee(100)), mint(hook(0)))),
        token(foreign(
            mint(transfer_fee_from(epoch, 100, 0)),
            mint(hook(0)),
        )),
        token(foreign(
            mint(hook(0)),
            mint(transfer_fee_from(epoch + 1, 0, 100)),
        )),
    ];
    let mut priced = Vec::new();
    for (n, (key, chain)) in chains.iter().enumerate() {
        let pool = open(chain, *key);
        let held = check::worked_out(&*pool, &amounts, chain, &CLOCK)
            .unwrap_or_else(|why| panic!("{n}: {why}"));
        priced.push(held.priced > 0);
    }
    assert!(priced.iter().filter(|p| **p).count() >= 7, "{priced:?}");
}
