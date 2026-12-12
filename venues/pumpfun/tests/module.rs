//! The module, from the outside: a registry's view of it, real accounts of
//! mainnet opened as a curve (`data/README.md`), and curves written by hand
//! where a test needs a state the recorded ones do not have.
//!
//! What a trade pays is `price`'s, tested there on real transactions. Here
//! the questions are the module's own: which accounts it reads and refuses
//! without, which fees it picks, which instruction it builds for whom.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{
    RENT_SYSVAR, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT,
};
use dad_token::pda;
use dad_token::rent::NoRate;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, VenueId, Walk,
};
use dad_venue_pumpfun::accounts::{FeeClass, FeeConfig, Fees};
use dad_venue_pumpfun::price::{self, NothingAfter, Reserves, Trade};
use dad_venue_pumpfun::program::{
    self, account, instruction, EVENT_AUTHORITY, FEE_CONFIG, FEE_PROGRAM, GLOBAL, PROGRAM,
};
use dad_venue_pumpfun::{ACCUMULATOR_LEN, MODULE};

const GLOBAL_BYTES: &[u8] = include_bytes!("data/global.bin");
const FEE_CONFIG_BYTES: &[u8] = include_bytes!("data/fee-config.bin");
const REAL_CURVE: &[u8] = include_bytes!("data/curve-token-quoted.bin");
const REAL_CURVE_COMPLETE: &[u8] = include_bytes!("data/curve-complete.bin");
const REAL_MINT: &[u8] = include_bytes!("data/curve-mint.bin");
const REAL_VAULT: &[u8] = include_bytes!("data/curve-vault.bin");
const REAL_QUOTE_MINT: &[u8] = include_bytes!("data/quote-mint.bin");
const ROW_ON_CHAIN: &[u8; 96] = include_bytes!("data/swap-row.bin");

const REAL_CURVE_KEY: Address =
    Address::from_str_const("8Vm2r2Z7NCEd9nuR2FN3eQQJLxZ9DgufiKstbwEs9MpN");
const REAL_MINT_KEY: Address =
    Address::from_str_const("FiFdmCETsJLurcK55MhdYN7nw6zm7w4hvPg2Y4WLaNHr");
const REAL_VAULT_KEY: Address =
    Address::from_str_const("EVEHAFgJBMRL5JGngL1DRjnLdKAtxQwogtHoGT8snGsC");
const REAL_QUOTE_KEY: Address =
    Address::from_str_const("XsCPL9dNWBMvFtTmwcCA5v3xWPSMEBCszbQdiLLq6aN");

const CLOCK: Clock = Clock {
    slot: 468_996_879,
    unix_timestamp: 1_794_000_000,
    epoch: 1_085,
};

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);
const MINT: Address = key(60);

/// What a caller holds: accounts, and addresses known to hold none.
#[derive(Default, Clone)]
struct Chain {
    held: HashMap<Address, Account>,
    absent: Vec<Address>,
}

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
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
        self.absent.push(key);
        self
    }
}

/// The `Rent` sysvar at 5,080 lamports a byte.
fn rent_sysvar() -> Vec<u8> {
    let mut d = 5_080u64.to_le_bytes().to_vec();
    d.extend_from_slice(&1.0f64.to_le_bytes());
    d.push(50);
    d
}

/// The program's two configs as mainnet holds them, and the `Rent` sysvar.
fn configs() -> Chain {
    Chain::default()
        .with(GLOBAL, PROGRAM, GLOBAL_BYTES, 1)
        .with(FEE_CONFIG, FEE_PROGRAM, FEE_CONFIG_BYTES, 1)
        .with(RENT_SYSVAR, key(0), &rent_sysvar(), 1)
}

/// A mint without extensions.
fn plain_mint() -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[44] = 6;
    d[45] = 1;
    d
}

/// A token account holding `amount`.
fn token_account(mint: Address, owner: Address, amount: u64) -> Vec<u8> {
    let mut d = vec![0u8; 165];
    d[..32].copy_from_slice(mint.as_ref());
    d[32..64].copy_from_slice(owner.as_ref());
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[108] = 1;
    d
}

/// A curve's account, field by field.
struct CurveBytes {
    reserves: [u64; 4],
    complete: bool,
    creator: Address,
    mayhem: bool,
    cashback: bool,
    quote_mint: Address,
    creator_fee_bps: u64,
    held_fees: [u64; 2],
}

impl CurveBytes {
    fn sol(reserves: [u64; 4]) -> CurveBytes {
        CurveBytes {
            reserves,
            complete: false,
            creator: key(70),
            mayhem: false,
            cashback: false,
            quote_mint: Address::default(),
            creator_fee_bps: 0,
            held_fees: [0, 0],
        }
    }

    fn bytes(&self) -> Vec<u8> {
        let mut d = vec![0u8; 206];
        d[..8].copy_from_slice(&account::BONDING_CURVE);
        for (i, r) in self.reserves.iter().enumerate() {
            d[8 + 8 * i..16 + 8 * i].copy_from_slice(&r.to_le_bytes());
        }
        d[40..48].copy_from_slice(&1_000_000_000_000_000u64.to_le_bytes());
        d[48] = u8::from(self.complete);
        d[49..81].copy_from_slice(self.creator.as_ref());
        d[81] = u8::from(self.mayhem);
        d[82] = u8::from(self.cashback);
        d[83..115].copy_from_slice(self.quote_mint.as_ref());
        d[115..123].copy_from_slice(&self.creator_fee_bps.to_le_bytes());
        d[125..133].copy_from_slice(&self.held_fees[0].to_le_bytes());
        d[133..141].copy_from_slice(&self.held_fees[1].to_le_bytes());
        d
    }
}

/// A chain that holds `curve` of [`MINT`] (an SPL Token mint) with
/// `lamports`, and the configs.
fn chain_with(curve: &CurveBytes, lamports: u64) -> (Chain, Address) {
    let at = program::bonding_curve(&MINT).unwrap();
    let chain = configs().with(at, PROGRAM, &curve.bytes(), lamports).with(
        MINT,
        TOKEN_PROGRAM,
        &plain_mint(),
        1,
    );
    (chain, at)
}

fn open(chain: &Chain, mint: Address) -> Arc<dyn Pool> {
    let at = MODULE.derive(&mint).pop().unwrap();
    MODULE.open(&at, chain).unwrap_or_else(|r| panic!("{r}"))
}

fn query(chain: &Chain, input: Address, amount: u64, mode: Mode) -> Query<'_> {
    Query {
        accounts: chain,
        clock: &CLOCK,
        input,
        amount,
        mode,
        walk: Walk::WIDEST,
    }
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

/// A curve quoted in SOL with plenty on both sides.
const SOL_CURVE: [u64; 4] = [
    937_556_518_266_435,
    107_041_627_570,
    800_000_000_000_000,
    100_000_000_000,
];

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
    assert_eq!(info.id, VenueId(0));
    for spelling in ["PumpFunBc", "pumpfun", "pump.fun", "PUMP", "pumpfun-bc"] {
        assert!(registry.by_name(spelling).is_some(), "{spelling}");
    }
    assert!(registry.by_program(&PROGRAM).is_some());
    // The accounts a feed sends: a curve, the two configs.
    let role = |owner: &Address, data: &[u8]| registry.roles(owner, data).next().map(|(_, r)| r);
    assert_eq!(role(&PROGRAM, REAL_CURVE), Some(Role::Pool));
    assert_eq!(role(&PROGRAM, GLOBAL_BYTES), Some(Role::Config));
    assert_eq!(role(&FEE_PROGRAM, FEE_CONFIG_BYTES), Some(Role::Config));
    assert_eq!(role(&FEE_PROGRAM, GLOBAL_BYTES), None);
    assert_eq!(role(&PROGRAM, REAL_MINT), None);
}

/// **The builds the module says it was proved against**: the program's
/// and the fee program's the cases run, the last two, and the ones the
/// cases ran before they were recorded again on these, which stay named.
/// The conformance workspace runs the module against the cases' builds
/// and holds the list to its cases both ways: a build added here that no
/// case ran, or ran before, is a claim nobody proved.
#[test]
fn the_module_names_the_builds_it_was_proved_against() {
    let info = MODULE.info();
    assert_eq!(
        info.proved
            .iter()
            .map(|build| (build.program, build.deployed_slot))
            .collect::<Vec<_>>(),
        [
            (PROGRAM, 469_055_660),
            (FEE_PROGRAM, 456_132_171),
            (PROGRAM, 474_715_515),
            (FEE_PROGRAM, 471_854_409),
            (PROGRAM, 477_469_970)
        ]
    );
    // Every program a trade's instruction names is one of them.
    let names: Vec<Address> = std::iter::once(info.program)
        .chain(info.also_loads.iter().map(|(program, _)| *program))
        .collect();
    assert_eq!(names, [PROGRAM, FEE_PROGRAM]);
}

// --- opening a curve ------------------------------------------------------------

fn real_chain(curve: &[u8]) -> Chain {
    configs()
        .with(REAL_CURVE_KEY, PROGRAM, curve, 1_493_520)
        .with(REAL_MINT_KEY, TOKEN_2022_PROGRAM, REAL_MINT, 1)
        .with(REAL_QUOTE_KEY, TOKEN_2022_PROGRAM, REAL_QUOTE_MINT, 1)
        .with(REAL_VAULT_KEY, TOKEN_2022_PROGRAM, REAL_VAULT, 1)
}

/// A curve of mainnet, quoted in a token: its address is derived from its
/// mint, its token account is where the chain has it, each side lives
/// under the program that owns its mint, and neither side is native.
#[test]
fn a_real_curve_opens_from_its_mint() {
    assert_eq!(
        MODULE.derive(&REAL_MINT_KEY),
        vec![Candidate::of_mint(REAL_CURVE_KEY, REAL_MINT_KEY)]
    );
    let chain = real_chain(REAL_CURVE);
    let pool = open(&chain, REAL_MINT_KEY);
    assert_eq!(pool.key(), REAL_CURVE_KEY);
    let pair = pool.pair();
    assert_eq!(
        (pair.base.mint, pair.quote.mint),
        (REAL_MINT_KEY, REAL_QUOTE_KEY)
    );
    assert_eq!(pair.base.token_program, TOKEN_2022_PROGRAM);
    assert_eq!(pair.quote.token_program, TOKEN_2022_PROGRAM);
    assert!(!pair.base.native && !pair.quote.native);
    assert_eq!(
        pool.reads(&REAL_QUOTE_KEY, Walk::WIDEST, &chain),
        vec![
            FEE_CONFIG,
            GLOBAL,
            REAL_VAULT_KEY,
            RENT_SYSVAR,
            REAL_QUOTE_KEY
        ]
    );
    assert!(std::ptr::eq(pool.info(), MODULE.info()));
}

/// The real curve trades at the fee program's 95 basis points and its own
/// creator rate of 100, and a quote is `price` on its reserves at those
/// fees. The same curve, complete, does not trade.
#[test]
fn a_real_curve_is_quoted_at_its_own_creator_rate() {
    let chain = real_chain(REAL_CURVE);
    let pool = open(&chain, REAL_MINT_KEY);
    let reserves = Reserves {
        virtual_token: 408_017_938_695_563,
        virtual_quote: 2_926_295_707,
        real_token: 128_117_938_695_563,
        real_quote: 1_813_546_262,
        complete: false,
    };
    let fees = Fees {
        lp: 0,
        protocol: 95,
        creator: 100,
    };
    for (input, amount, mode, trade) in [
        (
            REAL_QUOTE_KEY,
            5_000_000,
            Mode::ExactIn,
            Trade::BuyExactIn(5_000_000),
        ),
        (
            REAL_QUOTE_KEY,
            1_000_000_000,
            Mode::ExactOut,
            Trade::BuyExactOut(1_000_000_000),
        ),
        (
            REAL_MINT_KEY,
            7_000_000_000,
            Mode::ExactIn,
            Trade::Sell(7_000_000_000),
        ),
    ] {
        let expected = price::price(&reserves, fees, trade, &NothingAfter).unwrap();
        let quoted = pool.quote(&query(&chain, input, amount, mode)).unwrap();
        assert_eq!(quoted.amount, expected.amount);
        assert_eq!(quoted.fee_amount, expected.fee);
        assert_eq!(quoted.fee_mint, REAL_QUOTE_KEY);
        // At the row's 30 the number is another one: the rate was read.
        let at_the_row = Fees {
            creator: 30,
            ..fees
        };
        assert_ne!(
            price::price(&reserves, at_the_row, trade, &NothingAfter).map(|p| p.amount),
            Ok(quoted.amount)
        );
    }
    let done = real_chain(REAL_CURVE_COMPLETE);
    let pool = open(&done, REAL_MINT_KEY);
    assert_eq!(
        pool.quote(&query(&done, REAL_QUOTE_KEY, 5_000_000, Mode::ExactIn)),
        Err(Refusal::Inactive("the curve is complete"))
    );
}

#[test]
fn a_curve_opens_only_from_its_own_account_and_its_mint() {
    let (chain, at) = chain_with(&CurveBytes::sol(SOL_CURVE), 100_001_696_720);
    let candidate = Candidate::of_mint(at, MINT);
    let pool = MODULE.open(&candidate, &chain).unwrap();
    assert!(pool.pair().quote.native);
    assert_eq!(pool.pair().quote.mint, WRAPPED_SOL_MINT);
    assert_eq!(pool.pair().quote.token_program, TOKEN_PROGRAM);
    let refused = |candidate: &Candidate, chain: &Chain| MODULE.open(candidate, chain).err();

    // Without its mint a curve is not opened: its account does not name it.
    assert!(matches!(
        refused(&Candidate::account(at), &chain),
        Some(Refusal::Unsupported(_))
    ));
    // Another mint's curve is not this account.
    assert!(matches!(
        refused(&Candidate::of_mint(at, key(61)), &chain),
        Some(Refusal::Degenerate(_))
    ));
    // The same bytes under another owner are not a curve, and bytes of the
    // program that are not a curve's are not one either.
    let foreign = chain
        .clone()
        .with(at, key(9), &CurveBytes::sol(SOL_CURVE).bytes(), 1);
    assert!(matches!(
        refused(&candidate, &foreign),
        Some(Refusal::Degenerate(_))
    ));
    let global_there = chain.clone().with(at, PROGRAM, GLOBAL_BYTES, 1);
    assert!(matches!(
        refused(&candidate, &global_there),
        Some(Refusal::Degenerate(_))
    ));
    // What is not held is named: the curve, then its mint.
    assert_eq!(
        refused(&candidate, &chain.clone().without(&at)),
        Some(Refusal::NotHeld(at))
    );
    assert_eq!(
        refused(&candidate, &chain.clone().without(&MINT)),
        Some(Refusal::NotHeld(MINT))
    );
    // A mint that is nobody's token.
    let odd_mint = chain.clone().with(MINT, key(9), &plain_mint(), 1);
    assert!(matches!(
        refused(&candidate, &odd_mint),
        Some(Refusal::Degenerate(_))
    ));
}

// --- quoting --------------------------------------------------------------------

/// The fees a curve is charged, each case against `price` at the fees it
/// should pick: the row's; the curve's own creator rate; nothing to a
/// creator that is the zero key; and the creator's share all the same on a
/// coin that pays cashback.
#[test]
fn the_fees_are_the_rows_and_the_curves_own() {
    let reserves = Reserves {
        virtual_token: SOL_CURVE[0],
        virtual_quote: SOL_CURVE[1],
        real_token: SOL_CURVE[2],
        real_quote: SOL_CURVE[3],
        complete: false,
    };
    let sale = Trade::Sell(8_571_581_041_554);
    let pays = |protocol: u64, creator: u64| {
        let fees = Fees {
            lp: 0,
            protocol,
            creator,
        };
        price::price(&reserves, fees, sale, &NothingAfter)
            .unwrap()
            .amount
    };
    let quoted = |curve: CurveBytes| {
        let (chain, _) = chain_with(&curve, 100_001_696_720);
        let pool = open(&chain, MINT);
        pool.quote(&query(&chain, MINT, 8_571_581_041_554, Mode::ExactIn))
            .unwrap()
            .amount
    };
    let base = || CurveBytes::sol(SOL_CURVE);
    assert_eq!(quoted(base()), pays(95, 30));
    // The transaction this state and this sale are from paid 957,636,746.
    assert_eq!(pays(95, 30), 957_636_746);
    assert_eq!(
        quoted(CurveBytes {
            creator_fee_bps: 300,
            ..base()
        }),
        pays(95, 300)
    );
    assert_eq!(
        quoted(CurveBytes {
            creator: Address::default(),
            ..base()
        }),
        pays(95, 0)
    );
    assert_eq!(
        quoted(CurveBytes {
            creator: Address::default(),
            creator_fee_bps: 300,
            ..base()
        }),
        pays(95, 0)
    );
    assert_eq!(
        quoted(CurveBytes {
            creator: Address::default(),
            cashback: true,
            ..base()
        }),
        pays(95, 30)
    );
}

#[test]
fn a_quote_names_what_it_does_not_hold_and_refuses_what_it_cannot_price() {
    let (chain, _) = chain_with(&CurveBytes::sol(SOL_CURVE), 100_001_696_720);
    let pool = open(&chain, MINT);
    let buy =
        |chain: &Chain| pool.quote(&query(chain, WRAPPED_SOL_MINT, 10_000_000, Mode::ExactIn));
    assert_eq!(buy(&chain).map(|q| q.amount), Ok(86_498_694_898));
    assert_eq!(
        buy(&chain.clone().without(&FEE_CONFIG)),
        Err(Refusal::NotHeld(FEE_CONFIG))
    );
    // The fee config under another owner, or bytes that are not one.
    let foreign = chain.clone().with(FEE_CONFIG, key(9), FEE_CONFIG_BYTES, 1);
    assert!(matches!(buy(&foreign), Err(Refusal::Degenerate(_))));
    let garbage = chain.clone().with(FEE_CONFIG, FEE_PROGRAM, GLOBAL_BYTES, 1);
    assert!(matches!(buy(&garbage), Err(Refusal::Degenerate(_))));
    // A mint that is not the curve's, and the two shapes with no number.
    assert_eq!(
        pool.quote(&query(&chain, key(99), 1, Mode::ExactIn)),
        Err(Refusal::NotThePool)
    );
    // An amount of zero is no trade, either way and in either mode, on the
    // curve as on the curve a swap leaves.
    for (input, mode) in [
        (WRAPPED_SOL_MINT, Mode::ExactIn),
        (WRAPPED_SOL_MINT, Mode::ExactOut),
        (MINT, Mode::ExactIn),
        (key(99), Mode::ExactIn),
    ] {
        let nothing = query(&chain, input, 0, mode);
        assert_eq!(
            pool.quote(&nothing),
            Err(Refusal::Degenerate("zero amount"))
        );
        assert!(matches!(
            pool.quote_after(&nothing),
            Some(Err(Refusal::Degenerate("zero amount")))
        ));
    }
    assert!(matches!(
        pool.quote(&query(&chain, MINT, 1_000, Mode::ExactOut)),
        Err(Refusal::Unsupported(_))
    ));
    // A share for liquidity providers in the curves' config is one nobody
    // knows how to charge: bytes 65.. are the first table's count and row.
    let mut lp = FEE_CONFIG_BYTES.to_vec();
    lp[65 + 4 + 16..65 + 4 + 24].copy_from_slice(&1u64.to_le_bytes());
    let with_lp = chain.clone().with(FEE_CONFIG, FEE_PROGRAM, &lp, 1);
    assert!(matches!(buy(&with_lp), Err(Refusal::Unsupported(_))));
}

/// A quote in a token that withholds a fee on transfer is not priced, and
/// a Token-2022 quote whose mint is not held is named, not assumed free.
#[test]
fn a_quote_mint_with_a_transfer_fee_is_not_priced() {
    let chain = real_chain(REAL_CURVE);
    let pool = open(&chain, REAL_MINT_KEY);
    let buy = |chain: &Chain| pool.quote(&query(chain, REAL_QUOTE_KEY, 5_000_000, Mode::ExactIn));
    assert!(buy(&chain).is_ok());
    assert_eq!(
        buy(&chain.clone().without(&REAL_QUOTE_KEY)),
        Err(Refusal::NotHeld(REAL_QUOTE_KEY))
    );
    // The same mint with a transfer fee extension appended: 100 basis
    // points, capped at 1,000 atoms.
    let mut taxed = REAL_QUOTE_MINT.to_vec();
    taxed.extend_from_slice(&1u16.to_le_bytes());
    taxed.extend_from_slice(&108u16.to_le_bytes());
    taxed.extend_from_slice(&[0u8; 72]);
    for _ in 0..2 {
        taxed.extend_from_slice(&0u64.to_le_bytes());
        taxed.extend_from_slice(&1_000u64.to_le_bytes());
        taxed.extend_from_slice(&100u16.to_le_bytes());
    }
    let with_fee = chain
        .clone()
        .with(REAL_QUOTE_KEY, TOKEN_2022_PROGRAM, &taxed, 1);
    assert!(matches!(buy(&with_fee), Err(Refusal::Unsupported(_))));
}

/// **The buy that empties a curve**, through the module: a transaction of
/// mainnet whose curve had 5,734,240,575,806 tokens left and whose token
/// account held 212,634,240,575,806. With the `Global` account as mainnet
/// holds it (a migration fee of 15,000,001 lamports), 2,533,576,603
/// lamports buy the curve's last tokens and 470,013,405,798 more.
#[test]
fn a_buy_past_the_last_token_reads_the_vault_and_the_migration_fee() {
    let curve = CurveBytes::sol([
        285_634_240_575_806,
        112_696_573_319,
        5_734_240_575_806,
        82_696_573_319,
    ]);
    let (chain, at) = chain_with(&curve, 82_698_066_839);
    let pool = open(&chain, MINT);
    let vault = pda::ata(&at, &TOKEN_PROGRAM, &MINT).unwrap();
    let all = 5_734_240_575_806 + 470_013_405_798;
    let ask = |chain: &Chain, amount: u64, mode: Mode| {
        pool.quote(&query(chain, WRAPPED_SOL_MINT, amount, mode))
            .map(|q| (q.amount, q.fee_amount))
    };
    // Not held, the curve's token account is named.
    assert_eq!(
        ask(&chain, 2_533_576_603, Mode::ExactIn),
        Err(Refusal::NotHeld(vault))
    );
    let funded = chain.clone().with(
        vault,
        TOKEN_PROGRAM,
        &token_account(MINT, at, 212_634_240_575_806),
        1,
    );
    assert_eq!(
        ask(&funded, 2_533_576_603, Mode::ExactIn),
        Ok((all, 21_933_470 + 6_926_359 + 1_838_361 + 580_535))
    );
    assert_eq!(
        ask(&funded, all, Mode::ExactOut).map(|(amount, _)| amount),
        Ok(2_533_576_602)
    );
    // Up to the last token the vault is not read.
    assert_eq!(
        ask(&chain, 5_734_240_575_806, Mode::ExactOut).map(|(amount, _)| amount),
        Ok(2_308_786_222 + 21_933_470 + 6_926_359)
    );
    // The `Global` account not held is named; a token account that is not
    // the curve's program's is not a balance.
    assert_eq!(
        ask(
            &funded.clone().without(&GLOBAL),
            2_533_576_603,
            Mode::ExactIn
        ),
        Err(Refusal::NotHeld(GLOBAL))
    );
    let foreign_vault = chain.clone().with(
        vault,
        key(9),
        &token_account(MINT, at, 212_634_240_575_806),
        1,
    );
    assert!(matches!(
        ask(&foreign_vault, 2_533_576_603, Mode::ExactIn),
        Err(Refusal::Degenerate(_))
    ));

    // The curve as that buy leaves it: complete, and its token account with
    // what the migration then deposits.
    let (quoted, after) = pool
        .quote_after(&query(
            &funded,
            WRAPPED_SOL_MINT,
            2_533_576_603,
            Mode::ExactIn,
        ))
        .unwrap()
        .unwrap();
    assert_eq!(quoted.amount, all);
    assert_eq!(
        after.quote(&query(&funded, WRAPPED_SOL_MINT, 1_000_000, Mode::ExactIn)),
        Err(Refusal::Inactive("the curve is complete"))
    );

    // A coin that pays cashback and a mayhem coin have nothing after the
    // curve: past its last token there is no depth, vault or not.
    for curve in [
        CurveBytes {
            cashback: true,
            ..CurveBytes::sol(curve.reserves)
        },
        CurveBytes {
            mayhem: true,
            ..CurveBytes::sol(curve.reserves)
        },
    ] {
        let (chain, at) = chain_with(&curve, 82_698_066_839);
        let chain = chain.with(
            vault,
            TOKEN_PROGRAM,
            &token_account(MINT, at, 212_634_240_575_806),
            1,
        );
        let pool = open(&chain, MINT);
        assert_eq!(
            pool.quote(&query(
                &chain,
                WRAPPED_SOL_MINT,
                2_533_576_603,
                Mode::ExactIn
            )),
            Err(Refusal::NoDepth)
        );
    }
}

/// The pool a migration opens, as two numbers.
struct OpenedPool(u64, u64);

impl price::AfterCurve for OpenedPool {
    fn pool(&self, _cost: u64) -> Result<(u64, u64), Refusal> {
        Ok((self.0, self.1))
    }
}

/// After a buy the curve's token account holds that many tokens less, and
/// after a sale that many more: a buy that then empties the curve is priced
/// on what is really left in it.
#[test]
fn the_curve_after_a_swap_has_its_token_account_moved_too() {
    let reserves = [
        285_634_240_575_806,
        112_696_573_319,
        5_734_240_575_806,
        82_696_573_319,
    ];
    let (chain, at) = chain_with(&CurveBytes::sol(reserves), 82_698_066_839);
    let vault = pda::ata(&at, &TOKEN_PROGRAM, &MINT).unwrap();
    let held = 212_634_240_575_806u64;
    let chain = chain.with(vault, TOKEN_PROGRAM, &token_account(MINT, at, held), 1);
    let pool = open(&chain, MINT);
    let fees = Fees {
        lp: 0,
        protocol: 95,
        creator: 30,
    };
    let before = Reserves {
        virtual_token: reserves[0],
        virtual_quote: reserves[1],
        real_token: reserves[2],
        real_quote: reserves[3],
        complete: false,
    };
    for (input, amount, trade) in [
        (
            WRAPPED_SOL_MINT,
            100_000_000,
            Trade::BuyExactIn(100_000_000),
        ),
        (MINT, 1_000_000_000_000, Trade::Sell(1_000_000_000_000)),
    ] {
        let first = price::price(&before, fees, trade, &NothingAfter).unwrap();
        let (_, after) = pool
            .quote_after(&query(&chain, input, amount, Mode::ExactIn))
            .unwrap()
            .unwrap();
        // What a migration would deposit is what the account holds beyond
        // the real tokens: the same before and after, since both moved by
        // the same tokens.
        let moved = before.after(&first.moved).unwrap();
        let cost = price::price(
            &moved,
            fees,
            Trade::BuyExactOut(moved.real_token),
            &NothingAfter,
        )
        .unwrap()
        .moved
        .quote;
        let opened = OpenedPool(held - reserves[2], moved.real_quote + cost - 15_000_001);
        let spend = 3_000_000_000;
        let expected = price::price(&moved, fees, Trade::BuyExactIn(spend), &opened).unwrap();
        assert!(
            expected.amount > moved.real_token,
            "the buy goes past the curve"
        );
        assert_eq!(
            after
                .quote(&query(&chain, WRAPPED_SOL_MINT, spend, Mode::ExactIn))
                .map(|q| q.amount),
            Ok(expected.amount)
        );
    }
}

/// Two buys in a row are priced as the chain would price them: the second
/// on the curve the first leaves.
#[test]
fn a_second_swap_is_priced_on_the_curve_the_first_leaves() {
    let (chain, _) = chain_with(&CurveBytes::sol(SOL_CURVE), 100_001_696_720);
    let pool = open(&chain, MINT);
    let first = query(&chain, WRAPPED_SOL_MINT, 1_000_000_000, Mode::ExactIn);
    let (quoted, after) = pool.quote_after(&first).unwrap().unwrap();
    assert_eq!(quoted.amount, 8_571_581_041_554);
    // Of the spend, ⌊10⁹ · 10⁴ / 10125⌋ = 987,654,320 lamports reached the
    // curve; its fees, 9,382,717 and 2,962,963, are the rest.
    assert_eq!(quoted.fee_amount, 9_382_717 + 2_962_963);
    let moved = Reserves {
        virtual_token: SOL_CURVE[0] - 8_571_581_041_554,
        virtual_quote: SOL_CURVE[1] + 987_654_320,
        real_token: SOL_CURVE[2] - 8_571_581_041_554,
        real_quote: SOL_CURVE[3] + 987_654_320,
        complete: false,
    };
    let fees = Fees {
        lp: 0,
        protocol: 95,
        creator: 30,
    };
    let again = price::price(
        &moved,
        fees,
        Trade::BuyExactIn(1_000_000_000),
        &NothingAfter,
    )
    .unwrap();
    assert_eq!(after.quote(&first).map(|q| q.amount), Ok(again.amount));
    assert!(again.amount < quoted.amount);
}

// --- the descriptor and the legs ------------------------------------------------

/// The module keeps to its descriptor on every kind of curve and both
/// sides: quoted in SOL and in a token, trading V3 and V2.
#[test]
fn every_curve_keeps_to_the_descriptor() {
    let token_quote = key(62);
    let curves = [
        CurveBytes::sol(SOL_CURVE),
        CurveBytes {
            cashback: true,
            ..CurveBytes::sol(SOL_CURVE)
        },
        CurveBytes {
            quote_mint: token_quote,
            ..CurveBytes::sol(SOL_CURVE)
        },
        CurveBytes {
            quote_mint: token_quote,
            cashback: true,
            ..CurveBytes::sol(SOL_CURVE)
        },
    ];
    for curve in curves {
        let (chain, _) = chain_with(&curve, 100_001_696_720);
        let chain = chain.with(token_quote, TOKEN_PROGRAM, &plain_mint(), 1);
        let pool = open(&chain, MINT);
        let pair = pool.pair();
        for input in [pair.quote.mint, pair.base.mint] {
            let quoted = pool
                .quote(&query(&chain, input, 50_000_000, Mode::ExactIn))
                .unwrap();
            let req = request(&pool, input, 50_000_000, quoted.amount);
            assert_eq!(
                check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK),
                Ok(()),
                "cashback {}, native {}",
                curve.cashback,
                pair.quote.native
            );
        }
    }
}

/// A buy on a curve quoted in SOL, as the V3 instruction: the accounts in
/// the program's order with the buyback wallet the `Global` account lists
/// for this payer, the amount where the leg says, the minimum lowered by
/// the slippage.
#[test]
fn a_buy_in_sol_is_the_v3_instruction() {
    let (chain, at) = chain_with(&CurveBytes::sol(SOL_CURVE), 100_001_696_720);
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let chain = chain.with(accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
    let pool = open(&chain, MINT);
    let req = request(&pool, WRAPPED_SOL_MINT, 10_000_000, 86_498_694_898);
    let leg = pool.leg(&req, &chain, &CLOCK).unwrap();

    let trader_tokens = pda::ata(&TRADER, &TOKEN_PROGRAM, &MINT).unwrap();
    // The trader's key is 32 equal bytes: they fold to zero, the first
    // wallet of the list.
    let buyback: Address = "5YxQFdt3Tr9zJLvkFccqXVUwhdTWJQc1fFg2YPbxvxeD"
        .parse()
        .unwrap();
    let keys: Vec<Address> = leg.swap.accounts.iter().map(|m| m.pubkey).collect();
    assert_eq!(
        keys,
        vec![
            GLOBAL,
            MINT,
            WRAPPED_SOL_MINT,
            TOKEN_PROGRAM,
            TOKEN_PROGRAM,
            at,
            pda::ata(&at, &TOKEN_PROGRAM, &MINT).unwrap(),
            pda::ata(&at, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT).unwrap(),
            TRADER,
            trader_tokens,
            pda::ata(&TRADER, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT).unwrap(),
            accumulator,
            FEE_CONFIG,
            buyback,
            SYSTEM_PROGRAM,
            EVENT_AUTHORITY,
            PROGRAM,
        ]
    );
    assert_eq!(leg.swap.program_id, PROGRAM);
    assert_eq!(leg.swap.data[..8], instruction::BUY_EXACT_QUOTE_IN_V3);
    let at_amount = usize::from(leg.amount_in_at.unwrap());
    assert_eq!(
        leg.swap.data[at_amount..at_amount + 8],
        10_000_000u64.to_le_bytes()
    );
    assert_eq!(leg.swap.data[16..24], req.min_out().to_le_bytes());
    assert_eq!(req.min_out(), 85_633_707_949);
    // The SOL leaves the trader's own lamports; the tokens reach the
    // trader's token account, which the leg asks to exist.
    assert_eq!((leg.source, leg.destination), (TRADER, trader_tokens));
    assert_eq!(leg.token_accounts.len(), 1);
    assert_eq!(
        (leg.token_accounts[0].address, leg.token_accounts[0].owner),
        (trader_tokens, TRADER)
    );
    assert!(leg.before.is_empty());
    // The curve holds its rent and its reserves: nothing is missing.
    assert_eq!(leg.payer_rent, 0);
    assert_eq!(leg.compute_units, trade_units(&chain, &pool, &req));
}

/// The trader's volume accumulator, each way a caller can know it.
#[test]
fn the_accumulator_is_created_first_or_its_rent_is_declared() {
    let (chain, _) = chain_with(&CurveBytes::sol(SOL_CURVE), 100_001_696_720);
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let pool = open(&chain, MINT);
    let req = request(&pool, WRAPPED_SOL_MINT, 10_000_000, 86_498_694_898);
    // (128 + 137) bytes at 5,080 lamports.
    let rent = 1_346_200;

    // What the trade alone is declared at, and its creation: the address
    // is derived once more for it.
    let trade = trade_units(&chain, &pool, &req);
    let its_tries = 1_500 * accumulator_tries_beyond(&TRADER);
    // Not known: created first all the same, by the payer, which creates
    // nothing where the account is there; its rent and its compute are
    // declared, at the most a creation burns. Paid ahead, never inside
    // the trade: rent the trade may take lowers a floor in the payer's
    // lamports, room where the account is there (`route_slack`).
    let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
    assert_eq!(leg.before.len(), 1);
    assert_eq!(
        leg.before[0].data,
        instruction::INIT_USER_VOLUME_ACCUMULATOR
    );
    assert_eq!(leg.payer_rent, rent);
    assert_eq!((leg.rent_ahead, leg.rent_in_swap()), (rent, 0));
    assert_eq!(leg.compute_units, trade + CREATION_FUNDED + its_tries);
    // Without the `Rent` sysvar the budget is at the ceiling, 6,960 a byte:
    // the accumulator's rent, and what the curve's 1,696,720 lamports of
    // rent lack at that rate.
    let leg = pool
        .leg(&req, &chain.clone().without(&RENT_SYSVAR), &CLOCK)
        .unwrap();
    assert_eq!(
        leg.payer_rent,
        (128 + 137) * 6_960 + ((128 + 206) * 6_960 - 1_696_720)
    );

    // Known absent: it is created first, by the payer, and costs its rent.
    let absent = chain.clone().knowing_absent(accumulator);
    let payer = key(52);
    let paid = LegReq { payer, ..req };
    let leg = pool.leg(&paid, &absent, &CLOCK).unwrap();
    assert_eq!(leg.before.len(), 1);
    let init = &leg.before[0];
    assert_eq!(init.program_id, PROGRAM);
    assert_eq!(init.data, instruction::INIT_USER_VOLUME_ACCUMULATOR);
    assert_eq!(
        init.accounts
            .iter()
            .map(|m| (m.pubkey, m.is_signer, m.is_writable))
            .collect::<Vec<_>>(),
        vec![
            (payer, true, true),
            (TRADER, false, false),
            (accumulator, false, true),
            (SYSTEM_PROGRAM, false, false),
            (EVENT_AUTHORITY, false, false),
            (PROGRAM, false, false),
        ]
    );
    assert_eq!(leg.payer_rent, rent);
    // Paid ahead, by the creation first: none of it in the trade.
    assert_eq!((leg.rent_ahead, leg.rent_in_swap()), (rent, 0));
    assert_eq!(leg.compute_units, trade + CREATION + its_tries);

    // Present: nothing to create, nothing to pay.
    let present = chain
        .clone()
        .with(accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
    let leg = pool.leg(&req, &present, &CLOCK).unwrap();
    assert!(leg.before.is_empty());
    assert_eq!(leg.payer_rent, 0);
    assert_eq!(leg.compute_units, trade);

    // An address somebody sent lamports to is not the account yet, whatever
    // it holds: it is created first, and the creation pays what its rent
    // lacks.
    for (owner, data, lamports, costs) in [
        (SYSTEM_PROGRAM, &[][..], 1_000, rent - 1_000),
        (SYSTEM_PROGRAM, &[][..], rent + 5, 0),
        (key(9), &[0u8; ACCUMULATOR_LEN][..], 1, rent - 1),
    ] {
        let funded = chain.clone().with(accumulator, owner, data, lamports);
        let leg = pool.leg(&req, &funded, &CLOCK).unwrap();
        assert_eq!(leg.before.len(), 1, "{owner} {lamports}");
        assert_eq!(leg.payer_rent, costs, "{owner} {lamports}");
        assert_eq!(leg.rent_ahead, costs, "{owner} {lamports}");
        assert_eq!(leg.compute_units, trade + CREATION_FUNDED + its_tries);
    }
}

/// The minimum of a sale is the request's, whatever the caller knows of
/// the trader's accumulator, whoever pays, and in both families of
/// instructions. The program holds what the curve pays to the minimum;
/// where the trade creates the account, its rent leaves the wallet's
/// lamports, and is the leg's to declare.
#[test]
fn a_sales_minimum_is_the_requests_whatever_the_accumulator() {
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    // A coin that trades V3, and one that pays cashback and trades V2.
    for (cashback, sell) in [(false, instruction::SELL_V3), (true, instruction::SELL_V2)] {
        let curve = CurveBytes {
            cashback,
            ..CurveBytes::sol(SOL_CURVE)
        };
        let (chain, _) = chain_with(&curve, 100_001_696_720);
        let pool = open(&chain, MINT);
        let req = request(&pool, MINT, 8_571_581_041_554, 957_636_746);
        let minimum = |req: &LegReq, chain: &Chain| {
            let leg = pool.leg(req, chain, &CLOCK).unwrap();
            assert_eq!(leg.swap.data[..8], sell);
            assert_eq!(leg.swap.data.len(), 24);
            assert_eq!(leg.swap.data[8..16], 8_571_581_041_554u64.to_le_bytes());
            // The SOL reaches the trader's own lamports; the tokens leave
            // the trader's token account.
            assert_eq!(
                (leg.source, leg.destination),
                (pda::ata(&TRADER, &TOKEN_PROGRAM, &MINT).unwrap(), TRADER)
            );
            (
                u64::from_le_bytes(leg.swap.data[16..24].try_into().unwrap()),
                leg.before.len(),
                leg.payer_rent,
            )
        };
        // 957,636,746 less one percent, rounded down.
        assert_eq!(req.min_out(), 948_060_378);
        let funded = chain.clone().with(accumulator, SYSTEM_PROGRAM, &[], 1_000);
        let present = chain
            .clone()
            .with(accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
        let absent = chain.clone().knowing_absent(accumulator);
        // The trader pays, then another wallet does.
        let paid = LegReq {
            payer: key(52),
            ..req
        };
        // Not known: created first, if it is not there, whoever pays, and
        // its rent is declared.
        assert_eq!(minimum(&req, &chain), (948_060_378, 1, 1_346_200));
        assert_eq!(minimum(&paid, &chain), (948_060_378, 1, 1_346_200));
        for req in [&req, &paid] {
            // Created first.
            assert_eq!(minimum(req, &absent), (948_060_378, 1, 1_346_200));
            assert_eq!(minimum(req, &funded), (948_060_378, 1, 1_345_200));
            // There already.
            assert_eq!(minimum(req, &present), (948_060_378, 0, 0));
        }
        // The minimum needs no rate: without the `Rent` sysvar the leg is
        // built all the same, and what it declares for rent is at the
        // ceiling, the accumulator's and what the curve may lack.
        assert_eq!(
            minimum(&req, &chain.clone().without(&RENT_SYSVAR)),
            (948_060_378, 1, 2_472_320)
        );

        // The program takes a sale with a minimum of zero, and the leg's
        // is the request's there too: a sale whose minimum rounds down
        // to nothing, and one at a slippage of the whole.
        let dust = LegReq {
            amount_out: 1,
            ..req
        };
        assert_eq!(dust.min_out(), 0);
        assert_eq!(minimum(&dust, &chain).0, 0);
        let any_price = LegReq {
            slippage_bps: 10_000,
            ..req
        };
        assert_eq!(minimum(&any_price, &chain).0, 0);
        // One atom is one atom.
        let an_atom = LegReq {
            amount_out: 1,
            slippage_bps: 0,
            ..req
        };
        assert_eq!(minimum(&an_atom, &chain).0, 1);
    }

    // The program refuses a buy whose minimum is zero: an exact-in buy
    // at a slippage of the whole asks one atom, in both families.
    for (cashback, buy) in [
        (false, instruction::BUY_EXACT_QUOTE_IN_V3),
        (true, instruction::BUY_EXACT_QUOTE_IN_V2),
    ] {
        let curve = CurveBytes {
            cashback,
            ..CurveBytes::sol(SOL_CURVE)
        };
        let (chain, _) = chain_with(&curve, 100_001_696_720);
        let pool = open(&chain, MINT);
        let any_price = LegReq {
            slippage_bps: 10_000,
            ..request(&pool, WRAPPED_SOL_MINT, 10_000_000, 86_498_694_898)
        };
        assert_eq!(any_price.min_out(), 0);
        let leg = pool.leg(&any_price, &chain, &CLOCK).unwrap();
        assert_eq!(leg.swap.data[..8], buy);
        assert_eq!(leg.swap.data[16..24], 1u64.to_le_bytes());
    }

    // On a curve quoted in a token the minimum is the request's as on one
    // quoted in SOL, accumulator or not: what the sale pays is tokens,
    // and the accumulator's rent is lamports either way.
    let token_quote = key(62);
    for (cashback, sell) in [(false, instruction::SELL_V3), (true, instruction::SELL_V2)] {
        let curve = CurveBytes {
            quote_mint: token_quote,
            cashback,
            ..CurveBytes::sol(SOL_CURVE)
        };
        let (chain, _) = chain_with(&curve, 100_001_696_720);
        let chain = chain.with(token_quote, TOKEN_PROGRAM, &plain_mint(), 1);
        let pool = open(&chain, MINT);
        let sale = request(&pool, MINT, 8_571_581_041_554, 957_636_746);
        for chain in [
            chain.clone(),
            chain.clone().knowing_absent(accumulator),
            chain
                .clone()
                .with(accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1),
        ] {
            let leg = pool.leg(&sale, &chain, &CLOCK).unwrap();
            assert_eq!(leg.swap.data[..8], sell);
            assert_eq!(leg.swap.data[16..24], 948_060_378u64.to_le_bytes());
        }
    }
}

/// **Where another wallet pays, it pays what the venue charges too.** The
/// program takes the accumulator's rent and what a curve lacks of its own
/// from the trader's lamports, inside the trade. A leg for another payer
/// has the payer pay both ahead of it: the program's own creation of the
/// accumulator, also where the caller does not hold the account, and a
/// transfer to the curve of what it lacks, to the lamport.
#[test]
fn another_payer_pays_the_accumulator_and_the_curves_rent_first() {
    // (128 + 137) and (128 + 206) bytes at 5,080 lamports.
    let (accumulator_rent, curve_rent) = (1_346_200u64, 1_696_720u64);
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let payer = key(52);
    let metas = |ix: &dad_venue::Instruction| {
        ix.accounts
            .iter()
            .map(|m| (m.pubkey, m.is_signer, m.is_writable))
            .collect::<Vec<_>>()
    };
    let token_quote = key(62);
    for (quote_mint, cashback) in [
        (Address::default(), false),
        (Address::default(), true),
        (token_quote, false),
        (token_quote, true),
    ] {
        let curve = CurveBytes {
            quote_mint,
            cashback,
            ..CurveBytes::sol(SOL_CURVE)
        };
        let native = quote_mint == Address::default();
        // What the curve holds when it lacks nothing.
        let full = if native {
            SOL_CURVE[3] + curve_rent
        } else {
            curve_rent
        };
        for short in [0u64, 1, 250_000] {
            let (chain, at) = chain_with(&curve, full - short);
            let chain = chain.with(token_quote, TOKEN_PROGRAM, &plain_mint(), 1);
            let pool = open(&chain, MINT);
            let pair = pool.pair();
            for input in [pair.quote.mint, pair.base.mint] {
                let what = format!("quote {quote_mint}, cashback {cashback}, short {short}");
                let own = request(&pool, input, 10_000_000, 1_000);
                let paid = LegReq { payer, ..own };
                // What each trade alone is declared at, where the
                // accumulator is there: the buyback wallet is the payer's.
                let present = chain
                    .clone()
                    .with(accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
                let (trade, sponsored_trade) = (
                    trade_units(&present, &pool, &own),
                    trade_units(&present, &pool, &paid),
                );
                let creation = CREATION_FUNDED + 1_500 * accumulator_tries_beyond(&TRADER);
                // Where the trader pays and the curve lacks anything, the
                // program moves it from the trader inside the trade.
                let moved = if short > 0 { 1_975 } else { 0 };
                // The trader pays: nothing runs first for the curve, and
                // the trade takes what it lacks; the accumulator, not
                // held, is created first.
                let theirs = pool.leg(&own, &chain, &CLOCK).unwrap();
                assert_eq!(theirs.before.len(), 1, "{what}");
                assert_eq!(
                    theirs.before[0].data,
                    instruction::INIT_USER_VOLUME_ACCUMULATOR,
                    "{what}"
                );
                assert_eq!(theirs.payer_rent, accumulator_rent + short, "{what}");
                assert_eq!(theirs.rent_ahead, accumulator_rent, "{what}");
                assert_eq!(theirs.compute_units, trade + creation + moved, "{what}");
                // Another wallet pays: the same trade, the same rent
                // declared, and the payer's instructions first.
                let leg = pool.leg(&paid, &chain, &CLOCK).unwrap();
                assert_eq!(leg.payer_rent, accumulator_rent + short, "{what}");
                // All of it ahead: the payer's lamports do not move in the
                // trade.
                assert_eq!(leg.rent_ahead, leg.payer_rent, "{what}");
                let init = leg.before.last().unwrap();
                assert_eq!(init.program_id, PROGRAM, "{what}");
                assert_eq!(init.data, instruction::INIT_USER_VOLUME_ACCUMULATOR);
                assert_eq!(
                    metas(init)[..3],
                    [
                        (payer, true, true),
                        (TRADER, false, false),
                        (accumulator, false, true)
                    ],
                    "{what}"
                );
                if short == 0 {
                    assert_eq!(leg.before.len(), 1, "{what}");
                    assert_eq!(leg.compute_units, sponsored_trade + creation, "{what}");
                } else {
                    assert_eq!(leg.before.len(), 2, "{what}");
                    let transfer = &leg.before[0];
                    assert_eq!(transfer.program_id, SYSTEM_PROGRAM, "{what}");
                    assert_eq!(
                        metas(transfer),
                        [(payer, true, true), (at, false, true)],
                        "{what}"
                    );
                    assert_eq!(
                        transfer.data,
                        [&2u32.to_le_bytes()[..], &short.to_le_bytes()].concat(),
                        "{what}"
                    );
                    // And the payer's transfer of what the curve lacks.
                    assert_eq!(
                        leg.compute_units,
                        sponsored_trade + creation + 150,
                        "{what}"
                    );
                }
                // The trade itself is the trader's own, to the byte, but
                // for the buyback wallet, which is picked by the payer.
                assert_eq!(leg.swap.data, theirs.swap.data, "{what}");
                assert_eq!(leg.token_accounts[0], theirs.token_accounts[0], "{what}");
                // An accumulator that is there: nothing to create, and the
                // curve's rent alone.
                let leg = pool.leg(&paid, &present, &CLOCK).unwrap();
                assert_eq!(leg.payer_rent, short, "{what}");
                assert_eq!(leg.rent_ahead, short, "{what}");
                assert_eq!(leg.before.len(), usize::from(short > 0), "{what}");
                assert_eq!(
                    leg.compute_units,
                    sponsored_trade + if short > 0 { 150 } else { 0 },
                    "{what}"
                );
                // What is sent is a number or nothing: without the `Rent`
                // sysvar the payer's leg names it, where the trader's own
                // is budgeted at the ceiling.
                let no_rent = present.clone().without(&RENT_SYSVAR);
                assert_eq!(
                    pool.leg(&paid, &no_rent, &CLOCK),
                    Err(Decline::NotHeld(RENT_SYSVAR)),
                    "{what}"
                );
                assert_eq!(
                    pool.leg(&paid, &present.clone().knowing_absent(RENT_SYSVAR), &CLOCK),
                    Err(Decline::Absent(RENT_SYSVAR)),
                    "{what}"
                );
                let ceiling = pool.leg(&own, &no_rent, &CLOCK).unwrap();
                assert!(ceiling.before.is_empty(), "{what}");
                assert_eq!(
                    ceiling.payer_rent,
                    short + (128 + 206) * (6_960 - 5_080),
                    "{what}"
                );
                // A sysvar that does not read has no rate for either.
                let odd = present.clone().with(RENT_SYSVAR, key(0), &[1, 2, 3], 1);
                for req in [&own, &paid] {
                    assert!(
                        matches!(pool.leg(req, &odd, &CLOCK), Err(Decline::Config(_))),
                        "{what}"
                    );
                }
            }
        }
    }
}

/// **What another payer sends a curve is at most the rent of an account
/// of today's length**, 206 bytes, at the rate of the `Rent` sysvar the
/// caller holds, on a curve opened from its account as on one opened from
/// a frame. The bound is that one number whatever the length of the
/// caller's copy: a copy of an older length that lacks the whole of it is
/// sent it, and a longer copy, which lacks the rent of its own length, is
/// sent no more. A copy that lacks a lamport more is declined.
#[test]
fn another_payer_sends_a_curve_the_rent_of_todays_length_at_most() {
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let at = program::bonding_curve(&MINT).unwrap();
    let payer = key(52);
    let whole = CurveBytes {
        held_fees: [700, 300],
        ..CurveBytes::sol(SOL_CURVE)
    }
    .bytes();
    let mut longer = whole.clone();
    longer.resize(240, 0);
    // The chain's rate, and the highest it has had.
    for rate in [5_080u64, 6_960] {
        let mut sysvar = rate.to_le_bytes().to_vec();
        sysvar.extend_from_slice(&1.0f64.to_le_bytes());
        sysvar.push(50);
        let rent = |len: usize| (128 + len as u64) * rate;
        let today = rent(206);
        for bytes in [
            &whole[..49],
            &whole[..81],
            &whole[..140],
            &whole[..141],
            &whole[..150],
            &whole[..166],
            &whole[..],
            &longer[..],
        ] {
            let len = bytes.len();
            // What the curve owes: its reserves, and from 141 bytes on
            // the fees it holds.
            let owed = SOL_CURVE[3] + if len >= 141 { 1_000 } else { 0 };
            // The rent of the length a trade leaves the account at, which
            // a copy that holds what the curve owes and no more lacks.
            let its_rent = rent(len.max(206));
            for (lacks, sent) in [
                (0, Some(0)),
                (1, Some(1)),
                (today - 1, Some(today - 1)),
                (today, Some(today)),
                (today + 1, None),
                (its_rent, (len <= 206).then_some(today)),
                (its_rent + owed, None),
            ] {
                let what = format!("{rate} a byte, {len} bytes, lacking {lacks}");
                let chain = configs()
                    .with(RENT_SYSVAR, key(0), &sysvar, 1)
                    .with(at, PROGRAM, bytes, its_rent + owed - lacks)
                    .with(MINT, TOKEN_PROGRAM, &plain_mint(), 1)
                    .with(accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
                let pool = open(&chain, MINT);
                let paid = LegReq {
                    payer,
                    ..request(&pool, WRAPPED_SOL_MINT, 10_000_000, 1_000)
                };
                match (pool.leg(&paid, &chain, &CLOCK), sent) {
                    (Ok(leg), Some(sent)) => {
                        assert_eq!(leg.payer_rent, sent, "{what}");
                        assert_eq!(leg.before.len(), usize::from(sent > 0), "{what}");
                        if sent > 0 {
                            assert_eq!(leg.before[0].data[4..], sent.to_le_bytes(), "{what}");
                        }
                    }
                    (Err(Decline::Layout(_)), None) => {}
                    (leg, _) => panic!("{what}: {leg:?}"),
                }
            }
        }
    }
}

/// **A curve quoted in a token is bounded too.** It owes nothing, so a
/// copy of today's length lacks the rent at most, and none is declined:
/// one that holds nothing is sent the rent whole. A longer copy lacks the
/// rent of its own length, and is sent no more than the rent of today's:
/// past it the leg is declined, as on a curve quoted in SOL.
#[test]
fn a_longer_copy_of_a_curve_quoted_in_a_token_is_sent_the_rent_of_todays_length_at_most() {
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let at = program::bonding_curve(&MINT).unwrap();
    let payer = key(52);
    let token_quote = key(62);
    let whole = CurveBytes {
        quote_mint: token_quote,
        held_fees: [700, 300],
        ..CurveBytes::sol(SOL_CURVE)
    }
    .bytes();
    let mut longer = whole.clone();
    longer.resize(240, 0);
    for rate in [5_080u64, 6_960] {
        let mut sysvar = rate.to_le_bytes().to_vec();
        sysvar.extend_from_slice(&1.0f64.to_le_bytes());
        sysvar.push(50);
        let rent = |len: usize| (128 + len as u64) * rate;
        let today = rent(206);
        for bytes in [&whole[..150], &whole[..166], &whole[..], &longer[..]] {
            let len = bytes.len();
            let its_rent = rent(len.max(206));
            for (lacks, sent) in [
                (0, Some(0)),
                (1, Some(1)),
                (today - 1, Some(today - 1)),
                (today, Some(today)),
                // Only a longer copy can lack more.
                ((today + 1).min(its_rent), (len <= 206).then_some(today)),
                // And a copy that holds nothing lacks the rent of the
                // length a trade leaves it at.
                (its_rent, (len <= 206).then_some(today)),
            ] {
                let what = format!("{rate} a byte, {len} bytes, lacking {lacks}");
                let chain = configs()
                    .with(RENT_SYSVAR, key(0), &sysvar, 1)
                    .with(at, PROGRAM, bytes, its_rent - lacks)
                    .with(MINT, TOKEN_PROGRAM, &plain_mint(), 1)
                    .with(token_quote, TOKEN_PROGRAM, &plain_mint(), 1)
                    .with(accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
                let pool = open(&chain, MINT);
                assert!(!pool.pair().quote.native, "{what}");
                let own = request(&pool, token_quote, 10_000_000, 1_000);
                // The trader that pays for itself is taken what the copy
                // lacks, the rent of its own length at most.
                assert_eq!(
                    pool.leg(&own, &chain, &CLOCK).unwrap().payer_rent,
                    lacks,
                    "{what}"
                );
                let paid = LegReq { payer, ..own };
                match (pool.leg(&paid, &chain, &CLOCK), sent) {
                    (Ok(leg), Some(sent)) => {
                        assert_eq!(leg.payer_rent, sent, "{what}");
                        assert_eq!(leg.before.len(), usize::from(sent > 0), "{what}");
                        if sent > 0 {
                            assert_eq!(leg.before[0].data[4..], sent.to_le_bytes(), "{what}");
                        }
                    }
                    (Err(Decline::Layout(_)), None) => {}
                    (leg, _) => panic!("{what}: {leg:?}"),
                }
            }
        }
    }
}

/// **No leg is built on a `Rent` sysvar that says more than the highest
/// rate the chain has charged**, 6,960 lamports a byte in either of its
/// spellings, whoever pays: what another payer sends a curve is counted
/// at the rate the caller holds, and a wrong copy would have it send what
/// the copy says. At that rate exactly the leg is built, and sends what
/// the copy says the curve lacks: 627,920 lamports to a curve of today's
/// length that holds its rent at 5,080 a byte and lacks nothing, which is
/// the most a wrong copy of the sysvar has a payer send such a curve.
#[test]
fn a_rent_sysvar_above_the_highest_rate_builds_no_leg() {
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let payer = key(52);
    let token_quote = key(62);
    let sysvar = |written: u64, threshold: f64| {
        let mut d = written.to_le_bytes().to_vec();
        d.extend_from_slice(&threshold.to_le_bytes());
        d.push(50);
        d
    };
    for quote_mint in [Address::default(), token_quote] {
        let curve = CurveBytes {
            quote_mint,
            ..CurveBytes::sol(SOL_CURVE)
        };
        // The curve holds its rent at 5,080 a byte, and its reserves
        // where they are lamports: it lacks nothing.
        let holds = if quote_mint == Address::default() {
            SOL_CURVE[3] + 1_696_720
        } else {
            1_696_720
        };
        let (chain, at) = chain_with(&curve, holds);
        let chain = chain
            .with(token_quote, TOKEN_PROGRAM, &plain_mint(), 1)
            .with(accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
        for (written, threshold, rate) in [
            (5_080, 1.0, Some(5_080u64)),
            (6_959, 1.0, Some(6_959)),
            (6_960, 1.0, Some(6_960)),
            (3_480, 2.0, Some(6_960)),
            (6_961, 1.0, None),
            (3_481, 2.0, None),
            (1_000_000_000, 1.0, None),
            (u64::MAX, 1.0, None),
        ] {
            let what = format!("quote {quote_mint}, the sysvar says {written} at {threshold}");
            let chain = chain
                .clone()
                .with(RENT_SYSVAR, key(0), &sysvar(written, threshold), 1);
            let pool = open(&chain, MINT);
            let own = request(&pool, pool.pair().quote.mint, 10_000_000, 1_000);
            let paid = LegReq { payer, ..own };
            let Some(rate) = rate else {
                // Declined in the words of a rate above the ceiling, not
                // of a sysvar that does not read: the sysvar reads.
                for req in [&own, &paid] {
                    assert_eq!(
                        pool.leg(req, &chain, &CLOCK),
                        Err(Decline::Config(NoRate::AboveTheCeiling.reason())),
                        "{what}"
                    );
                }
                continue;
            };
            // What the copy says the curve lacks: the difference on its
            // (128 + 206) bytes.
            let lacks = (128 + 206) * (rate - 5_080);
            if rate == 6_960 {
                assert_eq!(lacks, 627_920, "{what}");
            }
            let leg = pool.leg(&paid, &chain, &CLOCK).unwrap();
            assert_eq!(leg.payer_rent, lacks, "{what}");
            assert_eq!(leg.before.len(), usize::from(lacks > 0), "{what}");
            if lacks > 0 {
                let sent = &leg.before[0];
                assert_eq!(sent.program_id, SYSTEM_PROGRAM, "{what}");
                assert_eq!(
                    (sent.accounts[0].pubkey, sent.accounts[1].pubkey),
                    (payer, at),
                    "{what}"
                );
                assert_eq!(sent.data[4..], lacks.to_le_bytes(), "{what}");
            }
            let leg = pool.leg(&own, &chain, &CLOCK).unwrap();
            assert_eq!((leg.payer_rent, leg.before.len()), (lacks, 0), "{what}");
        }
        // A sysvar that gives no rate for another reason is declined in
        // that reason's words: bytes that are not the sysvar's, one short
        // of it, and a threshold the runtime needs floating point for.
        let pool = open(&chain, MINT);
        let own = request(&pool, pool.pair().quote.mint, 10_000_000, 1_000);
        let paid = LegReq { payer, ..own };
        for (bytes, why) in [
            (sysvar(5_080, 1.0)[..16].to_vec(), NoRate::NotTheSysvar),
            (sysvar(5_080, 1.5), NoRate::Threshold),
        ] {
            let chain = chain.clone().with(RENT_SYSVAR, key(0), &bytes, 1);
            for req in [&own, &paid] {
                assert_eq!(
                    pool.leg(req, &chain, &CLOCK),
                    Err(Decline::Config(why.reason())),
                    "quote {quote_mint}, {why:?}"
                );
            }
        }
    }
    // Three reasons, three sentences: the one a stale ceiling gives is
    // not the one of bytes that do not read.
    assert_eq!(
        NoRate::NotTheSysvar.reason(),
        "the Rent sysvar does not read"
    );
    assert!(NoRate::AboveTheCeiling
        .reason()
        .contains("above the highest mainnet has charged"));
    assert_ne!(NoRate::Threshold.reason(), NoRate::NotTheSysvar.reason());
}

/// On a curve quoted in a token every account of the quote is a token
/// account: the trader's, the curve's, and the buyback wallet's own, which
/// stands where the wallet itself stands on a curve quoted in SOL.
#[test]
fn a_trade_in_a_token_names_token_accounts_of_the_quote() {
    let token_quote = key(62);
    let curve = CurveBytes {
        quote_mint: token_quote,
        ..CurveBytes::sol(SOL_CURVE)
    };
    let (chain, at) = chain_with(&curve, 100_001_696_720);
    let chain = chain.with(token_quote, TOKEN_2022_PROGRAM, &plain_mint(), 1);
    let pool = open(&chain, MINT);
    let buyback: Address = "5YxQFdt3Tr9zJLvkFccqXVUwhdTWJQc1fFg2YPbxvxeD"
        .parse()
        .unwrap();
    let quote_account =
        |owner: &Address| pda::ata(owner, &TOKEN_2022_PROGRAM, &token_quote).unwrap();

    let buy = request(&pool, token_quote, 10_000_000, 86_498_694_898);
    let leg = pool.leg(&buy, &chain, &CLOCK).unwrap();
    assert_eq!(leg.swap.accounts.len(), 17);
    assert_eq!(leg.swap.accounts[2].pubkey, token_quote);
    assert_eq!(leg.swap.accounts[4].pubkey, TOKEN_2022_PROGRAM);
    assert_eq!(leg.swap.accounts[7].pubkey, quote_account(&at));
    assert_eq!(leg.swap.accounts[10].pubkey, quote_account(&TRADER));
    assert_eq!(leg.swap.accounts[13].pubkey, quote_account(&buyback));
    assert_eq!(leg.source, quote_account(&TRADER));
    assert_eq!(
        leg.token_accounts
            .iter()
            .map(|t| (t.address, t.owner))
            .collect::<Vec<_>>(),
        vec![
            (pda::ata(&TRADER, &TOKEN_PROGRAM, &MINT).unwrap(), TRADER),
            (quote_account(&TRADER), TRADER),
            (quote_account(&buyback), buyback),
        ]
    );
    assert_eq!(
        (leg.input_token_program, leg.output_token_program),
        (TOKEN_2022_PROGRAM, TOKEN_PROGRAM)
    );

    // A sale pays the trader's own token account of the quote, which the
    // leg asks to exist.
    let sale = request(&pool, MINT, 1_000_000, 100_000);
    let leg = pool.leg(&sale, &chain, &CLOCK).unwrap();
    assert_eq!(leg.swap.accounts[10].pubkey, quote_account(&TRADER));
    assert_eq!(leg.destination, quote_account(&TRADER));
    assert_eq!(
        leg.source,
        pda::ata(&TRADER, &TOKEN_PROGRAM, &MINT).unwrap()
    );
    assert!(leg
        .token_accounts
        .iter()
        .any(|t| (t.address, t.owner) == (quote_account(&TRADER), TRADER)));
    // The program checks that account to be the signer's own: a sale for
    // another wallet is not built.
    let theirs = LegReq {
        recipient: OTHER_WALLET,
        ..sale
    };
    assert_eq!(
        pool.leg(&theirs, &chain, &CLOCK),
        Err(Decline::Recipient("a sale pays only the wallet that signs"))
    );
}

/// A buy for another wallet pays that wallet's token account, on a curve
/// quoted in SOL and on one quoted in a token; a sale pays only the signer.
/// What is the trader's stays the trader's: the signature, the account the
/// quote leaves, the volume accumulator.
#[test]
fn a_buy_reaches_another_wallet_and_a_sale_does_not() {
    let token_quote = key(62);
    for quote_mint in [Address::default(), token_quote] {
        let curve = CurveBytes {
            quote_mint,
            ..CurveBytes::sol(SOL_CURVE)
        };
        let (chain, _) = chain_with(&curve, 100_001_696_720);
        let chain = chain.with(token_quote, TOKEN_PROGRAM, &plain_mint(), 1);
        let pool = open(&chain, MINT);
        let quote = pool.pair().quote;
        let theirs = LegReq {
            recipient: OTHER_WALLET,
            ..request(&pool, quote.mint, 10_000_000, 86_498_694_898)
        };
        let leg = pool.leg(&theirs, &chain, &CLOCK).unwrap();
        let their_tokens = pda::ata(&OTHER_WALLET, &TOKEN_PROGRAM, &MINT).unwrap();
        let own_tokens = pda::ata(&TRADER, &TOKEN_PROGRAM, &MINT).unwrap();
        assert_eq!(leg.destination, their_tokens);
        assert_eq!(leg.swap.accounts[9].pubkey, their_tokens);
        assert!(leg.swap.accounts.iter().all(|m| m.pubkey != own_tokens));
        assert_eq!(leg.token_accounts[0].owner, OTHER_WALLET);
        // The trader still signs and pays, alone.
        let signers: Vec<Address> = leg
            .swap
            .accounts
            .iter()
            .filter(|m| m.is_signer)
            .map(|m| m.pubkey)
            .collect();
        assert_eq!(signers, vec![TRADER]);
        let own_quote = pda::ata(&TRADER, &TOKEN_PROGRAM, &quote.mint).unwrap();
        assert_eq!(leg.swap.accounts[10].pubkey, own_quote);
        assert_eq!(leg.source, if quote.native { TRADER } else { own_quote });
        assert_eq!(
            leg.swap.accounts[11].pubkey,
            program::user_volume_accumulator(&TRADER).unwrap()
        );

        let sale = LegReq {
            recipient: OTHER_WALLET,
            ..request(&pool, MINT, 8_571_581_041_554, 957_636_746)
        };
        assert!(
            matches!(pool.leg(&sale, &chain, &CLOCK), Err(Decline::Recipient(_))),
            "native {}",
            quote.native
        );
    }
}

/// The buyback wallet a trade names is picked by who pays the transaction,
/// from the list the `Global` account holds: a payer whose bytes fold to
/// one names the second wallet of the list, whoever trades.
#[test]
fn the_buyback_wallet_is_picked_by_the_payer() {
    let (chain, _) = chain_with(&CurveBytes::sol(SOL_CURVE), 100_001_696_720);
    let pool = open(&chain, MINT);
    let wallet = |n: usize| Address::try_from(&GLOBAL_BYTES[741 + 32 * n..773 + 32 * n]).unwrap();
    assert_eq!(
        wallet(0).to_string(),
        "5YxQFdt3Tr9zJLvkFccqXVUwhdTWJQc1fFg2YPbxvxeD"
    );
    assert_ne!(wallet(0), wallet(1));
    let mut folds_to_one = [0u8; 32];
    folds_to_one[7] = 1;
    let payer = Address::new_from_array(folds_to_one);
    let req = request(&pool, WRAPPED_SOL_MINT, 10_000_000, 86_498_694_898);
    let named = |req: &LegReq| pool.leg(req, &chain, &CLOCK).unwrap().swap.accounts[13].pubkey;
    // The trader's 32 equal bytes fold to zero.
    assert_eq!(named(&req), wallet(0));
    assert_eq!(named(&LegReq { payer, ..req }), wallet(1));
    assert_eq!(
        named(&LegReq {
            trader: payer,
            recipient: payer,
            ..req
        }),
        wallet(0)
    );
}

/// An exact-out buy is the instruction that pins the tokens: its first
/// amount is the tokens wanted, its second the most the trader pays, the
/// quoted input raised by the slippage. It is sent verbatim.
#[test]
fn an_exact_out_buy_pins_the_tokens_and_caps_the_spend() {
    let (chain, _) = chain_with(&CurveBytes::sol(SOL_CURVE), 100_001_696_720);
    let pool = open(&chain, MINT);
    let req = LegReq {
        mode: Mode::ExactOut,
        slippage_bps: 250,
        ..request(&pool, WRAPPED_SOL_MINT, 10_000_000, 86_498_694_898)
    };
    let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
    assert_eq!(leg.swap.data[..8], instruction::BUY_V3);
    assert_eq!(leg.swap.data[8..16], 86_498_694_898u64.to_le_bytes());
    assert_eq!(req.max_in(), 10_250_000);
    assert_eq!(leg.swap.data[16..24], 10_250_000u64.to_le_bytes());
    assert_eq!(leg.amount_in_at, None);
}

/// A coin that pays cashback trades with the V2 instructions, which name
/// the fee recipient and the creator's vault; on a curve quoted in a token
/// the leg asks for every token account of the quote the trade names.
#[test]
fn a_cashback_coin_trades_v2() {
    let token_quote = key(62);
    let curve = CurveBytes {
        cashback: true,
        quote_mint: token_quote,
        ..CurveBytes::sol(SOL_CURVE)
    };
    let (chain, at) = chain_with(&curve, 100_001_696_720);
    let chain = chain.with(token_quote, TOKEN_PROGRAM, &plain_mint(), 1);
    let pool = open(&chain, MINT);
    let buy = request(&pool, token_quote, 10_000_000, 86_498_694_898);
    let leg = pool.leg(&buy, &chain, &CLOCK).unwrap();
    assert_eq!(leg.swap.accounts.len(), 27);
    assert_eq!(leg.swap.data[..8], instruction::BUY_EXACT_QUOTE_IN_V2);
    let fee_recipient: Address = "2aSWZ3QXsNLVVBr1UB1HxSw7sqMRR2pv2qa5ohsTi5Gp"
        .parse()
        .unwrap();
    assert_eq!(leg.swap.accounts[6].pubkey, fee_recipient);
    let vault = program::creator_vault(&key(70)).unwrap();
    assert_eq!(leg.swap.accounts[16].pubkey, vault);
    let owners: Vec<Address> = leg.token_accounts.iter().map(|t| t.owner).collect();
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    // The trader's token account of the mint, then every token account of
    // the quote the trade names, in its order: none of them is created by
    // the program for certain.
    let buyback: Address = "5YxQFdt3Tr9zJLvkFccqXVUwhdTWJQc1fFg2YPbxvxeD"
        .parse()
        .unwrap();
    assert_eq!(
        owners,
        vec![
            TRADER,
            fee_recipient,
            buyback,
            at,
            TRADER,
            vault,
            accumulator
        ]
    );
    let named: Vec<Address> = [7, 9, 12, 15, 17, 21]
        .iter()
        .map(|i: &usize| leg.swap.accounts[*i].pubkey)
        .collect();
    assert_eq!(
        leg.token_accounts[1..]
            .iter()
            .map(|t| t.address)
            .collect::<Vec<_>>(),
        named
    );
    assert_eq!(leg.token_accounts[0].mint, MINT);
    assert!(leg.token_accounts[1..]
        .iter()
        .all(|t| t.mint == token_quote));
    // The source is the trader's token account of the quote.
    assert_eq!(
        leg.source,
        pda::ata(&TRADER, &TOKEN_PROGRAM, &token_quote).unwrap()
    );
    let sale = request(&pool, MINT, 1_000_000, 100_000);
    let leg = pool.leg(&sale, &chain, &CLOCK).unwrap();
    assert_eq!(leg.swap.accounts.len(), 26);
    assert_eq!(leg.swap.data[..8], instruction::SELL_V2);

    // A mayhem coin pays the reserved recipient.
    let mayhem = CurveBytes {
        mayhem: true,
        ..curve
    };
    let (chain, _) = chain_with(&mayhem, 100_001_696_720);
    let chain = chain.with(token_quote, TOKEN_PROGRAM, &plain_mint(), 1);
    let pool = open(&chain, MINT);
    let leg = pool.leg(&buy, &chain, &CLOCK).unwrap();
    let reserved: Address = "GesfTA3X2arioaHp8bbKdjG9vJtskViWACZoYvxp4twS"
        .parse()
        .unwrap();
    assert_eq!(leg.swap.accounts[6].pubkey, reserved);
}

/// **A curve opened again at a write is the curve its account opens
/// then** ([`Pool::reopen`]): what it carries of its earlier state (its
/// address, its token accounts, the addresses of its own a trade names)
/// is what a derivation gives, and what a new state changes (the creator,
/// whose vault a V2 trade names) is derived again. On curves quoted in
/// SOL and in a token, trading V3 and V2, at a state whose reserves moved,
/// one whose creator changed, and two an account does not come to (its
/// quote changed, its mint under the other token program): every leg and
/// quote each way is the open curve's, and a refusal is its refusal.
#[test]
fn a_curve_opened_again_is_the_curve_its_account_opens() {
    let token_quote = key(62);
    let answers = |pool: &Arc<dyn Pool>, chain: &Chain| {
        let quote = pool.pair().quote.mint;
        let buy = request(pool, quote, 10_000_000, 86_498_694_898);
        let sale = request(pool, MINT, 1_000_000, 100_000);
        (
            [buy, sale].map(|req| pool.leg(&req, chain, &CLOCK)),
            [(quote, 10_000_000), (MINT, 1_000_000)]
                .map(|(input, amount)| pool.quote(&query(chain, input, amount, Mode::ExactIn))),
        )
    };
    let mut looked_at = 0;
    for cashback in [false, true] {
        for quote_mint in [Address::default(), token_quote] {
            let first = CurveBytes {
                cashback,
                quote_mint,
                ..CurveBytes::sol(SOL_CURVE)
            };
            let held = |curve: &CurveBytes| {
                let (chain, _) = chain_with(curve, 100_001_696_720);
                chain.with(token_quote, TOKEN_PROGRAM, &plain_mint(), 1)
            };
            let chain = held(&first);
            let pool = open(&chain, MINT);
            let moved = CurveBytes {
                reserves: [
                    SOL_CURVE[0] - 1_000_000_000,
                    SOL_CURVE[1] + 30_000_000,
                    SOL_CURVE[2] - 1_000_000_000,
                    SOL_CURVE[3] + 30_000_000,
                ],
                ..first
            };
            let another_creator = CurveBytes {
                creator: key(71),
                ..first
            };
            // States a curve's account does not come to, which an open
            // answers all the same: another quote, a mint under another
            // token program.
            let another_quote = CurveBytes {
                quote_mint: if quote_mint == token_quote {
                    Address::default()
                } else {
                    token_quote
                },
                ..first
            };
            let at = MODULE.derive(&MINT).pop().unwrap();
            for (next, mint_program) in [
                (&first, TOKEN_PROGRAM),
                (&moved, TOKEN_PROGRAM),
                (&another_creator, TOKEN_PROGRAM),
                (&another_quote, TOKEN_PROGRAM),
                (&first, TOKEN_2022_PROGRAM),
            ] {
                let chain = held(next).with(MINT, mint_program, &plain_mint(), 1);
                let again = pool.reopen(&chain).expect("the module opens a curve again");
                assert_eq!(
                    again.map(|again| answers(&again, &chain)),
                    MODULE.open(&at, &chain).map(|open| answers(&open, &chain)),
                    "cashback {cashback}, quoted in {quote_mint}, next {}",
                    looked_at % 5
                );
                looked_at += 1;
            }
            // A V2 trade names the creator's vault of the state it is at.
            if cashback {
                let chain = held(&another_creator);
                let again = pool.reopen(&chain).unwrap().unwrap();
                let buy = request(&again, again.pair().quote.mint, 10_000_000, 1);
                let named = again.leg(&buy, &chain, &CLOCK).unwrap().swap.accounts;
                let vault = program::creator_vault(&key(71)).unwrap();
                assert!(named.iter().any(|meta| meta.pubkey == vault));
            }
            // An account that is no curve is refused as the venue refuses it.
            let gone = chain.clone().with(at.pool, PROGRAM, &[0u8; 8], 1);
            assert_eq!(
                pool.reopen(&gone).unwrap().err(),
                MODULE.open(&at, &gone).err()
            );
        }
    }
    assert_eq!(looked_at, 20);
}

/// **A curve opened again and again names, at every state, what that
/// state derives**: each state opened again from the one before it, not
/// from the first, with what its addresses are derived from changed
/// together and back (the creator, the quote, the cashback, the mint's
/// token program). Its buy and sale, legs and quotes, are the curve's its
/// account opens, the buy built; every buy names the curve's token
/// accounts of its mint under the mint's token program and of its quote
/// of that state; a V2 buy names the creator's vault of that state and
/// that vault's token account of that quote, and no earlier creator's
/// vault.
#[test]
fn a_curve_opened_again_and_again_names_what_its_state_derives() {
    let token_quote = key(62);
    let sol = Address::default();
    let (a, b, c) = (key(71), key(72), key(73));
    // The creator, the cashback, the quote, the mint's token program.
    let states = [
        (a, true, sol, TOKEN_PROGRAM),
        (b, true, token_quote, TOKEN_PROGRAM),
        (b, false, token_quote, TOKEN_PROGRAM),
        (a, true, token_quote, TOKEN_PROGRAM),
        (a, true, sol, TOKEN_2022_PROGRAM),
        (c, true, sol, TOKEN_2022_PROGRAM),
        (c, false, sol, TOKEN_PROGRAM),
        (b, true, sol, TOKEN_PROGRAM),
        (b, true, token_quote, TOKEN_2022_PROGRAM),
        (a, true, sol, TOKEN_PROGRAM),
    ];
    let chain_of =
        |&(creator, cashback, quote_mint, mint_program): &(Address, bool, Address, Address)| {
            let curve = CurveBytes {
                creator,
                cashback,
                quote_mint,
                ..CurveBytes::sol(SOL_CURVE)
            };
            let (chain, _) = chain_with(&curve, 100_001_696_720);
            chain
                .with(token_quote, TOKEN_PROGRAM, &plain_mint(), 1)
                .with(MINT, mint_program, &plain_mint(), 1)
        };
    let at = MODULE.derive(&MINT).pop().unwrap();
    let mut pool = open(&chain_of(&states[0]), MINT);
    let mut creators: Vec<Address> = Vec::new();
    for (n, state) in states.iter().enumerate() {
        let (creator, cashback, quote_mint, mint_program) = *state;
        let chain = chain_of(state);
        if n > 0 {
            pool = pool
                .reopen(&chain)
                .expect("the module opens a curve again")
                .unwrap_or_else(|r| panic!("state {n}: {r}"));
        }
        let fresh = MODULE.open(&at, &chain).unwrap();
        let quote = if quote_mint == sol {
            WRAPPED_SOL_MINT
        } else {
            quote_mint
        };
        let buy = request(&pool, quote, 10_000_000, 1);
        let sale = request(&pool, MINT, 1_000_000, 1);
        for req in [&buy, &sale] {
            assert_eq!(
                pool.leg(req, &chain, &CLOCK),
                fresh.leg(req, &chain, &CLOCK),
                "state {n}"
            );
            let q = query(&chain, req.input, req.amount_in, Mode::ExactIn);
            assert_eq!(pool.quote(&q), fresh.quote(&q), "state {n}");
        }
        let named: Vec<Address> = pool
            .leg(&buy, &chain, &CLOCK)
            .unwrap_or_else(|d| panic!("state {n}: {d}"))
            .swap
            .accounts
            .iter()
            .map(|meta| meta.pubkey)
            .collect();
        let of = |owner: &Address, program: &Address, mint: &Address| {
            pda::ata(owner, program, mint).unwrap()
        };
        assert!(
            named.contains(&of(&at.pool, &mint_program, &MINT)),
            "state {n}: the curve's token account of its mint"
        );
        assert!(
            named.contains(&of(&at.pool, &TOKEN_PROGRAM, &quote)),
            "state {n}: the curve's token account of its quote"
        );
        if cashback {
            let vault = program::creator_vault(&creator).unwrap();
            assert!(named.contains(&vault), "state {n}: the creator's vault");
            assert!(
                named.contains(&of(&vault, &TOKEN_PROGRAM, &quote)),
                "state {n}: the vault's token account of the quote"
            );
            for earlier in creators.iter().filter(|earlier| **earlier != creator) {
                let vault = program::creator_vault(earlier).unwrap();
                assert!(
                    !named.contains(&vault),
                    "state {n}: an earlier creator's vault"
                );
            }
        }
        creators.push(creator);
    }
}

/// What a leg needs and the caller does not hold, or the program's config
/// does not carry, declines with its name.
#[test]
fn a_leg_declines_what_it_cannot_build() {
    let (chain, _) = chain_with(&CurveBytes::sol(SOL_CURVE), 100_001_696_720);
    let pool = open(&chain, MINT);
    let buy = request(&pool, WRAPPED_SOL_MINT, 10_000_000, 86_498_694_898);
    assert!(pool.leg(&buy, &chain, &CLOCK).is_ok());
    assert_eq!(
        pool.leg(&buy, &chain.clone().without(&GLOBAL), &CLOCK),
        Err(Decline::NotHeld(GLOBAL))
    );
    // A `Global` from before the buyback list names no wallet: none is
    // made up.
    let short = chain.clone().with(GLOBAL, PROGRAM, &GLOBAL_BYTES[..741], 1);
    assert!(matches!(
        pool.leg(&buy, &short, &CLOCK),
        Err(Decline::Config(_))
    ));
    // A `Rent` sysvar that does not read has no rate to budget at.
    let mut odd = rent_sysvar();
    odd[8..16].copy_from_slice(&1.5f64.to_le_bytes());
    let odd_rent = chain.clone().with(RENT_SYSVAR, key(0), &odd, 1);
    assert!(matches!(
        pool.leg(&buy, &odd_rent, &CLOCK),
        Err(Decline::Config(_))
    ));
    // Mints that are not the curve's, either way round.
    for (input, output) in [(key(99), MINT), (WRAPPED_SOL_MINT, key(99)), (MINT, MINT)] {
        let odd = LegReq {
            input,
            output,
            ..buy
        };
        assert!(matches!(
            pool.leg(&odd, &chain, &CLOCK),
            Err(Decline::Layout(_))
        ));
    }
    // A coin that pays cashback and has no creator has no vault to name.
    let orphan = CurveBytes {
        cashback: true,
        creator: Address::default(),
        ..CurveBytes::sol(SOL_CURVE)
    };
    let (chain, _) = chain_with(&orphan, 100_001_696_720);
    let pool = open(&chain, MINT);
    assert!(matches!(
        pool.leg(&buy, &chain, &CLOCK),
        Err(Decline::Layout(_))
    ));
    // The curve's own account says so: nothing else needs to be held.
    assert!(matches!(
        pool.leg(&buy, &Chain::default(), &CLOCK),
        Err(Decline::Layout(_))
    ));
}

/// What a trade takes to keep the curve rent-exempt: the rent of its 206
/// bytes plus what on it is not the curve's, less what it holds, and
/// never more than that rent.
#[test]
fn a_curve_short_of_rent_charges_the_difference() {
    // (128 + 206) bytes at 5,080 lamports.
    let rent = 1_696_720;
    let present = |chain: Chain| {
        let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
        chain.with(accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1)
    };
    let payer_rent = |curve: &CurveBytes, lamports: u64, chain_of: &dyn Fn(Chain) -> Chain| {
        let (chain, _) = chain_with(curve, lamports);
        let chain = chain_of(present(chain));
        let pool = open(&chain, MINT);
        let input = pool.pair().quote.mint;
        pool.leg(&request(&pool, input, 10_000_000, 1_000), &chain, &CLOCK)
            .unwrap()
            .payer_rent
    };
    let same = |chain: Chain| chain;
    let sol = CurveBytes {
        held_fees: [700, 300],
        ..CurveBytes::sol(SOL_CURVE)
    };
    // Its reserves, its held fees and its rent: nothing missing, and one
    // lamport less is one lamport to pay.
    let full = SOL_CURVE[3] + 1_000 + rent;
    assert_eq!(payer_rent(&sol, full, &same), 0);
    assert_eq!(payer_rent(&sol, full - 1, &same), 1);
    // An account that holds what the curve owes and none of its rent is
    // taken the rent, and so is one that holds less, down to nothing:
    // the program takes no more than the rent.
    assert_eq!(payer_rent(&sol, full - rent + 1, &same), rent - 1);
    assert_eq!(payer_rent(&sol, full - rent, &same), rent);
    assert_eq!(payer_rent(&sol, full - rent - 1, &same), rent);
    assert_eq!(payer_rent(&sol, SOL_CURVE[3], &same), rent);
    assert_eq!(payer_rent(&sol, 0, &same), rent);
    // A curve quoted in a token owes its rent alone.
    let token_quote = key(62);
    let token = CurveBytes {
        quote_mint: token_quote,
        held_fees: [700, 300],
        ..CurveBytes::sol(SOL_CURVE)
    };
    let with_quote = |chain: Chain| chain.with(token_quote, TOKEN_PROGRAM, &plain_mint(), 1);
    assert_eq!(payer_rent(&token, rent, &with_quote), 0);
    assert_eq!(payer_rent(&token, rent - 5, &with_quote), 5);
    // Without the `Rent` sysvar the rate is the ceiling: 6,960 a byte.
    let no_rent = |chain: Chain| with_quote(chain).without(&RENT_SYSVAR);
    assert_eq!(
        payer_rent(&token, rent, &no_rent),
        (128 + 206) * 6_960 - rent
    );
    // And the most a trade takes is the rent at that rate.
    let sol_no_rent = |chain: Chain| chain.without(&RENT_SYSVAR);
    assert_eq!(payer_rent(&sol, 0, &sol_no_rent), (128 + 206) * 6_960);
}

/// **A trader that pays for itself is taken what the curve's account
/// lacks, and at most the rent of the length the trade leaves it at**:
/// today's 206 bytes, or the account's own where it is longer. The leg
/// declares that number at the rate of the `Rent` sysvar the caller
/// holds, on a copy of any length, however far its lamports are behind
/// its data.
#[test]
fn a_trader_that_pays_for_itself_is_taken_a_curves_rent_at_most() {
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let at = program::bonding_curve(&MINT).unwrap();
    let whole = CurveBytes {
        held_fees: [700, 300],
        ..CurveBytes::sol(SOL_CURVE)
    }
    .bytes();
    let mut longer = whole.clone();
    longer.resize(240, 0);
    for rate in [5_080u64, 6_960] {
        let mut sysvar = rate.to_le_bytes().to_vec();
        sysvar.extend_from_slice(&1.0f64.to_le_bytes());
        sysvar.push(50);
        let rent = |len: usize| (128 + len as u64) * rate;
        for bytes in [
            &whole[..49],
            &whole[..81],
            &whole[..140],
            &whole[..141],
            &whole[..150],
            &whole[..166],
            &whole[..],
            &longer[..],
        ] {
            let len = bytes.len();
            let owed = SOL_CURVE[3] + if len >= 141 { 1_000 } else { 0 };
            let its_rent = rent(len.max(206));
            for lacks in [
                0,
                1,
                its_rent - 1,
                its_rent,
                its_rent + 1,
                its_rent + 1_000_000_000,
                its_rent + owed - 1,
                its_rent + owed,
            ] {
                let what = format!("{rate} a byte, {len} bytes, lacking {lacks}");
                let chain = configs()
                    .with(RENT_SYSVAR, key(0), &sysvar, 1)
                    .with(at, PROGRAM, bytes, its_rent + owed - lacks)
                    .with(MINT, TOKEN_PROGRAM, &plain_mint(), 1)
                    .with(accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
                let pool = open(&chain, MINT);
                let own = request(&pool, WRAPPED_SOL_MINT, 10_000_000, 1_000);
                let leg = pool.leg(&own, &chain, &CLOCK).unwrap();
                assert_eq!(leg.payer_rent, lacks.min(its_rent), "{what}");
                assert!(leg.before.is_empty(), "{what}");
            }
        }
    }
}

// --- held to the chain ----------------------------------------------------------

/// The accounts of a `buy_exact_quote_in_v2` mainnet executed
/// (`data/README.md`), in its order.
const REAL_V2_BUY: [&str; 27] = [
    "4wTV1YmiEkRvAtNtsSGPtUrqRYQMe5SKy2uB4Jjaxnjf",
    "26rPhZmKz5j8RPRGVv5W8Zmx54zvooPjrdgUSCuvpump",
    "So11111111111111111111111111111111111111112",
    "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb",
    "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA",
    "ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL",
    "9rPYyANsfQZw3DnDmKE3YCQF5E8oD89UXoHn9JFEhJUz",
    "Bvtgim23rfocUzxVX9j9QFxTbBnH8JZxnaGLCEkXvjKS",
    "9M4giFFMxmFGXtc3feFzRai56WbBqehoSeRE5GK7gf7",
    "GAFuhgcd328SkkBYHpfadzmef9hTGAFRCi9QoCnsZQug",
    "7YhahspsSHmyFYyZN4JCwVQo84sKq4sTAEkvpicKxkPj",
    "2FcvLNdLLybCkvGajvJsFLVH1yeE7HrT2EJVT7nbFJLE",
    "4Wc5RwUfrg2sSke2Szx6ePDkzEf45aSXfhkNzdMQQxew",
    "Cu6jsrz3B6RFgHXDM4oKub1rt9kmPEeaWRNHH9pigN6J",
    "DtUB6EGhfg1iZLsyWPYhfy4pmfGLiP1FbiTEj5KMhZkL",
    "FcZGAhEjYcjPrDPPd1rFXZnkaqx5pwXzboFh4xVYPV4i",
    "BBBNh2KLN9xTTuHgfeyBu4x3ojnJi8noszfszFSYhAuk",
    "6BHf5RmAvPgySvDZJhdL4oLinyZ6bEe83ZzpYAC5CZrS",
    "GSfU6V7KdL6KPDPKCJ1yudeggMWzQU7mwM6MgqRT8qH8",
    "Hq2wp8uJ9jCPsYgNHex8RtqdvMPfVGoYwjvF1ATiwn2Y",
    "AQmH2Wt1cKt7hrC54C5TSE5eFn12QHq4qKoKcrgf79cs",
    "EDWjLchfPYKfhWz69j9E2eTLnGKxC1QHPdKRYRKogSa9",
    "8Wf5TiAheLUqBrKXeYg2JtAFFMWtKdG2BSFgqUcPVwTt",
    "pfeeUxB6jkeY1Hxd7CsFCAjcbHA9rWtchMGdZ6VojVZ",
    "11111111111111111111111111111111",
    "Ce6TQqeHC9p8KetsN6JsjHK7UTZk7nasjjnr7XxXp9F1",
    "6EF8rrecthR5Dkzon8Nwu78hRvfCKubJ14M5uBEwF6P",
];

/// **The module's V2 buy is the instruction mainnet executed**, account by
/// account: the same coin, creator and trader give the same twenty-seven
/// accounts in the same order, every derived address included (the curve
/// and its two token accounts, the trader's two, the creator's vault and
/// its token account, the coin's sharing config, the trader's accumulator
/// and its token account). The fee recipient and the buyback wallet are a
/// choice among the wallets the `Global` account lists: the transaction
/// chose others, and each of its two is followed by its own token account
/// as the module's are.
#[test]
fn a_v2_buy_names_the_accounts_mainnet_executed() {
    let real: Vec<Address> = REAL_V2_BUY.iter().map(|k| k.parse().unwrap()).collect();
    let (mint, trader) = (real[1], real[13]);
    let creator: Address = "7XAJNaUaWL6HfovmDTy1qYSMfUrVF1U2UUJet5X4PadC"
        .parse()
        .unwrap();
    let curve = CurveBytes {
        cashback: true,
        creator,
        ..CurveBytes::sol(SOL_CURVE)
    };
    let at = program::bonding_curve(&mint).unwrap();
    assert_eq!(at, real[10]);
    let chain = configs()
        .with(at, PROGRAM, &curve.bytes(), 100_001_696_720)
        .with(mint, TOKEN_2022_PROGRAM, &plain_mint(), 1);
    let pool = open(&chain, mint);
    let req = LegReq {
        trader,
        recipient: trader,
        payer: trader,
        ..request(&pool, WRAPPED_SOL_MINT, 10_000_000, 86_498_694_898)
    };
    let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
    assert_eq!(leg.swap.data[..8], instruction::BUY_EXACT_QUOTE_IN_V2);
    assert_eq!(leg.swap.data.len(), 24);
    let built: Vec<Address> = leg.swap.accounts.iter().map(|m| m.pubkey).collect();
    assert_eq!(built.len(), real.len());
    for (i, (ours, theirs)) in built.iter().zip(&real).enumerate() {
        if !(6..=9).contains(&i) {
            assert_eq!(ours, theirs, "account {i}");
        }
    }
    // The two wallets the transaction chose, each with its token account
    // of the quote right after it.
    let quote_account =
        |owner: &Address| pda::ata(owner, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT).unwrap();
    for wallet_at in [6, 8] {
        assert_eq!(quote_account(&real[wallet_at]), real[wallet_at + 1]);
        assert_eq!(quote_account(&built[wallet_at]), built[wallet_at + 1]);
    }
    // The buyback wallet it chose is one of the `Global` account's list.
    let listed: Vec<Address> = (0..8)
        .map(|n| Address::try_from(&GLOBAL_BYTES[741 + 32 * n..773 + 32 * n]).unwrap())
        .collect();
    assert!(listed.contains(&real[8]));
    assert!(listed.contains(&built[8]));
}

// --- more of a curve's rules ----------------------------------------------------

/// What a quote and a leg read on a curve quoted in SOL: no mint. The
/// curve's token account is read for the buy that goes on past the curve's
/// last token, which a coin that pays cashback and a mayhem coin do not
/// have: theirs is not asked for. A quote in an SPL Token mint is not read
/// either.
#[test]
fn a_curve_reads_the_configs_the_rent_and_its_vault_where_a_buy_goes_past_it() {
    let (chain, at) = chain_with(&CurveBytes::sol(SOL_CURVE), 100_001_696_720);
    let pool = open(&chain, MINT);
    let vault = pda::ata(&at, &TOKEN_PROGRAM, &MINT).unwrap();
    assert_eq!(
        pool.reads(&WRAPPED_SOL_MINT, Walk::WIDEST, &chain),
        vec![FEE_CONFIG, GLOBAL, vault, RENT_SYSVAR]
    );
    let token_quote = key(62);
    for curve in [
        CurveBytes {
            cashback: true,
            ..CurveBytes::sol(SOL_CURVE)
        },
        CurveBytes {
            mayhem: true,
            ..CurveBytes::sol(SOL_CURVE)
        },
        CurveBytes {
            cashback: true,
            quote_mint: token_quote,
            ..CurveBytes::sol(SOL_CURVE)
        },
    ] {
        let (chain, _) = chain_with(&curve, 100_001_696_720);
        let chain = chain.with(token_quote, TOKEN_PROGRAM, &plain_mint(), 1);
        let pool = open(&chain, MINT);
        assert_eq!(
            pool.reads(&pool.pair().quote.mint, Walk::WIDEST, &chain),
            vec![FEE_CONFIG, GLOBAL, RENT_SYSVAR]
        );
        // And with exactly those held, both ways quote: no vault, no mint.
        let held = configs();
        for input in [pool.pair().quote.mint, MINT] {
            assert!(pool
                .quote(&query(&held, input, 50_000_000, Mode::ExactIn))
                .is_ok());
        }
    }
}

/// A curve that does not trade says so before it asks for any account, and
/// a shape with no instruction says so before the curve is looked at.
#[test]
fn a_complete_curve_is_inactive_whatever_is_held() {
    let done = real_chain(REAL_CURVE_COMPLETE);
    let pool = open(&done, REAL_MINT_KEY);
    let bare = Chain::default();
    for (input, mode) in [
        (REAL_QUOTE_KEY, Mode::ExactIn),
        (REAL_QUOTE_KEY, Mode::ExactOut),
        (REAL_MINT_KEY, Mode::ExactIn),
    ] {
        assert_eq!(
            pool.quote(&query(&bare, input, 5_000_000, mode)),
            Err(Refusal::Inactive("the curve is complete"))
        );
        assert!(matches!(
            pool.quote_after(&query(&bare, input, 5_000_000, mode)),
            Some(Err(Refusal::Inactive(_)))
        ));
    }
    assert!(matches!(
        pool.quote(&query(&bare, REAL_MINT_KEY, 5_000_000, Mode::ExactOut)),
        Err(Refusal::Unsupported(_))
    ));
    assert_eq!(
        pool.quote(&query(&bare, key(99), 5_000_000, Mode::ExactIn)),
        Err(Refusal::NotThePool)
    );
}

/// The mint the real curve is quoted in carries `Pausable` and
/// `TransferHook`, neither armed. Paused, the curve does not trade; with a
/// program to call on every transfer, a trade is not one this module
/// builds.
#[test]
fn a_quote_mint_that_cannot_move_is_not_priced() {
    // The paused flag ends the `Pausable` extension, and the program id
    // ends the `TransferHook` one (`data/README.md`).
    const PAUSED_AT: usize = 371;
    const HOOK_PROGRAM_AT: usize = 477;
    assert_eq!(REAL_QUOTE_MINT[PAUSED_AT], 0);
    assert_eq!(
        REAL_QUOTE_MINT[HOOK_PROGRAM_AT..HOOK_PROGRAM_AT + 32],
        [0u8; 32]
    );
    let chain = real_chain(REAL_CURVE);
    let pool = open(&chain, REAL_MINT_KEY);
    let asked = |mint_bytes: &[u8]| {
        let chain = chain
            .clone()
            .with(REAL_QUOTE_KEY, TOKEN_2022_PROGRAM, mint_bytes, 1);
        [
            (REAL_QUOTE_KEY, Mode::ExactIn),
            (REAL_QUOTE_KEY, Mode::ExactOut),
            (REAL_MINT_KEY, Mode::ExactIn),
        ]
        .map(|(input, mode)| pool.quote(&query(&chain, input, 5_000_000, mode)))
    };
    assert!(asked(REAL_QUOTE_MINT).iter().all(Result::is_ok));
    let mut paused = REAL_QUOTE_MINT.to_vec();
    paused[PAUSED_AT] = 1;
    for answer in asked(&paused) {
        assert_eq!(
            answer,
            Err(Refusal::Inactive(
                "the mint the curve is quoted in is paused"
            ))
        );
    }
    let mut hooked = REAL_QUOTE_MINT.to_vec();
    hooked[HOOK_PROGRAM_AT..HOOK_PROGRAM_AT + 32].copy_from_slice(key(77).as_ref());
    for answer in asked(&hooked) {
        assert!(matches!(answer, Err(Refusal::Unsupported(_))), "{answer:?}");
    }
}

/// One row serves every curve only if it starts at a market cap of zero.
#[test]
fn a_fee_row_that_starts_above_zero_is_not_every_curves() {
    let (chain, _) = chain_with(&CurveBytes::sol(SOL_CURVE), 100_001_696_720);
    let pool = open(&chain, MINT);
    let buy =
        |chain: &Chain| pool.quote(&query(chain, WRAPPED_SOL_MINT, 10_000_000, Mode::ExactIn));
    // Bytes 65.. are the first table's count, then its row: a threshold of
    // sixteen bytes and the three rates.
    assert_eq!(FEE_CONFIG_BYTES[65..69], 1u32.to_le_bytes());
    assert_eq!(FEE_CONFIG_BYTES[69..85], [0u8; 16]);
    for byte in [69, 84] {
        let mut starts_higher = FEE_CONFIG_BYTES.to_vec();
        starts_higher[byte] = 1;
        let chain = chain
            .clone()
            .with(FEE_CONFIG, FEE_PROGRAM, &starts_higher, 1);
        assert_eq!(
            buy(&chain),
            Err(Refusal::Unsupported("the fee config has market-cap tiers"))
        );
    }
    assert!(buy(&chain).is_ok());
}

/// The rent a curve owes is the rent of its account at the length the
/// program brings it to: 206 bytes for an account still shorter, its own
/// length for one already longer.
#[test]
fn a_curve_owes_the_rent_of_the_length_a_trade_leaves_it_at() {
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let at = program::bonding_curve(&MINT).unwrap();
    let token_quote = key(62);
    let whole = CurveBytes {
        quote_mint: token_quote,
        ..CurveBytes::sol(SOL_CURVE)
    }
    .bytes();
    let payer_rent = |bytes: &[u8], lamports: u64| {
        let chain = configs()
            .with(at, PROGRAM, bytes, lamports)
            .with(MINT, TOKEN_PROGRAM, &plain_mint(), 1)
            .with(token_quote, TOKEN_PROGRAM, &plain_mint(), 1)
            .with(accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
        let pool = open(&chain, MINT);
        pool.leg(
            &request(&pool, token_quote, 10_000_000, 1_000),
            &chain,
            &CLOCK,
        )
        .unwrap()
        .payer_rent
    };
    // A curve of 150 bytes holding the rent of 150: the 56 bytes it grows
    // by are the trader's to pay; one of 166, the length before the
    // creation-slot tax, grows by 40, 203,200 lamports.
    assert_eq!(payer_rent(&whole[..150], (128 + 150) * 5_080), 56 * 5_080);
    assert_eq!(payer_rent(&whole[..166], (128 + 166) * 5_080), 203_200);
    assert_eq!(payer_rent(&whole, (128 + 206) * 5_080), 0);
    // A curve already longer owes the rent of its own length.
    let mut longer = whole.clone();
    longer.resize(240, 0);
    assert_eq!(payer_rent(&longer, (128 + 206) * 5_080), 34 * 5_080);
    assert_eq!(payer_rent(&longer, (128 + 240) * 5_080), 0);
}

/// The fees a curve quoted in SOL holds for sweeping are owed from an
/// account of 141 bytes on, as the program counts them: the creator's
/// eight bytes are whole at 133, and of an account shorter than 141 a
/// trade takes the rent of the bytes it adds and no fee, whatever those
/// bytes say. The same number whoever pays.
#[test]
fn the_fees_a_curve_holds_are_owed_from_141_bytes_on() {
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let at = program::bonding_curve(&MINT).unwrap();
    let whole = CurveBytes {
        held_fees: [50_000, 30_000],
        ..CurveBytes::sol(SOL_CURVE)
    }
    .bytes();
    let payer = key(52);
    for len in 125..=206u64 {
        // The rent of its length and its reserves, and not a lamport for
        // the fees written in it.
        let lamports = (128 + len) * 5_080 + SOL_CURVE[3];
        let chain = configs()
            .with(at, PROGRAM, &whole[..len as usize], lamports)
            .with(MINT, TOKEN_PROGRAM, &plain_mint(), 1)
            .with(accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
        let pool = open(&chain, MINT);
        let grows = (206 - len) * 5_080;
        let owed = if len >= 141 {
            grows + 50_000 + 30_000
        } else {
            grows
        };
        let own = request(&pool, WRAPPED_SOL_MINT, 10_000_000, 1_000);
        let leg = pool.leg(&own, &chain, &CLOCK).unwrap();
        assert_eq!((leg.payer_rent, leg.before.len()), (owed, 0), "{len}");
        let paid = LegReq { payer, ..own };
        let leg = pool.leg(&paid, &chain, &CLOCK).unwrap();
        assert_eq!((leg.payer_rent, leg.before.len()), (owed, 1), "{len}");
        assert_eq!(leg.before[0].data[4..], owed.to_le_bytes(), "{len}");
    }
}

/// On a curve quoted in a token the migration keeps no fee out of the
/// quote it deposits: a buy past the last token is priced on a pool of the
/// tokens the curve's account holds beyond its real ones and all of its
/// real quote after the last sale.
#[test]
fn a_buy_past_a_token_curve_is_priced_without_a_migration_fee() {
    let token_quote = key(62);
    let reserves = [
        285_634_240_575_806,
        112_696_573_319,
        5_734_240_575_806,
        82_696_573_319,
    ];
    let curve = CurveBytes {
        quote_mint: token_quote,
        ..CurveBytes::sol(reserves)
    };
    let (chain, at) = chain_with(&curve, 1_696_720);
    let vault = pda::ata(&at, &TOKEN_PROGRAM, &MINT).unwrap();
    let held = 212_634_240_575_806u64;
    let chain = chain
        .with(token_quote, TOKEN_PROGRAM, &plain_mint(), 1)
        .with(vault, TOKEN_PROGRAM, &token_account(MINT, at, held), 1);
    let pool = open(&chain, MINT);
    // A curve quoted in neither SOL nor USDC is charged the row of the
    // other quotes, which `accounts` reads off the recorded config.
    let fees = FeeConfig::decode(FEE_CONFIG_BYTES)
        .unwrap()
        .row(FeeClass::Other)
        .unwrap();
    assert_eq!((fees.lp, fees.protocol, fees.creator), (0, 95, 30));
    let before = Reserves {
        virtual_token: reserves[0],
        virtual_quote: reserves[1],
        real_token: reserves[2],
        real_quote: reserves[3],
        complete: false,
    };
    let cost = price::price(
        &before,
        fees,
        Trade::BuyExactOut(reserves[2]),
        &NothingAfter,
    )
    .unwrap()
    .moved
    .quote;
    let spend = 3_000_000_000;
    let opened = OpenedPool(held - reserves[2], reserves[3] + cost);
    let expected = price::price(&before, fees, Trade::BuyExactIn(spend), &opened).unwrap();
    assert!(expected.amount > reserves[2], "the buy goes past the curve");
    assert_eq!(
        pool.quote(&query(&chain, token_quote, spend, Mode::ExactIn))
            .map(|q| (q.amount, q.fee_amount)),
        Ok((expected.amount, expected.fee))
    );
    // With the fee of a curve quoted in SOL the number is another.
    let with_fee = OpenedPool(held - reserves[2], reserves[3] + cost - 15_000_001);
    assert_ne!(
        price::price(&before, fees, Trade::BuyExactIn(spend), &with_fee)
            .unwrap()
            .amount,
        expected.amount
    );
}

/// **The curve a swap leaves carries what its account still lacks.** An
/// account that holds less than the curve owes, by `short`, has none of
/// its rent: it lacks the rent and `short`, each trade takes the rent of
/// the length a trade leaves it at whole, or what is left to take, and
/// no trade's own lamports change what it is behind by. So after as many
/// swaps the account lacks what it lacked less as many rents: the leg of
/// a trader that pays for itself declares that, the rent at most, and
/// another payer is sent after it by the rule of a curve just opened, no
/// more than the rent of today's length. On copies of 49, 166, 206 and 240
/// bytes, at two rates, five trades in a row.
#[test]
fn the_curve_a_swap_leaves_carries_what_its_account_still_lacks() {
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let at = program::bonding_curve(&MINT).unwrap();
    let payer = key(52);
    let whole = CurveBytes {
        held_fees: [700, 300],
        ..CurveBytes::sol(SOL_CURVE)
    }
    .bytes();
    let mut longer = whole.clone();
    longer.resize(240, 0);
    for rate in [5_080u64, 6_960] {
        let mut sysvar = rate.to_le_bytes().to_vec();
        sysvar.extend_from_slice(&1.0f64.to_le_bytes());
        sysvar.push(50);
        let rent = |len: usize| (128 + len as u64) * rate;
        let today = rent(206);
        for bytes in [&whole[..49], &whole[..166], &whole[..], &longer[..]] {
            let len = bytes.len();
            let owed = SOL_CURVE[3] + if len >= 141 { 1_000 } else { 0 };
            let its_rent = rent(len.max(206));
            for short in [
                0,
                1,
                1_000_000,
                its_rent - 1,
                its_rent,
                its_rent + 1,
                2 * its_rent + 5,
                owed,
            ] {
                let chain = configs()
                    .with(RENT_SYSVAR, key(0), &sysvar, 1)
                    .with(at, PROGRAM, bytes, owed - short)
                    .with(MINT, TOKEN_PROGRAM, &plain_mint(), 1)
                    .with(accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
                let mut pool = open(&chain, MINT);
                for swaps in 0..5u64 {
                    let what = format!(
                        "{rate} a byte, {len} bytes, behind by {short}, after {swaps} swaps"
                    );
                    // What the account lacks now, and what the next trade
                    // takes of it.
                    let lacks = (its_rent + short).saturating_sub(swaps * its_rent);
                    let buys = swaps % 2 == 0;
                    let (input, amount) = if buys {
                        (WRAPPED_SOL_MINT, 10_000_000)
                    } else {
                        (MINT, 1_000_000_000)
                    };
                    let own = request(&pool, input, amount, 1);
                    let leg = pool.leg(&own, &chain, &CLOCK).unwrap();
                    assert_eq!(leg.payer_rent, lacks.min(its_rent), "{what}");
                    assert!(leg.before.is_empty(), "{what}");
                    let paid = LegReq { payer, ..own };
                    match (pool.leg(&paid, &chain, &CLOCK), lacks <= today) {
                        (Ok(leg), true) => {
                            assert_eq!(leg.payer_rent, lacks, "{what}");
                            assert_eq!(leg.before.len(), usize::from(lacks > 0), "{what}");
                            if lacks > 0 {
                                assert_eq!(leg.before[0].data[4..], lacks.to_le_bytes(), "{what}");
                            }
                        }
                        (Err(Decline::Layout(_)), false) => {}
                        (leg, _) => panic!("{what}: {leg:?}"),
                    }
                    // Where the account held what the curve owed, the curve
                    // a swap leaves lacks nothing at any rate, and a payer's
                    // leg reads no `Rent` sysvar for it; where it held
                    // less, the rate decides what is sent, and is named.
                    if swaps > 0 {
                        let no_rent = chain.clone().without(&RENT_SYSVAR);
                        let built = pool.leg(&paid, &no_rent, &CLOCK);
                        if short == 0 {
                            assert_eq!(built.unwrap().payer_rent, 0, "{what}");
                        } else {
                            assert_eq!(built, Err(Decline::NotHeld(RENT_SYSVAR)), "{what}");
                        }
                    }
                    let (_, after) = pool
                        .quote_after(&query(&chain, input, amount, Mode::ExactIn))
                        .unwrap()
                        .unwrap_or_else(|refusal| panic!("{what}: {refusal}"));
                    pool = after;
                }
            }
        }
    }
    // A curve quoted in a token owes nothing: no account of it is behind,
    // and the curve a swap leaves lacks nothing, whatever its account
    // held.
    let token_quote = key(62);
    let curve = CurveBytes {
        quote_mint: token_quote,
        ..CurveBytes::sol(SOL_CURVE)
    };
    for lamports in [1_696_720, 5, 0] {
        let (chain, _) = chain_with(&curve, lamports);
        let chain = chain
            .with(token_quote, TOKEN_PROGRAM, &plain_mint(), 1)
            .with(accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
        let pool = open(&chain, MINT);
        let own = request(&pool, token_quote, 10_000_000, 1);
        assert_eq!(
            pool.leg(&own, &chain, &CLOCK).unwrap().payer_rent,
            1_696_720 - lamports
        );
        let (_, after) = pool
            .quote_after(&query(&chain, token_quote, 10_000_000, Mode::ExactIn))
            .unwrap()
            .unwrap();
        for req in [own, LegReq { payer, ..own }] {
            let leg = after.leg(&req, &chain, &CLOCK).unwrap();
            assert_eq!((leg.payer_rent, leg.before.len()), (0, 0), "{lamports}");
        }
    }
}

/// **The curve a swap leaves is the curve the chain would hold**: the rent
/// the first trade paid is not asked again, where the account held what
/// the curve owed; where it held less, the program takes the rent again,
/// and the curve the swap leaves says so; and the tokens the swap moved
/// are counted whenever the caller comes to hold the curve's token
/// account, before or after.
#[test]
fn the_curve_after_a_swap_owes_what_the_swap_left_and_remembers_what_it_moved() {
    let reserves = [
        285_634_240_575_806,
        112_696_573_319,
        5_734_240_575_806,
        82_696_573_319,
    ];
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let held_by = |lamports: u64| {
        let (chain, at) = chain_with(&CurveBytes::sol(reserves), lamports);
        (
            chain.with(accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1),
            at,
        )
    };
    // A curve holding nothing of its rent or of its reserves: a trade
    // takes its rent, and no more.
    let (chain, at) = held_by(0);
    let pool = open(&chain, MINT);
    let buy = request(&pool, WRAPPED_SOL_MINT, 100_000_000, 1);
    assert_eq!(
        pool.leg(&buy, &chain, &CLOCK).unwrap().payer_rent,
        1_696_720
    );
    let first = query(&chain, WRAPPED_SOL_MINT, 100_000_000, Mode::ExactIn);
    let (_, after) = pool.quote_after(&first).unwrap().unwrap();
    // The account is still behind what the curve owes, by all of it: the
    // next trade is taken the rent again, at the rate the caller holds
    // and without the `Rent` sysvar at the highest.
    assert_eq!(
        after.leg(&buy, &chain, &CLOCK).unwrap().payer_rent,
        1_696_720
    );
    assert_eq!(
        after
            .leg(&buy, &chain.clone().without(&RENT_SYSVAR), &CLOCK)
            .unwrap()
            .payer_rent,
        (128 + 206) * 6_960
    );
    // An account that holds what the curve owes, and all, a part or none
    // of its rent: the rent the first trade paid is not asked again. Not
    // even without the `Rent` sysvar: nothing is missing at any rate.
    for (lamports, lacks) in [
        (reserves[3] + 1_696_720, 0),
        (reserves[3] + 1_696_719, 1),
        (reserves[3] + 1, 1_696_719),
        (reserves[3], 1_696_720),
    ] {
        let (chain, _) = held_by(lamports);
        let pool = open(&chain, MINT);
        assert_eq!(
            pool.leg(&buy, &chain, &CLOCK).unwrap().payer_rent,
            lacks,
            "{lamports}"
        );
        let first = query(&chain, WRAPPED_SOL_MINT, 100_000_000, Mode::ExactIn);
        let (_, after) = pool.quote_after(&first).unwrap().unwrap();
        for chain in [chain.clone(), chain.clone().without(&RENT_SYSVAR)] {
            assert_eq!(
                after.leg(&buy, &chain, &CLOCK).unwrap().payer_rent,
                0,
                "{lamports}"
            );
        }
    }

    // The token account held only after the first swap was applied: the
    // second is priced as if it had been held all along.
    let vault = pda::ata(&at, &TOKEN_PROGRAM, &MINT).unwrap();
    let held = 212_634_240_575_806u64;
    let funded = chain
        .clone()
        .with(vault, TOKEN_PROGRAM, &token_account(MINT, at, held), 1);
    let (_, after_held) = pool
        .quote_after(&query(
            &funded,
            WRAPPED_SOL_MINT,
            100_000_000,
            Mode::ExactIn,
        ))
        .unwrap()
        .unwrap();
    let past = query(&funded, WRAPPED_SOL_MINT, 3_000_000_000, Mode::ExactIn);
    let expected = after_held.quote(&past).unwrap();
    assert_eq!(after.quote(&past), Ok(expected));
    // And it is not the number of the curve before the first swap.
    assert_ne!(pool.quote(&past).map(|q| q.amount), Ok(expected.amount));
    // Not held, it is still named.
    assert_eq!(
        after.quote(&query(
            &chain,
            WRAPPED_SOL_MINT,
            3_000_000_000,
            Mode::ExactIn
        )),
        Err(Refusal::NotHeld(vault))
    );
    // Two swaps in a row leave what both moved, not what the last one did:
    // after a buy and then another buy, or a sale, the account is changed
    // by the tokens of both, and what a migration would deposit is still
    // what it held beyond the curve's real tokens at the start.
    let fees = Fees {
        lp: 0,
        protocol: 95,
        creator: 30,
    };
    let opened_at = Reserves {
        virtual_token: reserves[0],
        virtual_quote: reserves[1],
        real_token: reserves[2],
        real_quote: reserves[3],
        complete: false,
    };
    let bought = price::price(
        &opened_at,
        fees,
        Trade::BuyExactIn(100_000_000),
        &NothingAfter,
    )
    .unwrap();
    for (input, amount, second) in [
        (
            WRAPPED_SOL_MINT,
            100_000_000,
            Trade::BuyExactIn(100_000_000),
        ),
        (MINT, 1_000_000_000, Trade::Sell(1_000_000_000)),
    ] {
        let (_, twice) = after
            .quote_after(&query(&funded, input, amount, Mode::ExactIn))
            .unwrap()
            .unwrap();
        let mut curve = opened_at.after(&bought.moved).unwrap();
        let moved = price::price(&curve, fees, second, &NothingAfter)
            .unwrap()
            .moved;
        curve = curve.after(&moved).unwrap();
        let cost = price::price(
            &curve,
            fees,
            Trade::BuyExactOut(curve.real_token),
            &NothingAfter,
        )
        .unwrap()
        .moved
        .quote;
        let opened = OpenedPool(held - reserves[2], curve.real_quote + cost - 15_000_001);
        let expected =
            price::price(&curve, fees, Trade::BuyExactIn(3_000_000_000), &opened).unwrap();
        assert!(
            expected.amount > curve.real_token,
            "the buy goes past the curve"
        );
        assert_eq!(
            twice.quote(&past).map(|q| q.amount),
            Ok(expected.amount),
            "{second:?}"
        );
    }
}

// --- the spot price ------------------------------------------------------------------

/// The amounts a curve is asked for at its spot rate: from an atom to more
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

/// A chain that writes down every address it is asked for.
struct Asked<'a>(&'a Chain, std::cell::RefCell<Vec<Address>>);

impl<'a> Asked<'a> {
    fn of(chain: &'a Chain) -> Asked<'a> {
        Asked(chain, std::cell::RefCell::new(Vec::new()))
    }

    /// The addresses asked for since the last call, in order.
    fn asked(&self) -> Vec<Address> {
        std::mem::take(&mut *self.1.borrow_mut())
    }
}

impl Accounts for Asked<'_> {
    fn get(&self, key: &Address) -> Held {
        self.1.borrow_mut().push(*key);
        self.0.get(key)
    }
}

fn at_spot(
    pool: &Arc<dyn Pool>,
    chain: &dyn Accounts,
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

/// The real curve's reserves, and a curve's fees at a creator rate.
const REAL_RESERVES: Reserves = Reserves {
    virtual_token: 408_017_938_695_563,
    virtual_quote: 2_926_295_707,
    real_token: 128_117_938_695_563,
    real_quote: 1_813_546_262,
    complete: false,
};

const fn rates(creator: u64) -> Fees {
    Fees {
        lp: 0,
        protocol: 95,
        creator,
    }
}

/// **What an amount is worth before a trade moves the curve is its virtual
/// reserves and the rates a trade on it is charged**, on a curve of
/// mainnet quoted in a token at its own creator rate and on one quoted in
/// SOL at the fee program's, each way: the ladder is held to the
/// contract's page ([`check::spot`]), each answer is `price::at_spot` on
/// those reserves and rates, and two are worked by hand. The amounts of
/// the ladder a buy fills past the curve's last token are not in it: the
/// curve's rate is not theirs.
#[test]
fn the_spot_answer_is_the_virtual_reserves_and_the_rates_of_a_curve() {
    let sol = Reserves {
        virtual_token: SOL_CURVE[0],
        virtual_quote: SOL_CURVE[1],
        real_token: SOL_CURVE[2],
        real_quote: SOL_CURVE[3],
        complete: false,
    };
    let (sol_chain, _) = chain_with(&CurveBytes::sol(SOL_CURVE), 100_001_696_720);
    let mut total = (0, 0, 0);
    for (chain, mint, quote, reserves, fees) in [
        (
            real_chain(REAL_CURVE),
            REAL_MINT_KEY,
            REAL_QUOTE_KEY,
            REAL_RESERVES,
            rates(100),
        ),
        (sol_chain, MINT, WRAPPED_SOL_MINT, sol, rates(30)),
    ] {
        let pool = open(&chain, mint);
        for (input, buy) in [(quote, true), (mint, false)] {
            // What the curve itself fills: a buy of its real tokens at
            // most. Past them a quote names the curve's token account, or
            // is priced on the pool after the curve.
            let on_the_curve: Vec<u64> = SPOT_LADDER
                .into_iter()
                .filter(|amount| {
                    !buy || price::price(&reserves, fees, Trade::BuyExactIn(*amount), &NothingAfter)
                        .is_ok()
                        || *amount < 1_000
                })
                .collect();
            let held = check::spot(&*pool, &input, &on_the_curve, Walk::WIDEST, &chain, &CLOCK)
                .unwrap_or_else(|why| panic!("{mint}: {why}"));
            assert_eq!(held.refused, 0, "{mint}");
            total = (
                total.0 + held.answered,
                total.1 + held.quoted,
                total.2 + held.pinned,
            );
            for amount in SPOT_LADDER {
                for (mode, exact_in) in [(Mode::ExactIn, true), (Mode::ExactOut, false)] {
                    assert_eq!(
                        at_spot(&pool, &chain, input, amount, mode),
                        price::at_spot(&reserves, fees, buy, amount, exact_in, &NothingAfter),
                        "{mint}: {amount} of {input}, {mode:?}"
                    );
                }
            }
        }
    }
    assert_eq!(
        total,
        (38, 26, 16),
        "answered, quotes held, pinned quotes held"
    );
    // By hand, on the curve of mainnet: 408,017,938,695,563 virtual tokens
    // against 2,926,295,707 of its quote, at 95 and its own 100 basis
    // points.
    let chain = real_chain(REAL_CURVE);
    let pool = open(&chain, REAL_MINT_KEY);
    let (vt, vq) = (408_017_938_695_563u128, 2_926_295_707u128);
    assert_eq!(
        at_spot(&pool, &chain, REAL_QUOTE_KEY, 5_000_000, Mode::ExactIn),
        Ok((5_000_000 * vt * 10_000).div_ceil(vq * 10_195) as u64)
    );
    assert_eq!(
        at_spot(&pool, &chain, REAL_MINT_KEY, 7_000_000_000, Mode::ExactIn),
        Ok((7_000_000_000 * vq * 9_805).div_ceil(vt * 10_000) as u64)
    );
    // At the fee program's creator rate it would be worth more: the
    // curve's own was read.
    assert!(
        at_spot(&pool, &chain, REAL_MINT_KEY, 7_000_000_000, Mode::ExactIn).unwrap()
            < (7_000_000_000 * vq * 9_875).div_ceil(vt * 10_000) as u64
    );
    // A sale with its output pinned has no quote, and has its cost.
    assert!(matches!(
        pool.quote(&query(&chain, REAL_MINT_KEY, 49_000, Mode::ExactOut)),
        Err(Refusal::Unsupported(_))
    ));
    assert_eq!(
        at_spot(&pool, &chain, REAL_MINT_KEY, 49_000, Mode::ExactOut),
        Ok((49_000 * vt * 10_000 / (vq * 9_805)) as u64)
    );
}

/// **A small trade is paid the spot rate**: a millionth of the virtual
/// reserve it pays into is quoted the spot answer less a millionth of it
/// and the atoms of a trade, and no less. A buy's atoms are four of the
/// quote, worth what the rate makes them, and one token atom; a sale's are
/// four of the quote.
#[test]
fn a_trade_small_against_the_curve_is_paid_the_spot_rate() {
    let (sol_chain, _) = chain_with(&CurveBytes::sol(SOL_CURVE), 100_001_696_720);
    for (chain, mint, quote, vt, vq) in [
        (
            real_chain(REAL_CURVE),
            REAL_MINT_KEY,
            REAL_QUOTE_KEY,
            REAL_RESERVES.virtual_token,
            REAL_RESERVES.virtual_quote,
        ),
        (
            sol_chain,
            MINT,
            WRAPPED_SOL_MINT,
            SOL_CURVE[0],
            SOL_CURVE[1],
        ),
    ] {
        let pool = open(&chain, mint);
        for (input, reserve_in, atoms) in [(quote, vq, 4 * vt.div_ceil(vq) + 1), (mint, vt, 4)] {
            let amount = reserve_in / 1_000_000;
            assert!(amount >= 1_000, "{mint}");
            let quoted = pool
                .quote(&query(&chain, input, amount, Mode::ExactIn))
                .unwrap();
            let worth = at_spot(&pool, &chain, input, amount, Mode::ExactIn).unwrap();
            let bound = worth.div_ceil(1_000_000) + atoms;
            assert!(
                quoted.amount <= worth && worth - quoted.amount <= bound,
                "{mint}: {amount} of {input} is quoted {} and worth {worth}",
                quoted.amount
            );
        }
    }
}

/// **The spot answer is refused as a quote is, for what is wrong first**,
/// and reads what a quote of a trade the curve fills reads: the quote's
/// mint where it lives under Token-2022, then the fee program's config,
/// and no other. Not the curve's token account, which only a buy past the
/// curve's last token reads.
#[test]
fn the_spot_answer_is_refused_as_a_quote_is() {
    let chain = real_chain(REAL_CURVE);
    let pool = open(&chain, REAL_MINT_KEY);
    let (quote, mint) = (REAL_QUOTE_KEY, REAL_MINT_KEY);
    // Zero, and a mint that is not the curve's: nothing is read.
    let bare = Chain::default();
    for (input, mode) in [
        (quote, Mode::ExactIn),
        (mint, Mode::ExactOut),
        (key(99), Mode::ExactOut),
    ] {
        assert_eq!(
            at_spot(&pool, &bare, input, 0, mode),
            Err(Refusal::Degenerate("zero amount"))
        );
    }
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        assert_eq!(
            at_spot(&pool, &bare, key(99), 1, mode),
            Err(Refusal::NotThePool)
        );
    }
    // A complete curve, whatever is held.
    let done = real_chain(REAL_CURVE_COMPLETE);
    let complete = open(&done, REAL_MINT_KEY);
    for input in [quote, mint] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            assert_eq!(
                at_spot(&complete, &bare, input, 5_000_000, mode),
                Err(Refusal::Inactive("the curve is complete"))
            );
        }
    }
    assert_eq!(
        at_spot(&complete, &bare, key(99), 5_000_000, Mode::ExactIn),
        Err(Refusal::NotThePool)
    );
    // Every state a quote is refused for: one refusal, either way and in
    // either mode.
    let mut paused = REAL_QUOTE_MINT.to_vec();
    paused[371] = 1;
    let mut hooked = REAL_QUOTE_MINT.to_vec();
    hooked[477..509].copy_from_slice(key(77).as_ref());
    let mut taxed = REAL_QUOTE_MINT.to_vec();
    taxed.extend_from_slice(&1u16.to_le_bytes());
    taxed.extend_from_slice(&108u16.to_le_bytes());
    taxed.extend_from_slice(&[0u8; 72]);
    for _ in 0..2 {
        taxed.extend_from_slice(&0u64.to_le_bytes());
        taxed.extend_from_slice(&1_000u64.to_le_bytes());
        taxed.extend_from_slice(&100u16.to_le_bytes());
    }
    let with_mint = |bytes: &[u8]| chain.clone().with(quote, TOKEN_2022_PROGRAM, bytes, 1);
    let broken = [
        ("the quote's mint not held", chain.clone().without(&quote)),
        (
            "the quote's mint absent",
            chain.clone().knowing_absent(quote),
        ),
        ("a paused quote", with_mint(&paused)),
        ("a quote that calls a program", with_mint(&hooked)),
        ("a quote with a transfer fee", with_mint(&taxed)),
        (
            "the fee config not held",
            chain.clone().without(&FEE_CONFIG),
        ),
        (
            "the fee config another program's",
            chain.clone().with(FEE_CONFIG, key(9), FEE_CONFIG_BYTES, 1),
        ),
        (
            "bytes that are no fee config",
            chain.clone().with(FEE_CONFIG, FEE_PROGRAM, GLOBAL_BYTES, 1),
        ),
    ];
    let mut refusals = 0;
    for (what, held) in &broken {
        for input in [quote, mint] {
            let refusal = pool
                .quote(&query(held, input, 5_000_000, Mode::ExactIn))
                .err()
                .unwrap_or_else(|| panic!("{what}: quoted"));
            assert!(!matches!(refusal, Refusal::NoDepth), "{what}");
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                assert_eq!(
                    at_spot(&pool, held, input, 5_000_000, mode),
                    Err(refusal.clone()),
                    "{what}: {input}, {mode:?}"
                );
                refusals += 1;
            }
        }
    }
    assert_eq!(refusals, 32);
    // What it reads: the quote's mint, twice as a quote reads it, and the
    // fee config. With those alone it answers: no vault, no `Global`.
    let asked = Asked::of(&chain);
    for input in [quote, mint] {
        pool.quote(&Query {
            accounts: &asked,
            ..query(&chain, input, 5_000_000, Mode::ExactIn)
        })
        .unwrap();
        let read = asked.asked();
        assert_eq!(read, [quote, quote, FEE_CONFIG]);
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            at_spot(&pool, &asked, input, 5_000_000, mode).unwrap();
            assert_eq!(asked.asked(), read, "{input}, {mode:?}");
        }
    }
    let only = Chain::default()
        .with(quote, TOKEN_2022_PROGRAM, REAL_QUOTE_MINT, 1)
        .with(FEE_CONFIG, FEE_PROGRAM, FEE_CONFIG_BYTES, 1);
    for amount in [1, 5_000_000, u64::MAX] {
        assert!(at_spot(&pool, &only, quote, amount, Mode::ExactIn).is_ok());
        assert!(at_spot(&pool, &only, mint, amount, Mode::ExactOut).is_ok());
    }
    // A buy past the curve's last token reads the curve's token account,
    // and one the curve cannot fill has no depth with nothing after it:
    // the amount has its rate all the same, and the account is not asked
    // for.
    assert_eq!(
        pool.quote(&query(&only, quote, 100_000_000_000, Mode::ExactIn)),
        Err(Refusal::NotHeld(REAL_VAULT_KEY))
    );
    assert!(at_spot(&pool, &only, quote, 100_000_000_000, Mode::ExactIn).is_ok());
    // A curve quoted in SOL reads the fee config and nothing else; a
    // share for liquidity providers in its row is one nobody knows how to
    // charge, for a quote and for the rate.
    let (sol, _) = chain_with(&CurveBytes::sol(SOL_CURVE), 100_001_696_720);
    let sol_pool = open(&sol, MINT);
    let asked = Asked::of(&sol);
    let mut lp = FEE_CONFIG_BYTES.to_vec();
    lp[65 + 4 + 16..65 + 4 + 24].copy_from_slice(&1u64.to_le_bytes());
    let with_lp = sol.clone().with(FEE_CONFIG, FEE_PROGRAM, &lp, 1);
    for input in [WRAPPED_SOL_MINT, MINT] {
        let refusal = sol_pool
            .quote(&query(&with_lp, input, 5_000_000, Mode::ExactIn))
            .unwrap_err();
        assert!(matches!(refusal, Refusal::Unsupported(_)));
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            at_spot(&sol_pool, &asked, input, 5_000_000, mode).unwrap();
            assert_eq!(asked.asked(), [FEE_CONFIG], "{input}, {mode:?}");
            assert_eq!(
                at_spot(&sol_pool, &with_lp, input, 5_000_000, mode),
                Err(refusal.clone())
            );
        }
    }
}

/// **A curve that holds no quote has nothing to pay a sale with, and a
/// curve with no real token left sells its next atom on the pool after
/// it.** The first is every curve before its first buy: no sale is
/// quoted at any size, and the spot answer of a sale has no depth, while a
/// buy has its rate. The second is a state no trade leaves, written here:
/// a coin that goes on to a pool is priced on that pool, read from the
/// curve's token account and the migration fee as a buy past the curve
/// reads them; a mayhem coin and a coin that pays cashback have nothing
/// after the curve, and no depth.
#[test]
fn a_curve_with_nothing_to_trade_one_way_has_no_spot_rate_that_way() {
    let fresh = CurveBytes::sol([
        1_073_000_000_000_000,
        30_000_000_000,
        793_100_000_000_000,
        0,
    ]);
    let (chain, _) = chain_with(&fresh, 1_696_720);
    let pool = open(&chain, MINT);
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        assert_eq!(
            at_spot(&pool, &chain, MINT, 1_000_000, mode),
            Err(Refusal::NoDepth)
        );
        assert!(at_spot(&pool, &chain, WRAPPED_SOL_MINT, 1_000_000, mode).is_ok());
    }
    for sold in [1, 1_000_000, 1_000_000_000_000, u64::MAX] {
        assert!(pool
            .quote(&query(&chain, MINT, sold, Mode::ExactIn))
            .is_err());
    }
    let held = check::spot(&*pool, &MINT, &SPOT_LADDER, Walk::WIDEST, &chain, &CLOCK).unwrap();
    assert_eq!((held.answered, held.refused), (0, 11));

    // No real token left, and not complete.
    let sold_out = [279_900_000_000_000, 115_005_359_541, 0, 85_005_359_541];
    let (chain, at) = chain_with(&CurveBytes::sol(sold_out), 85_006_853_061);
    let vault = pda::ata(&at, &TOKEN_PROGRAM, &MINT).unwrap();
    let pool = open(&chain, MINT);
    assert_eq!(
        at_spot(&pool, &chain, WRAPPED_SOL_MINT, 10_000_000, Mode::ExactIn),
        Err(Refusal::NotHeld(vault))
    );
    let funded = chain.clone().with(
        vault,
        TOKEN_PROGRAM,
        &token_account(MINT, at, 206_900_000_000_000),
        1,
    );
    // The pool the migration opens: the tokens the account holds against
    // the curve's quote, the atom such a buy pays the curve, less the
    // migration's fee of 15,000,001 lamports.
    let pool_quote = 85_005_359_541u128 + 1 - 15_000_001;
    assert_eq!(
        at_spot(&pool, &funded, WRAPPED_SOL_MINT, 10_000_000, Mode::ExactIn),
        Ok((10_000_000 * 206_900_000_000_000u128 * 10_000).div_ceil(pool_quote * 10_125) as u64)
    );
    let quoted = pool
        .quote(&query(&funded, WRAPPED_SOL_MINT, 10_000_000, Mode::ExactIn))
        .unwrap();
    let worth = at_spot(&pool, &funded, WRAPPED_SOL_MINT, 10_000_000, Mode::ExactIn).unwrap();
    assert!(
        quoted.amount <= worth && worth - quoted.amount < worth / 5_000,
        "{} {worth}",
        quoted.amount
    );
    assert_eq!(
        at_spot(
            &pool,
            &funded.clone().without(&GLOBAL),
            WRAPPED_SOL_MINT,
            10_000_000,
            Mode::ExactIn
        ),
        Err(Refusal::NotHeld(GLOBAL))
    );
    // A sale on that curve is the curve's.
    assert!(at_spot(&pool, &chain, MINT, 10_000_000, Mode::ExactIn).is_ok());
    for curve in [
        CurveBytes {
            cashback: true,
            ..CurveBytes::sol(sold_out)
        },
        CurveBytes {
            mayhem: true,
            ..CurveBytes::sol(sold_out)
        },
    ] {
        let (chain, _) = chain_with(&curve, 85_006_853_061);
        let pool = open(&chain, MINT);
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            assert_eq!(
                at_spot(&pool, &chain, WRAPPED_SOL_MINT, 10_000_000, mode),
                Err(Refusal::NoDepth)
            );
        }
        assert!(pool
            .quote(&query(&chain, WRAPPED_SOL_MINT, 10_000_000, Mode::ExactIn))
            .is_err());
    }
}

// --- what a leg declares, part by part --------------------------------------

/// The program's own number of a trade, as the module's page gives it: by
/// family (the first one, V3, or the second) and by whether the curve is
/// quoted in SOL, a buy of a pinned spend, a pinned buy and a sale.
const OWN_UNITS: [((bool, bool), [u32; 3]); 4] = [
    ((true, true), [45_757, 44_414, 41_755]),
    ((true, false), [54_120, 52_891, 52_312]),
    ((false, true), [75_571, 74_241, 63_280]),
    ((false, false), [89_830, 88_613, 85_284]),
];

/// The transfers of the quote, first family and second, on a curve quoted
/// in a token; one less, and these units less, for a mayhem coin.
const QUOTE_TRANSFERS: [u32; 2] = [2, 4];
const MAYHEM_LESS: u32 = 2_700;

/// What the program burns more reading each of the wallets' token
/// accounts a trade reads, left at its costliest: the coin's, and the
/// quote's on a curve quoted in a token.
const WALLET_READ: u32 = 29;

/// **What the last transfer from the trader's account burns more where
/// it clears the delegate**, once for the account a trade takes from:
/// under Token-2022 and under SPL Token.
fn cleared(side: &dad_venue::Side) -> u32 {
    if side.token_program == TOKEN_2022_PROGRAM {
        8
    } else {
        1
    }
}

/// **What a transfer of `side` from a wallet's account (`from`) or to one
/// is declared at more**, for what an owner can leave its own account of
/// the mint in: under Token-2022 326 units from it and 269 to it; under
/// SPL Token 6 from it; nothing for a quote in SOL. The mints here let no
/// account take a confidential state: held to what `dad_token` reads off
/// them.
fn wallets_units(chain: &Chain, side: &dad_venue::Side, from: bool) -> u32 {
    if side.native {
        return 0;
    }
    let units = if side.token_program == TOKEN_2022_PROGRAM {
        if from {
            326
        } else {
            269
        }
    } else if from {
        6
    } else {
        0
    };
    let mint = &chain.held[&side.mint];
    assert_eq!(
        dad_token::compute::own_units(&mint.data, &side.token_program, from),
        Ok(units),
        "{}",
        side.mint
    );
    units
}

/// The creation of the trader's volume accumulator, where nothing is at
/// its address and where lamports are, besides its tries.
const CREATION: u32 = 15_757;
const CREATION_FUNDED: u32 = 19_311;

/// How many addresses a program tries beyond the first on its way to the
/// one `seeds` give under `program`, by the chain's own derivation.
fn tries_beyond(seeds: &[&[u8]], program: &Address) -> u32 {
    255 - u32::from(pda::find(seeds, program).unwrap().1)
}

/// The same of `owner`'s token account of `side`.
fn account_tries_beyond(owner: &Address, side: &dad_venue::Side) -> u32 {
    tries_beyond(
        &[
            owner.as_ref(),
            side.token_program.as_ref(),
            side.mint.as_ref(),
        ],
        &dad_token::address::ASSOCIATED_TOKEN_PROGRAM,
    )
}

/// What a transfer of `side` is declared at on `chain`: its token
/// program's number for the mint, and a unit for each 250 bytes of it.
fn transfer_units(chain: &Chain, side: &dad_venue::Side) -> u32 {
    let mint = &chain.held[&side.mint];
    dad_token::compute::transfer_units(&side.mint, &mint.data, &side.token_program).unwrap()
        + dad_token::compute::handed_units(mint.data.len())
}

/// **What a leg declares for `req`'s trade on `pool`**, counted here apart
/// from the module, where the trader's accumulator is there and the curve
/// lacks nothing of its rent: the program's own number, less a mayhem
/// coin's on a curve quoted in a token; 23 units for each extension of a
/// quote under Token-2022 the program looks past; the coin moved once and
/// the quote as many times as the family moves it; on each transfer from
/// or to a wallet's account what its owner can give it (a buy moves the
/// coin to the recipient and every transfer of the quote from the trader,
/// a sale the coin from the trader and the quote once to it), and the
/// program's read of each of the wallets' accounts; and 1,500 units for
/// each try beyond the first of every address the program derives, from
/// the seeds of each.
fn trade_units(chain: &Chain, pool: &Arc<dyn Pool>, req: &LegReq) -> u32 {
    use dad_venue_pumpfun::accounts::{BondingCurve, Global};
    let curve = BondingCurve::decode(&chain.held[&pool.key()].data).unwrap();
    let (base, quote) = (pool.pair().base, pool.pair().quote);
    let first = !curve.is_cashback_coin.unwrap_or(false);
    let mayhem = curve.is_mayhem_mode.unwrap_or(false);
    let native = quote.native;
    let kind = if req.input == base.mint {
        2
    } else if req.mode == Mode::ExactOut {
        1
    } else {
        0
    };
    let mut own = OWN_UNITS
        .iter()
        .find(|(of, _)| *of == (first, native))
        .unwrap()
        .1[kind];
    let mut quote_transfers = if native {
        0
    } else {
        QUOTE_TRANSFERS[usize::from(!first)]
    };
    if mayhem && !native {
        own -= MAYHEM_LESS;
        quote_transfers -= 1;
    }
    let (quote_transfer, look) = if native {
        (0, 0)
    } else {
        let mint = &chain.held[&quote.mint];
        (transfer_units(chain, &quote), look_units(&mint.data))
    };
    let global = Global::decode(&chain.held[&GLOBAL].data).unwrap();
    let buyback = global.buyback_recipient(&req.payer).unwrap();
    let accumulator = program::user_volume_accumulator(&req.trader).unwrap();
    let twice = if native { 1 } else { 2 };
    let mut tries = tries_beyond(
        &[program::seed::USER_VOLUME_ACCUMULATOR, req.trader.as_ref()],
        &PROGRAM,
    ) + tries_beyond(
        &[program::seed::BONDING_CURVE, base.mint.as_ref()],
        &PROGRAM,
    ) + account_tries_beyond(&pool.key(), &base)
        + twice * account_tries_beyond(&pool.key(), &quote);
    if first {
        if !native {
            tries += account_tries_beyond(&buyback, &quote);
        }
    } else {
        let creator = curve.creator.unwrap();
        let fee_recipient = if mayhem {
            global.reserved_fee_recipient
        } else {
            global.fee_recipient
        }
        .unwrap();
        let vault = program::creator_vault(&creator).unwrap();
        tries += tries_beyond(&[program::seed::CREATOR_VAULT, creator.as_ref()], &PROGRAM)
            + tries_beyond(
                &[program::seed::SHARING_CONFIG, base.mint.as_ref()],
                &FEE_PROGRAM,
            )
            + twice
                * (account_tries_beyond(&fee_recipient, &quote)
                    + account_tries_beyond(&buyback, &quote)
                    + account_tries_beyond(&vault, &quote)
                    + account_tries_beyond(&accumulator, &quote));
    }
    own + look
        + transfer_units(chain, &base)
        + quote_transfers * quote_transfer
        + wallets_part(chain, pool, req)
        + 1_500 * tries
}

/// **What a leg declares for the wallets' accounts of `req`'s trade on
/// `pool`**: on each transfer from or to one what such an account costs
/// at its costliest, a buy moving the coin to the recipient and every
/// transfer of the quote from the trader, a sale the coin from the trader
/// and the quote once to it; once, where the trade takes from a token
/// account, what the last transfer from it burns more clearing its
/// delegate; and the program's read of each of the wallets' accounts, the
/// coin's and the quote's in a token.
fn wallets_part(chain: &Chain, pool: &Arc<dyn Pool>, req: &LegReq) -> u32 {
    use dad_venue_pumpfun::accounts::BondingCurve;
    let curve = BondingCurve::decode(&chain.held[&pool.key()].data).unwrap();
    let (base, quote) = (pool.pair().base, pool.pair().quote);
    let first = !curve.is_cashback_coin.unwrap_or(false);
    let mayhem = curve.is_mayhem_mode.unwrap_or(false);
    let quote_transfers = if quote.native {
        0
    } else {
        QUOTE_TRANSFERS[usize::from(!first)] - u32::from(mayhem)
    };
    let wallets = if req.input == quote.mint {
        wallets_units(chain, &base, false)
            + quote_transfers * wallets_units(chain, &quote, true)
            + if quote.native { 0 } else { cleared(&quote) }
    } else {
        wallets_units(chain, &base, true)
            + quote_transfers.min(1) * wallets_units(chain, &quote, false)
            + cleared(&base)
    };
    wallets + WALLET_READ * (1 + u32::from(!quote.native))
}

/// **What the program's look through a quote's mint under Token-2022 is
/// declared at**: 23 units for each extension it goes past to the fee, 3
/// more where bytes follow the last, and where the mint has a fee, 116
/// for computing one that takes nothing and 968 for one that names a
/// rate.
fn look_units(mint: &[u8]) -> u32 {
    let look = dad_token::compute::fee_look(mint, &TOKEN_2022_PROGRAM).unwrap();
    let mut units = 23 * look.entries + if look.past_the_last { 3 } else { 0 };
    if look.found {
        let fee = dad_token::mint::transfer_fee_config(mint).unwrap().unwrap();
        let rate =
            fee.older.transfer_fee_basis_points != 0 || fee.newer.transfer_fee_basis_points != 0;
        units += if rate { 968 } else { 116 };
    }
    units
}

/// The tries beyond the first of the account of `trader`'s volume.
fn accumulator_tries_beyond(trader: &Address) -> u32 {
    tries_beyond(
        &[program::seed::USER_VOLUME_ACCUMULATOR, trader.as_ref()],
        &PROGRAM,
    )
}

/// A chain that holds a curve of `mint` and the mint (an SPL Token one),
/// and a mint of the quote at `quote_mint` where the curve is quoted in
/// a token.
fn curve_of(curve: &CurveBytes, mint: Address, lamports: u64) -> Chain {
    let at = program::bonding_curve(&mint).unwrap();
    let chain = configs().with(at, PROGRAM, &curve.bytes(), lamports).with(
        mint,
        TOKEN_PROGRAM,
        &plain_mint(),
        1,
    );
    if curve.quote_mint == Address::default() {
        chain
    } else {
        chain.with(curve.quote_mint, TOKEN_PROGRAM, &plain_mint(), 1)
    }
}

/// **A leg's number is its instruction's and 1,500 units for each try
/// beyond the first of every address the program derives for the
/// trade**: the trader's volume account, the curve and its token accounts
/// on every trade, the buyback wallet's on the first family's of a curve
/// quoted in a token, and on the second family's the creator's vault, the
/// sharing config and the token accounts of the quote of the four wallets
/// the trade pays, those of the quote twice on a curve quoted in a token.
/// Each count is the chain's own derivation of the address, made here
/// apart from the module's, over coins, creators and traders whose
/// addresses are at one try to six and more. Where the trader's
/// accumulator is not there, the leg declares its creation besides, which
/// derives its address once more.
#[test]
fn a_leg_counts_the_tries_of_every_address_its_trade_derives() {
    let quote_token = key(62);
    let mut seen = std::collections::BTreeSet::new();
    for (quote_mint, cashback) in [
        (Address::default(), false),
        (Address::default(), true),
        (quote_token, false),
        (quote_token, true),
    ] {
        for n in 0..24u8 {
            let mint = key(100 + n);
            let trader = key(130 + n);
            let curve = CurveBytes {
                quote_mint,
                cashback,
                creator: key(200 + n),
                ..CurveBytes::sol(SOL_CURVE)
            };
            let full = if quote_mint == Address::default() {
                SOL_CURVE[3] + 1_696_720
            } else {
                1_696_720
            };
            let chain = curve_of(&curve, mint, full);
            let pool = open(&chain, mint);
            let pair = pool.pair();
            let accumulator = program::user_volume_accumulator(&trader).unwrap();
            let there = chain
                .clone()
                .with(accumulator, PROGRAM, &[0u8; ACCUMULATOR_LEN], 1);
            let its_tries = 1_500 * accumulator_tries_beyond(&trader);
            for (input, mode) in [
                (pair.quote.mint, Mode::ExactIn),
                (pair.quote.mint, Mode::ExactOut),
                (pair.base.mint, Mode::ExactIn),
            ] {
                let req = LegReq {
                    trader,
                    recipient: trader,
                    payer: trader,
                    mode,
                    ..request(&pool, input, 10_000_000, 1_000)
                };
                let expected = trade_units(&there, &pool, &req);
                let declared = |chain: &Chain| pool.leg(&req, chain, &CLOCK).unwrap().compute_units;
                let what = format!("{quote_mint} {cashback} {n} {input} {mode:?}");
                assert_eq!(declared(&there), expected, "{what}");
                let absent = chain.clone().knowing_absent(accumulator);
                let sent = chain.clone().with(accumulator, SYSTEM_PROGRAM, &[], 1);
                assert_eq!(declared(&absent), expected + CREATION + its_tries, "{what}");
                assert_eq!(
                    declared(&sent),
                    expected + CREATION_FUNDED + its_tries,
                    "{what}"
                );
                // Not held: the trade may create it, at the most a
                // creation burns.
                assert_eq!(
                    declared(&chain),
                    expected + CREATION_FUNDED + its_tries,
                    "{what}"
                );
            }
            seen.insert(accumulator_tries_beyond(&trader));
        }
    }
    // The tries moved: traders' accounts at several tries were met.
    assert!(seen.len() >= 4 && seen.contains(&0), "{seen:?}");
}

/// A Token-2022 mint with `entries`, each a type and its value.
fn mint_with(entries: &[(u16, Vec<u8>)]) -> Vec<u8> {
    let mut d = plain_mint();
    d.resize(165, 0);
    d.push(1);
    for (kind, value) in entries {
        d.extend_from_slice(&kind.to_le_bytes());
        d.extend_from_slice(&(value.len() as u16).to_le_bytes());
        d.extend_from_slice(value);
    }
    d
}

/// Three extensions a transfer does not look for: a close authority, a
/// scaled amount, interest.
fn three_others() -> Vec<(u16, Vec<u8>)> {
    vec![(3, vec![1; 32]), (25, vec![0; 56]), (10, vec![0; 52])]
}

/// A transfer fee of `bps` in both schedules, capped at no atom.
fn fee_capped_at_nothing(bps: u16) -> (u16, Vec<u8>) {
    let mut value = vec![0u8; 72];
    for _ in 0..2 {
        value.extend_from_slice(&0u64.to_le_bytes());
        value.extend_from_slice(&0u64.to_le_bytes());
        value.extend_from_slice(&bps.to_le_bytes());
    }
    (1, value)
}

/// **A leg counts each transfer by its mint, and what the program does
/// besides by what the curve is.** Besides its own units and the tries
/// of its addresses, a trade burns:
///
/// - for each transfer, what the token program burns for the mint, and a
///   unit for every 250 bytes of the mint, which the program is handed:
///   the coin once, and on a curve quoted in a token the quote twice,
///   four times under the second family;
/// - for a quote under Token-2022, the program's own look through its
///   mint for a fee: 23 units an extension, 3 where bytes follow the
///   last, and 116 more where the mint has a fee that takes nothing, 968
///   where it names a rate;
/// - for a mayhem coin quoted in a token, one transfer of the quote and
///   2,700 units less;
/// - where the trader pays and the curve lacks anything of its rent,
///   1,943 for moving it, and 2 for extending an account of an earlier
///   length;
/// - for a buy that may take the curve's last token, 5,580 for its
///   completion, and 17,718 where it may go on past the curve.
#[test]
fn a_leg_counts_its_transfers_by_their_mints_and_what_the_curve_is() {
    let accumulator = program::user_volume_accumulator(&TRADER).unwrap();
    let there = |chain: Chain| chain.with(accumulator, PROGRAM, &[0; ACCUMULATOR_LEN], 1);
    let quote_token = key(62);
    // What a buy of a pinned spend, a pinned buy and a sale declare.
    let declared = |chain: &Chain| -> [u32; 3] {
        let pool = open(chain, MINT);
        let pair = pool.pair();
        [
            (pair.quote.mint, Mode::ExactIn),
            (pair.quote.mint, Mode::ExactOut),
            (pair.base.mint, Mode::ExactIn),
        ]
        .map(|(input, mode)| {
            let req = LegReq {
                mode,
                ..request(&pool, input, 10_000_000, 1_000)
            };
            pool.leg(&req, chain, &CLOCK).unwrap().compute_units
        })
    };
    let moved = |units: [u32; 3], by: i64| units.map(|units| i64::from(units) + by);
    let wide = |units: [u32; 3]| units.map(i64::from);
    for (quote_mint, cashback) in [
        (Address::default(), false),
        (Address::default(), true),
        (quote_token, false),
        (quote_token, true),
    ] {
        let curve = CurveBytes {
            quote_mint,
            cashback,
            ..CurveBytes::sol(SOL_CURVE)
        };
        let native = quote_mint == Address::default();
        let full = if native {
            SOL_CURVE[3] + 1_696_720
        } else {
            1_696_720
        };
        let what = format!("{quote_mint}, {cashback}");
        let chain = there(curve_of(&curve, MINT, full));
        let as_it_is = declared(&chain);
        // What the module declares on `chain` is the count of its parts.
        let counted = |chain: &Chain| -> [u32; 3] {
            let pool = open(chain, MINT);
            let pair = pool.pair();
            [
                (pair.quote.mint, Mode::ExactIn),
                (pair.quote.mint, Mode::ExactOut),
                (pair.base.mint, Mode::ExactIn),
            ]
            .map(|(input, mode)| {
                let req = LegReq {
                    mode,
                    ..request(&pool, input, 10_000_000, 1_000)
                };
                trade_units(chain, &pool, &req)
            })
        };
        assert_eq!(as_it_is, counted(&chain), "{what}");
        // The wallets' accounts: under SPL Token, as the mints here are, 6
        // units on a transfer from one and nothing to one; both mints
        // under Token-2022, 269 to one and 326 from one; once from the
        // account a trade takes from, for the delegate its last transfer
        // clears, 1 under SPL Token and 8 under Token-2022, none on a buy
        // quoted in SOL; and 29 for the program's read of each.
        let wallets = |chain: &Chain| {
            let pool = open(chain, MINT);
            let pair = pool.pair();
            [
                (pair.quote.mint, Mode::ExactIn),
                (pair.quote.mint, Mode::ExactOut),
                (pair.base.mint, Mode::ExactIn),
            ]
            .map(|(input, mode)| {
                let req = LegReq {
                    mode,
                    ..request(&pool, input, 10_000_000, 1_000)
                };
                wallets_part(chain, &pool, &req)
            })
        };
        let (buy, sale) = match (native, cashback) {
            (true, _) => (29, 6 + 1 + 29),
            (false, false) => (2 * 6 + 1 + 2 * 29, 6 + 1 + 2 * 29),
            (false, true) => (4 * 6 + 1 + 2 * 29, 6 + 1 + 2 * 29),
        };
        assert_eq!(
            wallets(&chain),
            [buy, buy, sale],
            "{what}: the wallets' accounts"
        );
        let mut under_2022 = chain
            .clone()
            .with(MINT, TOKEN_2022_PROGRAM, &plain_mint(), 1);
        if !native {
            under_2022 = under_2022.with(quote_token, TOKEN_2022_PROGRAM, &plain_mint(), 1);
        }
        let (buy, sale) = match (native, cashback) {
            (true, _) => (269 + 29, 326 + 8 + 29),
            (false, false) => (269 + 2 * 326 + 8 + 2 * 29, 326 + 269 + 8 + 2 * 29),
            (false, true) => (269 + 4 * 326 + 8 + 2 * 29, 326 + 269 + 8 + 2 * 29),
        };
        assert_eq!(
            wallets(&under_2022),
            [buy, buy, sale],
            "{what}: the wallets' accounts under Token-2022"
        );
        assert_eq!(
            declared(&under_2022),
            counted(&under_2022),
            "{what}: under Token-2022"
        );
        // The coin under Token-2022: with no extension 2,031 units for its
        // transfer where SPL Token's is 105; with three a transfer does
        // not look for, 2,545, 54 for each of the twelve entries the
        // program looks past, and a unit for the 318 bytes handed over.
        let coin = dad_venue::Side {
            mint: MINT,
            token_program: TOKEN_2022_PROGRAM,
            native: false,
        };
        for (mint, units) in [
            (plain_mint(), 2_031),
            (mint_with(&three_others()), 2_545 + 54 * 12 + 1),
        ] {
            let chain = chain.clone().with(MINT, TOKEN_2022_PROGRAM, &mint, 1);
            assert_eq!(transfer_units(&chain, &coin), units, "{what}: the coin");
            assert_eq!(declared(&chain), counted(&chain), "{what}: the coin");
        }
        // A mayhem coin: on a curve quoted in a token one transfer of the
        // quote and 2,700 units less; quoted in SOL, as one that is not.
        let mayhem = there(curve_of(
            &CurveBytes {
                mayhem: true,
                ..CurveBytes { ..curve }
            },
            MINT,
            full,
        ));
        assert_eq!(declared(&mayhem), counted(&mayhem), "{what}: mayhem");
        if !native {
            // The quote under Token-2022: each transfer of it, and the
            // program's look through it.
            let quote = dad_venue::Side {
                mint: quote_token,
                token_program: TOKEN_2022_PROGRAM,
                native: false,
            };
            for (mint, units, look) in [
                (plain_mint(), Some(2_031), 0),
                (
                    mint_with(&three_others()),
                    Some(2_545 + 54 * 12 + 1),
                    23 * 3,
                ),
                // Two bytes after the last: the look stops on them.
                (
                    [mint_with(&three_others()), vec![0, 0]].concat(),
                    None,
                    23 * 3 + 3,
                ),
                (mint_with(&[fee_capped_at_nothing(0)]), None, 23 + 116),
                (mint_with(&[fee_capped_at_nothing(100)]), None, 23 + 968),
            ] {
                let chain = chain
                    .clone()
                    .with(quote_token, TOKEN_2022_PROGRAM, &mint, 1);
                if let Some(units) = units {
                    assert_eq!(transfer_units(&chain, &quote), units, "{what}: the quote");
                }
                assert_eq!(look_units(&mint), look, "{what}: the quote");
                assert_eq!(declared(&chain), counted(&chain), "{what}: the quote");
                let mayhem = mayhem
                    .clone()
                    .with(quote_token, TOKEN_2022_PROGRAM, &mint, 1);
                assert_eq!(declared(&mayhem), counted(&mayhem), "{what}: mayhem");
            }
        }
        // The curve's rent, the trader paying: a lamport short, the
        // program moves what it lacks; an account of 141 bytes holding
        // the rent of today's, it extends it; both.
        let rent = |len: u64| (128 + len) * 5_080;
        let owed = full - rent(206);
        let short_one = there(curve_of(&curve, MINT, full - 1));
        assert_eq!(wide(declared(&short_one)), moved(as_it_is, 1_975), "{what}");
        let at = program::bonding_curve(&MINT).unwrap();
        let cut = |lamports: u64| {
            chain
                .clone()
                .with(at, PROGRAM, &curve.bytes()[..141], lamports)
        };
        assert_eq!(
            wide(declared(&cut(owed + rent(206)))),
            moved(as_it_is, 10),
            "{what}"
        );
        assert_eq!(
            wide(declared(&cut(owed + rent(141)))),
            moved(as_it_is, 1_985),
            "{what}"
        );
        // The end of the curve: a buy that may take its last token.
        let pool = open(&chain, MINT);
        let input = pool.pair().quote.mint;
        let real = SOL_CURVE[2];
        let end = if cashback { 5_654 } else { 17_968 };
        let cost = (u128::from(SOL_CURVE[1]) * u128::from(real))
            .div_ceil(u128::from(SOL_CURVE[0] - real)) as u64;
        for (amount_in, amount_out, mode, more) in [
            (u64::MAX, real, Mode::ExactOut, end),
            (u64::MAX, real - 1, Mode::ExactOut, 0),
            (cost, 1, Mode::ExactIn, end),
            (cost - 1, 1, Mode::ExactIn, 0),
        ] {
            let req = LegReq {
                mode,
                ..request(&pool, input, amount_in, amount_out)
            };
            let units = pool.leg(&req, &chain, &CLOCK).unwrap().compute_units;
            assert_eq!(
                units,
                trade_units(&chain, &pool, &req) + more,
                "{what}: {amount_in} for {amount_out}"
            );
        }
        // And of a mayhem coin, which stops at the curve's last token.
        if !cashback {
            let mayhem = there(curve_of(
                &CurveBytes {
                    mayhem: true,
                    ..CurveBytes { ..curve }
                },
                MINT,
                full,
            ));
            let pool = open(&mayhem, MINT);
            let req = LegReq {
                mode: Mode::ExactOut,
                ..request(&pool, input, u64::MAX, real)
            };
            assert_eq!(
                pool.leg(&req, &mayhem, &CLOCK).unwrap().compute_units,
                trade_units(&mayhem, &pool, &req) + 5_654,
                "{what}: mayhem"
            );
        }
    }
}

/// **A curve worked out answers as it reads, and reads nothing**
/// ([`check::worked_out_of`]), and so does the curve a quote leaves: the
/// recorded curve, one whose buys go past its last token with its token
/// account held and not, and one quoted in a mint of Token-2022 that can
/// be taxed or paused.
#[test]
fn a_curve_worked_out_answers_as_it_reads_and_reads_nothing() {
    const QUOTED: Address = key(77);
    let amounts = [1, 1_000_000, 2_533_576_603, 5_734_240_575_806, u64::MAX];
    let curve = CurveBytes::sol([
        285_634_240_575_806,
        112_696_573_319,
        5_734_240_575_806,
        82_696_573_319,
    ]);
    let (last, at) = chain_with(&curve, 82_698_066_839);
    let vault = pda::ata(&at, &TOKEN_PROGRAM, &MINT).unwrap();
    let funded = last.clone().with(
        vault,
        TOKEN_PROGRAM,
        &token_account(MINT, at, 212_634_240_575_806),
        1,
    );
    let (many, _) = chain_with(&CurveBytes::sol(SOL_CURVE), 82_698_066_839);
    let token = CurveBytes {
        quote_mint: QUOTED,
        ..CurveBytes::sol(SOL_CURVE)
    };
    let (token, _) = chain_with(&token, 82_698_066_839);
    let quoted_in = |mint: Vec<u8>| token.clone().with(QUOTED, TOKEN_2022_PROGRAM, &mint, 1);
    let extended = |kind: u16, value: &[u8]| {
        let mut d = plain_mint();
        d.resize(165, 0);
        d.push(1);
        d.extend_from_slice(&kind.to_le_bytes());
        d.extend_from_slice(&(value.len() as u16).to_le_bytes());
        d.extend_from_slice(value);
        d
    };
    let mut paused = [0u8; 33];
    let pausable = extended(26, &paused);
    paused[32] = 1;
    let mut taxed = [0u8; 108];
    taxed[106..].copy_from_slice(&100u16.to_le_bytes());
    let chains = [
        last,
        funded.clone(),
        funded.without(&GLOBAL),
        many,
        token.clone().with(QUOTED, TOKEN_PROGRAM, &plain_mint(), 1),
        quoted_in(pausable),
        quoted_in(extended(26, &paused)),
        quoted_in(extended(1, &taxed)),
        quoted_in(extended(1, &[0; 108])),
    ];
    let recorded = real_chain(REAL_CURVE);
    let chains = chains
        .iter()
        .map(|chain| (chain, MINT))
        .chain([(&recorded, REAL_MINT_KEY)]);
    let mut priced = Vec::new();
    for (n, (chain, mint)) in chains.enumerate() {
        let opens = |accounts: &dyn Accounts| {
            let at = MODULE.derive(&mint).pop()?;
            MODULE.open(&at, accounts).ok()
        };
        let held = check::worked_out_of(&opens, &amounts, chain, &CLOCK)
            .unwrap_or_else(|why| panic!("{n}: {why}"));
        priced.push(held.priced > 0);
    }
    assert!(priced.iter().filter(|p| **p).count() >= 6, "{priced:?}");
}

// --- the creation-slot tax --------------------------------------------------------

/// The configs, with the creation-slot tax of `Global` at `bps`.
fn configs_taxed(bps: u64) -> Chain {
    let mut global = GLOBAL_BYTES.to_vec();
    global[1_096..1_104].copy_from_slice(&bps.to_le_bytes());
    configs().with(GLOBAL, PROGRAM, &global, 1)
}

/// The curve of [`MINT`] in a 206-byte account, created at `created` with
/// `exempt` its exempt creator, on configs with the tax at `bps`.
fn created_at(created: u64, exempt: Address, bps: u64) -> Chain {
    let mut bytes = CurveBytes::sol(SOL_CURVE).bytes();
    bytes.resize(206, 0);
    bytes[166..174].copy_from_slice(&created.to_le_bytes());
    bytes[174..206].copy_from_slice(exempt.as_ref());
    let at = program::bonding_curve(&MINT).unwrap();
    configs_taxed(bps)
        .with(at, PROGRAM, &bytes, 100_000_000_000 + (128 + 206) * 5_080)
        .with(MINT, TOKEN_PROGRAM, &plain_mint(), 1)
}

/// What a buy of 1 SOL, a pinned buy of a million tokens and a sale of
/// a million tokens are quoted, and their fees, at `slot`: for no wallet
/// (`Pool::quote`), and for `trader` (`Curve::quote_for`).
fn three_trades(chain: &Chain, slot: u64, trader: Option<Address>) -> Vec<(u64, u64)> {
    let at = MODULE.derive(&MINT).pop().unwrap();
    let curve = dad_venue_pumpfun::open_curve(&at, chain).unwrap();
    let clock = Clock { slot, ..CLOCK };
    [
        (WRAPPED_SOL_MINT, 1_000_000_000, Mode::ExactIn),
        (WRAPPED_SOL_MINT, 1_000_000_000_000, Mode::ExactOut),
        (MINT, 1_000_000_000_000, Mode::ExactIn),
    ]
    .into_iter()
    .map(|(input, amount, mode)| {
        let q = Query {
            clock: &clock,
            ..query(chain, input, amount, mode)
        };
        let quoted = match trader {
            None => curve.quote(&q),
            Some(trader) => curve.quote_for(&q, &trader),
        }
        .unwrap();
        (quoted.amount, quoted.fee_amount)
    })
    .collect()
}

/// The three trades priced on the curve at the fee program's row with
/// `protocol` basis points to the protocol.
fn priced_at(protocol: u64) -> Vec<(u64, u64)> {
    let fees = Fees {
        lp: 0,
        protocol,
        creator: 30,
    };
    let reserves = Reserves {
        virtual_token: SOL_CURVE[0],
        virtual_quote: SOL_CURVE[1],
        real_token: SOL_CURVE[2],
        real_quote: SOL_CURVE[3],
        complete: false,
    };
    [
        Trade::BuyExactIn(1_000_000_000),
        Trade::BuyExactOut(1_000_000_000_000),
        Trade::Sell(1_000_000_000_000),
    ]
    .into_iter()
    .map(|trade| {
        let p = price::price(&reserves, fees, trade, &NothingAfter).unwrap();
        (p.amount, p.fee)
    })
    .collect()
}

/// **A trade in the coin's creation slot is quoted with the tax, but the
/// exempt creator's.** The tax is added to the protocol's rate at the
/// creation slot and before, a quote of no wallet carries it, and so
/// does one for a wallet that is not the exempt creator; the exempt
/// creator is quoted at the row, and from the next slot on every trade
/// is. With the tax at zero nothing moves.
#[test]
fn a_trade_in_the_creation_slot_is_quoted_with_the_tax_but_the_exempt_creators() {
    let (created, creator) = (CLOCK.slot, key(70));
    let row = priced_at(95);
    let taxed = priced_at(95 + 250);
    assert_ne!(row, taxed);
    let chain = created_at(created, creator, 250);
    for slot in [created - 1, created] {
        assert_eq!(three_trades(&chain, slot, None), taxed, "{slot}");
        assert_eq!(three_trades(&chain, slot, Some(TRADER)), taxed, "{slot}");
        assert_eq!(three_trades(&chain, slot, Some(creator)), row, "{slot}");
    }
    for slot in [created + 1, created + 1_000] {
        for trader in [None, Some(TRADER), Some(creator)] {
            assert_eq!(three_trades(&chain, slot, trader), row, "{slot}");
        }
    }
    // No tax: every wallet at every slot is quoted at the row.
    let untaxed = created_at(created, creator, 0);
    for slot in [created, created + 1] {
        for trader in [None, Some(TRADER), Some(creator)] {
            assert_eq!(three_trades(&untaxed, slot, trader), row);
        }
    }
    // A curve of the length before the tax reads as created at slot 0,
    // which no trade is at: it is never taxed.
    let mut old = CurveBytes::sol(SOL_CURVE).bytes();
    old.truncate(166);
    let at = program::bonding_curve(&MINT).unwrap();
    let chain = configs_taxed(250)
        .with(at, PROGRAM, &old, 100_000_000_000 + (128 + 206) * 5_080)
        .with(MINT, TOKEN_PROGRAM, &plain_mint(), 1);
    for slot in [1, created] {
        assert_eq!(three_trades(&chain, slot, None), row, "{slot}");
    }
}

/// **The spot answer carries the rates of a quote at the same slot**: the
/// tax in the creation slot, and none after it.
#[test]
fn the_spot_answer_carries_the_tax_where_a_quote_does() {
    let created = CLOCK.slot;
    let chain = created_at(created, key(70), 250);
    let pool = open(&chain, MINT);
    let spot = |slot: u64| {
        let clock = Clock { slot, ..CLOCK };
        pool.at_spot(&Query {
            clock: &clock,
            ..query(&chain, WRAPPED_SOL_MINT, 1_000_000_000, Mode::ExactIn)
        })
        .unwrap()
    };
    let (inside, after) = (spot(created), spot(created + 1));
    assert!(inside < after, "{inside} {after}");
    let untaxed = created_at(created, key(70), 0);
    let pool = open(&untaxed, MINT);
    let clock = Clock {
        slot: created,
        ..CLOCK
    };
    let at_the_row = pool
        .at_spot(&Query {
            clock: &clock,
            ..query(&untaxed, WRAPPED_SOL_MINT, 1_000_000_000, Mode::ExactIn)
        })
        .unwrap();
    assert_eq!(after, at_the_row);
}

/// **A quote reads the `Global` for the tax only where its trade may pay
/// it**: past the creation slot a caller that does not hold the `Global`
/// is quoted all the same, and in it the quote names the account.
#[test]
fn the_global_is_read_for_the_tax_only_in_the_creation_slot() {
    let created = CLOCK.slot;
    let chain = created_at(created, key(70), 250).without(&GLOBAL);
    let pool = open(&chain, MINT);
    let quote = |slot: u64| {
        let clock = Clock { slot, ..CLOCK };
        pool.quote(&Query {
            clock: &clock,
            ..query(&chain, WRAPPED_SOL_MINT, 1_000_000_000, Mode::ExactIn)
        })
        .map(|q| q.amount)
    };
    assert_eq!(quote(created + 1), Ok(priced_at(95)[0].0));
    assert_eq!(quote(created), Err(Refusal::NotHeld(GLOBAL)));
}

/// **A leg declares what the tax makes its trade burn while its rate is
/// above zero**: 205 units more in the coin's creation slot and before,
/// for any trader, the exempt creator too; 175 more from the next slot on;
/// nothing more with no tax. Today's trades with the rate at 100 burn the
/// 175 at every slot (conformance, 05-12): a leg that declared nothing
/// there declared less than its trade burnt.
#[test]
fn a_leg_in_the_creation_slot_declares_what_the_tax_burns() {
    let (created, creator) = (CLOCK.slot, key(70));
    let declared = |tax: u64, slot: u64, trader: Address| {
        let chain = created_at(created, creator, tax);
        let pool = open(&chain, MINT);
        let req = LegReq {
            trader,
            recipient: trader,
            payer: trader,
            ..request(&pool, WRAPPED_SOL_MINT, 1_000_000_000, 1)
        };
        let clock = Clock { slot, ..CLOCK };
        pool.leg(&req, &chain, &clock).unwrap().compute_units
    };
    let untaxed = declared(0, created + 1, TRADER);
    assert_eq!(declared(0, created, TRADER), untaxed);
    let creators = declared(0, created + 1, creator);
    assert_eq!(declared(0, created, creator), creators);
    for tax in [100, 250] {
        assert_eq!(declared(tax, created + 1, TRADER), untaxed + 175, "{tax}");
        assert_eq!(declared(tax, created + 1_000, TRADER), untaxed + 175);
        assert_eq!(declared(tax, created, TRADER), untaxed + 205, "{tax}");
        assert_eq!(declared(tax, created - 1, TRADER), untaxed + 205);
        assert_eq!(declared(tax, created, creator), creators + 205, "{tax}");
        assert_eq!(declared(tax, created + 1, creator), creators + 175);
    }
}
