//! The module, from the outside: a registry's view of it, and pools
//! written by hand, account by account, so that each test has the state
//! it asks about.
//!
//! What a swap pays is held to the venue's two programs in the
//! conformance bench, on pools recorded from the chain. The questions
//! here are the module's own: what it opens and what it refuses, in which
//! order, which accounts it reads, which instruction it builds for whom,
//! and that a quote derives nothing.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::pda;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, Inverse, Kind, LegReq,
    Mode, Pool, Query, Refusal, Registry, Role, Venue, VenueId, Walk,
};
use dad_venue_meteora_damm_v1::accounts::{Curve, Fees, PoolState};
use dad_venue_meteora_damm_v1::price::{self, Share};
use dad_venue_meteora_damm_v1::program::{self, PROGRAM, VAULT_PROGRAM};
use dad_venue_meteora_damm_v1::{trade, written_minimum, DammV1Pool, MODULE};

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);

const POOL: Address = key(1);
const MINT_A: Address = key(10);
const MINT_B: Address = key(11);
const VAULT_A: Address = key(20);
const VAULT_B: Address = key(21);
const TOKEN_VAULT_A: Address = key(22);
const TOKEN_VAULT_B: Address = key(23);
const LP_MINT_A: Address = key(24);
const LP_MINT_B: Address = key(25);
const POOL_LP_A: Address = key(26);
const POOL_LP_B: Address = key(27);
const FEE_A: Address = key(28);
const FEE_B: Address = key(29);
const STAKE: Address = key(30);

/// The clock every test asks at, unless it says otherwise.
const CLOCK: Clock = Clock {
    slot: 470_000_000,
    unix_timestamp: 1_794_900_000,
    epoch: 1_089,
};

/// What a caller holds: accounts, and the addresses it was asked for.
#[derive(Default, Clone)]
struct Chain {
    held: HashMap<Address, Account>,
    asked: RefCell<Vec<Address>>,
}

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        self.asked.borrow_mut().push(*key);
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

    /// The same account with `bytes` written at `at`.
    fn patched(mut self, key: &Address, at: usize, bytes: &[u8]) -> Chain {
        let account = self.held.get_mut(key).unwrap();
        let mut data = account.data.to_vec();
        data[at..at + bytes.len()].copy_from_slice(bytes);
        account.data = Arc::from(data);
        self
    }

    fn owned_by(mut self, key: &Address, owner: Address) -> Chain {
        self.held.get_mut(key).unwrap().owner = owner;
        self
    }

    fn asked(&self) -> Vec<Address> {
        std::mem::take(&mut *self.asked.borrow_mut())
    }
}

// The programs' layouts, spelled here and not taken from the code under
// test.
const POOL_DISCRIMINATOR: [u8; 8] = [241, 154, 109, 4, 17, 177, 109, 188];
const VAULT_DISCRIMINATOR: [u8; 8] = [211, 8, 232, 43, 2, 152, 117, 119];
const AT_ENABLED: usize = 233;
const AT_FEES: usize = 330;
const AT_ACTIVATION_POINT: usize = 403;
const AT_ACTIVATION_TYPE: usize = 475;
const AT_CURVE: usize = 874;
const AT_DEPEG_TYPE: usize = 916;
const AT_CACHE: usize = 908;
const AT_VAULT_ENABLED: usize = 8;
const AT_VAULT_COUNTED: usize = 1_075;
const AT_LAST_REPORT: usize = 1_211;

fn put(d: &mut [u8], at: usize, bytes: &[u8]) {
    d[at..at + bytes.len()].copy_from_slice(bytes);
}

/// A constant-product pool: 0.25% of every input, a fifth of it the
/// protocol's.
fn pool_account() -> Vec<u8> {
    let mut d = vec![0u8; 944];
    put(&mut d, 0, &POOL_DISCRIMINATOR);
    for (at, k) in [
        (8, key(2)),
        (40, MINT_A),
        (72, MINT_B),
        (104, VAULT_A),
        (136, VAULT_B),
        (168, POOL_LP_A),
        (200, POOL_LP_B),
        (234, FEE_A),
        (266, FEE_B),
        (363, STAKE),
    ] {
        put(&mut d, at, k.as_ref());
    }
    d[AT_ENABLED] = 1;
    for (n, word) in [250u64, 100_000, 20_000, 100_000].into_iter().enumerate() {
        put(&mut d, AT_FEES + 8 * n, &word.to_le_bytes());
    }
    d[362] = 1;
    d
}

/// A vault of `mint` that holds `total`, counts `supply` shares, and
/// reported long ago.
fn vault_account(
    mint: Address,
    token_vault: Address,
    lp_mint: Address,
    total: u64,
    supply: u64,
) -> Vec<u8> {
    let mut d = vec![0u8; 1_232];
    put(&mut d, 0, &VAULT_DISCRIMINATOR);
    d[AT_VAULT_ENABLED] = 1;
    put(&mut d, 11, &total.to_le_bytes());
    put(&mut d, 19, token_vault.as_ref());
    put(&mut d, 83, mint.as_ref());
    put(&mut d, 115, lp_mint.as_ref());
    d[AT_VAULT_COUNTED] = 1;
    put(&mut d, AT_VAULT_COUNTED + 1, &supply.to_le_bytes());
    put(&mut d, 1_203, &1_000u64.to_le_bytes());
    put(&mut d, AT_LAST_REPORT, &1_700_000_000u64.to_le_bytes());
    put(&mut d, 1_219, &46_296_296u64.to_le_bytes());
    d
}

fn token_account(mint: Address, owner: Address, amount: u64) -> Vec<u8> {
    let mut d = vec![0u8; 165];
    put(&mut d, 0, mint.as_ref());
    put(&mut d, 32, owner.as_ref());
    put(&mut d, 64, &amount.to_le_bytes());
    d[108] = 1;
    d
}

fn mint_account(supply: u64) -> Vec<u8> {
    let mut d = vec![0u8; 82];
    put(&mut d, 36, &supply.to_le_bytes());
    d[44] = 6;
    d[45] = 1;
    d
}

/// A pool of 4,000,000,000 of token A's shares of a vault of 9·10¹² over
/// 8.7·10¹² shares, and 1,000,000,000 of token B's of a vault at par.
fn world() -> Chain {
    Chain::default()
        .with(POOL, PROGRAM, pool_account())
        .with(
            VAULT_A,
            VAULT_PROGRAM,
            vault_account(
                MINT_A,
                TOKEN_VAULT_A,
                LP_MINT_A,
                9_000_000_000_000,
                8_700_000_000_000,
            ),
        )
        .with(
            VAULT_B,
            VAULT_PROGRAM,
            vault_account(
                MINT_B,
                TOKEN_VAULT_B,
                LP_MINT_B,
                2_000_000_000_000,
                2_000_000_000_000,
            ),
        )
        .with(
            TOKEN_VAULT_A,
            TOKEN_PROGRAM,
            token_account(MINT_A, VAULT_A, 9_000_000_000_000),
        )
        .with(
            TOKEN_VAULT_B,
            TOKEN_PROGRAM,
            token_account(MINT_B, VAULT_B, 2_000_000_000_000),
        )
        .with(LP_MINT_A, TOKEN_PROGRAM, mint_account(8_699_000_000_000))
        .with(LP_MINT_B, TOKEN_PROGRAM, mint_account(2_000_000_000_000))
        .with(
            POOL_LP_A,
            TOKEN_PROGRAM,
            token_account(LP_MINT_A, key(40), 4_000_000_000),
        )
        .with(
            POOL_LP_B,
            TOKEN_PROGRAM,
            token_account(LP_MINT_B, key(40), 1_000_000_000),
        )
        .with(FEE_A, TOKEN_PROGRAM, token_account(MINT_A, key(41), 0))
        .with(FEE_B, TOKEN_PROGRAM, token_account(MINT_B, key(41), 0))
}

fn open(chain: &Chain) -> Arc<dyn Pool> {
    MODULE.open(&Candidate::account(POOL), chain).unwrap()
}

fn refused(chain: &Chain) -> Refusal {
    MODULE.open(&Candidate::account(POOL), chain).err().unwrap()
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

fn ask(chain: &Chain, input: Address, amount: u64) -> Result<dad_venue::Quoted, Refusal> {
    open(chain).quote(&query(chain, &CLOCK, input, amount, Mode::ExactIn))
}

fn request(input: Address, amount_in: u64, amount_out: u64) -> LegReq {
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        input,
        output: if input == MINT_A { MINT_B } else { MINT_A },
        amount_in,
        amount_out,
        slippage_bps: 50,
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    }
}

#[test]
fn what_the_module_says_of_its_venue() {
    let info = MODULE.info();
    assert_eq!(info.id, VenueId(6));
    assert_eq!(
        (info.name, info.label),
        ("MeteoraDammV1", "Meteora DAMM V1")
    );
    assert_eq!((info.kind, info.inverse), (Kind::Vaults, Inverse::Numeric));
    assert!(!info.pins_output.buy && !info.pins_output.sell);
    assert_eq!(info.also_loads.len(), 1);
    assert_eq!(info.also_loads[0].0, VAULT_PROGRAM);
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    let pool = world().held[&POOL].clone();
    assert_eq!(
        registry
            .roles(&pool.owner, &pool.data)
            .map(|(_, r)| r)
            .collect::<Vec<_>>(),
        [Role::Pool]
    );
    let vault = world().held[&VAULT_A].clone();
    assert_eq!(
        registry
            .roles(&vault.owner, &vault.data)
            .map(|(_, r)| r)
            .collect::<Vec<_>>(),
        [Role::Other]
    );
    MODULE.row().of(info).unwrap();
}

#[test]
fn a_pool_is_opened_only_from_what_reads_as_one() {
    assert!(open(&world()).pair().has(&MINT_A));
    assert_eq!(refused(&world().without(&POOL)), Refusal::NotHeld(POOL));
    assert!(matches!(
        refused(&world().owned_by(&POOL, key(99))),
        Refusal::Degenerate(_)
    ));
    assert!(matches!(
        refused(&world().patched(&POOL, 0, &[0])),
        Refusal::Degenerate(_)
    ));
    // Two sides that are one.
    let one = world().patched(&POOL, 72, MINT_A.as_ref());
    assert!(matches!(refused(&one), Refusal::Degenerate(_)));
    // An activation of a kind the program does not have.
    let odd = world().patched(&POOL, AT_ACTIVATION_TYPE, &[2]);
    assert!(matches!(refused(&odd), Refusal::Unsupported(_)));
    // Fees past the whole, or over nothing.
    for (at, word) in [(AT_FEES, 100_001u64), (AT_FEES + 8, 0), (AT_FEES + 24, 0)] {
        let bad = world().patched(&POOL, at, &word.to_le_bytes());
        assert!(matches!(refused(&bad), Refusal::Degenerate(_)), "{at}");
    }
    // Opening reads both vaults: one not held, one of another mint, one
    // of another program.
    assert_eq!(
        refused(&world().without(&VAULT_B)),
        Refusal::NotHeld(VAULT_B)
    );
    let other = world().patched(&VAULT_A, 83, MINT_B.as_ref());
    assert!(matches!(refused(&other), Refusal::Degenerate(_)));
    let foreign = world().owned_by(&VAULT_A, PROGRAM);
    assert!(matches!(refused(&foreign), Refusal::Degenerate(_)));
    // Found from a mint, it must be one of the pool's.
    let chain = world();
    assert!(MODULE
        .open(&Candidate::of_mint(POOL, MINT_B), &chain)
        .is_ok());
    assert!(matches!(
        MODULE.open(&Candidate::of_mint(POOL, key(9)), &chain),
        Err(Refusal::Degenerate(_))
    ));
}

/// **A quote is the module's arithmetic on what the caller holds**: the
/// shares of each vault at their worth, the fee, the curve.
#[test]
fn a_quote_is_the_swap_priced_on_the_shares_held() {
    let fees = Fees {
        trade_numerator: 250,
        trade_denominator: 100_000,
        protocol_numerator: 20_000,
        protocol_denominator: 100_000,
    };
    let a = Share {
        pool_lp: 4_000_000_000,
        unlocked: 9_000_000_000_000,
        supply: 8_700_000_000_000,
    };
    let b = Share {
        pool_lp: 1_000_000_000,
        unlocked: 2_000_000_000_000,
        supply: 2_000_000_000_000,
    };
    let chain = world();
    for (input, gives, receives, a_to_b) in [(MINT_A, a, b, true), (MINT_B, b, a, false)] {
        for amount in [1u64, 1_000, 1_000_000, 100_000_000] {
            let swap = price::exact_in(
                amount,
                &fees,
                &Curve::ConstantProduct,
                a_to_b,
                &gives,
                &receives,
            );
            let quoted = ask(&chain, input, amount);
            match swap {
                Some(swap) if swap.output > 0 => {
                    let quoted = quoted.unwrap();
                    assert_eq!(
                        (quoted.amount, quoted.fee_amount, quoted.fee_mint),
                        (swap.output, swap.trade_fee, input)
                    );
                }
                _ => assert_eq!(quoted, Err(Refusal::NoDepth), "{amount}"),
            }
        }
    }
    // The vault's own count of its shares, not its mint's supply: where
    // the vault keeps none, the mint's.
    let uncounted = world().patched(&VAULT_A, AT_VAULT_COUNTED, &[0]);
    let from_mint = Share {
        supply: 8_699_000_000_000,
        ..a
    };
    let swap = price::exact_in(
        1_000_000,
        &fees,
        &Curve::ConstantProduct,
        true,
        &from_mint,
        &b,
    )
    .unwrap();
    assert_eq!(
        ask(&uncounted, MINT_A, 1_000_000).unwrap().amount,
        swap.output
    );
    assert_ne!(
        ask(&world(), MINT_A, 1_000_000).unwrap().amount,
        swap.output
    );
}

/// **A quote is refused for what is wrong first**: zero before anything
/// else, then the mode, the mint, the pool's own state, then what it
/// reads.
#[test]
fn a_quote_is_refused_for_what_is_wrong_first() {
    let chain = world();
    let pool = open(&chain);
    let at = |chain: &Chain, clock: &Clock, input: Address, mode: Mode| {
        pool.quote(&query(chain, clock, input, 1_000_000, mode))
    };
    assert!(matches!(
        pool.quote(&query(&chain, &CLOCK, key(9), 0, Mode::ExactOut)),
        Err(Refusal::Degenerate(_))
    ));
    assert!(matches!(
        at(&chain, &CLOCK, MINT_A, Mode::ExactOut),
        Err(Refusal::Unsupported(_))
    ));
    assert!(!pool.quotes_exact_out(&MINT_A));
    assert_eq!(
        at(&chain, &CLOCK, key(9), Mode::ExactIn),
        Err(Refusal::NotThePool)
    );
    let disabled = open(&world().patched(&POOL, AT_ENABLED, &[0]));
    assert!(matches!(
        disabled.quote(&query(&chain, &CLOCK, MINT_A, 1, Mode::ExactIn)),
        Err(Refusal::Inactive(_))
    ));
    // Not open yet: by slot, then by second.
    let slot = world().patched(&POOL, AT_ACTIVATION_POINT, &(CLOCK.slot + 1).to_le_bytes());
    assert!(matches!(
        ask(&slot, MINT_A, 1_000),
        Err(Refusal::Inactive(_))
    ));
    let now = CLOCK.unix_timestamp as u64;
    let second = world().patched(&POOL, AT_ACTIVATION_TYPE, &[1]).patched(
        &POOL,
        AT_ACTIVATION_POINT,
        &(now + 1).to_le_bytes(),
    );
    assert!(matches!(
        ask(&second, MINT_A, 1_000),
        Err(Refusal::Inactive(_))
    ));
    let now_open = second.patched(&POOL, AT_ACTIVATION_POINT, &now.to_le_bytes());
    assert!(ask(&now_open, MINT_A, 1_000).is_ok());
    // A depeg pool whose cached price has expired.
    let depeg = world()
        .patched(&POOL, AT_CURVE, &[1])
        .patched(&POOL, 875, &100u64.to_le_bytes())
        .patched(&POOL, 883, &1u64.to_le_bytes())
        .patched(&POOL, 891, &1u64.to_le_bytes())
        .patched(&POOL, 900, &1_000_000u64.to_le_bytes())
        .patched(&POOL, AT_DEPEG_TYPE, &[3]);
    let cached = |at: u64| depeg.clone().patched(&POOL, AT_CACHE, &at.to_le_bytes());
    assert!(ask(&cached(now - 600), MINT_A, 1_000_000).is_ok());
    assert!(matches!(
        ask(&cached(now - 601), MINT_A, 1_000_000),
        Err(Refusal::Unsupported(_))
    ));
    // The input's vault disabled; the output's is read for nothing of it.
    let off = |v: &Address| world().patched(v, AT_VAULT_ENABLED, &[0]);
    assert!(matches!(
        ask(&off(&VAULT_A), MINT_A, 1_000_000),
        Err(Refusal::Inactive(_))
    ));
    assert!(ask(&off(&VAULT_B), MINT_A, 1_000_000).is_ok());
    // A clock before a vault's last report.
    let reported = world().patched(&VAULT_B, AT_LAST_REPORT, &(now + 1).to_le_bytes());
    assert!(matches!(
        ask(&reported, MINT_A, 1_000_000),
        Err(Refusal::Inactive(_))
    ));
    // A frozen token vault, either side; and the protocol's account.
    for frozen in [TOKEN_VAULT_A, TOKEN_VAULT_B, FEE_A] {
        let chain = world().patched(&frozen, 108, &[2]);
        assert!(
            matches!(ask(&chain, MINT_A, 1_000_000), Err(Refusal::Inactive(_))),
            "{frozen}"
        );
    }
    // What the output's token vault holds is the most a swap pays.
    let paid = ask(&world(), MINT_A, 1_000_000).unwrap().amount;
    let short = world().patched(&TOKEN_VAULT_B, 64, &(paid - 1).to_le_bytes());
    assert_eq!(ask(&short, MINT_A, 1_000_000), Err(Refusal::NoDepth));
    let enough = world().patched(&TOKEN_VAULT_B, 64, &paid.to_le_bytes());
    assert_eq!(ask(&enough, MINT_A, 1_000_000).unwrap().amount, paid);
    // An account it reads that is not held, by its address.
    for missing in [
        VAULT_A,
        VAULT_B,
        TOKEN_VAULT_A,
        TOKEN_VAULT_B,
        POOL_LP_A,
        POOL_LP_B,
        FEE_A,
    ] {
        let chain = world();
        let pool = open(&chain);
        let chain = chain.without(&missing);
        assert_eq!(
            pool.quote(&query(&chain, &CLOCK, MINT_A, 1_000_000, Mode::ExactIn)),
            Err(Refusal::NotHeld(missing))
        );
    }
}

/// **A quote reads what it lists and derives nothing**; a leg on a
/// constant product reads nothing and derives the wallets' two token
/// accounts.
#[test]
fn a_quote_reads_the_vaults_and_the_shares_and_derives_none() {
    use dad_token::pda::count::derived;
    let chain = world();
    let pool = open(&chain);
    chain.asked();
    let before = derived();
    for input in [MINT_A, MINT_B] {
        ask(&chain, input, 1_000_000).unwrap();
        chain.asked();
        pool.quote(&query(&chain, &CLOCK, input, 1_000_000, Mode::ExactIn))
            .unwrap();
        let (gives, receives, fee) = if input == MINT_A {
            (
                (VAULT_A, POOL_LP_A, TOKEN_VAULT_A),
                (VAULT_B, POOL_LP_B, TOKEN_VAULT_B),
                FEE_A,
            )
        } else {
            (
                (VAULT_B, POOL_LP_B, TOKEN_VAULT_B),
                (VAULT_A, POOL_LP_A, TOKEN_VAULT_A),
                FEE_B,
            )
        };
        assert_eq!(
            chain.asked(),
            [gives.0, gives.1, gives.2, receives.0, receives.1, receives.2, fee]
        );
        let reads = pool.reads(&input, Walk::WIDEST, &chain);
        assert_eq!(
            reads,
            [
                VAULT_A,
                VAULT_B,
                TOKEN_VAULT_A,
                TOKEN_VAULT_B,
                LP_MINT_A,
                LP_MINT_B,
                POOL_LP_A,
                POOL_LP_B,
                fee
            ]
        );
        assert!(chain.asked().is_empty(), "listing reads nothing");
    }
    assert_eq!(derived(), before, "a quote derives nothing");
    pool.reopen(&chain).unwrap().unwrap();
    assert_eq!(chain.asked(), [POOL, VAULT_A, VAULT_B], "opened again");
    for input in [MINT_A, MINT_B] {
        pool.leg(&request(input, 1_000_000, 1_000), &chain, &CLOCK)
            .unwrap();
        assert!(chain.asked().is_empty(), "a leg reads nothing");
    }
    assert_eq!(derived(), before + 4);
}

/// **The vaults, their token accounts and their share mints are shared**,
/// the pool's own share accounts and the protocol's are not; and another
/// pool's deposit into a vault, which moves all three, leaves what this
/// pool's quotes pay but for a unit's rounding: a router that reads them
/// as they are now, without opening the pool again, quotes it right.
///
/// Red (none shared, the trait's default): every vault read by value.
#[test]
fn the_vaults_and_their_shares_are_shared_and_another_pools_deposit_moves_no_quote() {
    let chain = world();
    let pool = open(&chain);
    for key in [
        VAULT_A,
        VAULT_B,
        TOKEN_VAULT_A,
        TOKEN_VAULT_B,
        LP_MINT_A,
        LP_MINT_B,
    ] {
        assert!(pool.shared(&key), "{key}");
    }
    for key in [POOL, MINT_A, MINT_B, POOL_LP_A, POOL_LP_B, FEE_A, FEE_B] {
        assert!(!pool.shared(&key), "{key}");
    }
    // Another pool deposits 5·10⁹ of token A into the vault: it holds that
    // much more and counts the shares the deposit is worth, rounded down.
    let (total, supply, deposit) = (9_000_000_000_000u64, 8_700_000_000_000u64, 5_000_000_000u64);
    let minted =
        u64::try_from(u128::from(deposit) * u128::from(supply) / u128::from(total)).unwrap();
    let moved = world()
        .with(
            VAULT_A,
            VAULT_PROGRAM,
            vault_account(
                MINT_A,
                TOKEN_VAULT_A,
                LP_MINT_A,
                total + deposit,
                supply + minted,
            ),
        )
        .with(
            TOKEN_VAULT_A,
            TOKEN_PROGRAM,
            token_account(MINT_A, VAULT_A, total + deposit),
        )
        .with(
            LP_MINT_A,
            TOKEN_PROGRAM,
            mint_account(8_699_000_000_000 + minted),
        );
    // The same deposit with no share counted: the pool's shares are worth
    // more, and its quotes move. What the quotes read is the vault.
    let unshared = moved.clone().with(
        VAULT_A,
        VAULT_PROGRAM,
        vault_account(MINT_A, TOKEN_VAULT_A, LP_MINT_A, total + deposit, supply),
    );
    for input in [MINT_A, MINT_B] {
        for amount in [1_000, 1_000_000, 1_000_000_000] {
            let q = |chain: &Chain| {
                pool.quote(&query(chain, &CLOCK, input, amount, Mode::ExactIn))
                    .unwrap()
                    .amount
            };
            let (was, now) = (q(&chain), q(&moved));
            assert!(was.abs_diff(now) <= 1, "{input} {amount}: {was} then {now}");
            if amount == 1_000_000_000 {
                assert_ne!(q(&unshared), was, "{input}: the vault read");
            }
        }
    }
}

/// **A leg, account by account**, for the trader and for another wallet:
/// the pool, the wallets' two token accounts, both sides in the pool's
/// order, the protocol's account of the input, the trader, the vault
/// program and the token program; the input, and the request's minimum
/// one atom higher ([`written_minimum`]).
#[test]
fn a_leg_names_both_sides_and_the_wallets() {
    let chain = world();
    let pool = open(&chain);
    for (input, output, fee) in [(MINT_A, MINT_B, FEE_A), (MINT_B, MINT_A, FEE_B)] {
        for recipient in [TRADER, OTHER_WALLET] {
            let req = LegReq {
                recipient,
                ..request(input, 1_000_000, 9_999)
            };
            let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
            let source = pda::ata(&TRADER, &TOKEN_PROGRAM, &input).unwrap();
            let destination = pda::ata(&recipient, &TOKEN_PROGRAM, &output).unwrap();
            let keys: Vec<Address> = leg.swap.accounts.iter().map(|m| m.pubkey).collect();
            assert_eq!(
                keys,
                [
                    POOL,
                    source,
                    destination,
                    VAULT_A,
                    VAULT_B,
                    TOKEN_VAULT_A,
                    TOKEN_VAULT_B,
                    LP_MINT_A,
                    LP_MINT_B,
                    POOL_LP_A,
                    POOL_LP_B,
                    fee,
                    TRADER,
                    VAULT_PROGRAM,
                    TOKEN_PROGRAM
                ]
            );
            assert_eq!((leg.source, leg.destination), (source, destination));
            assert_eq!(leg.swap.data[..8], program::instruction::SWAP);
            let word = |at: u16| {
                u64::from_le_bytes(
                    leg.swap.data[at as usize..at as usize + 8]
                        .try_into()
                        .unwrap(),
                )
            };
            assert_eq!(
                (word(trade::AMOUNT_IN_AT), word(trade::MIN_OUT_AT)),
                (1_000_000, req.min_out() + 1)
            );
            assert_eq!(leg.amount_in_at, Some(trade::AMOUNT_IN_AT));
            assert_eq!((leg.payer_rent, leg.before.len()), (0, 0));
            assert_eq!(leg.token_accounts.len(), 2);
            assert_eq!(leg.token_accounts[1].owner, recipient);
            assert_eq!(leg.compute_units, 86_000);
        }
    }
}

#[test]
fn a_leg_is_declined_for_what_is_wrong_first() {
    let chain = world();
    let pool = open(&chain);
    let odd = LegReq {
        output: key(9),
        ..request(MINT_A, 1_000, 1)
    };
    assert!(matches!(
        pool.leg(&odd, &chain, &CLOCK),
        Err(Decline::Layout(_))
    ));
    let pinned = LegReq {
        mode: Mode::ExactOut,
        ..request(MINT_A, 1_000, 1)
    };
    assert!(matches!(
        pool.leg(&pinned, &chain, &CLOCK),
        Err(Decline::ExactOutShape(_))
    ));
    let disabled = open(&world().patched(&POOL, AT_ENABLED, &[0]));
    assert!(matches!(
        disabled.leg(&request(MINT_A, 1_000, 1), &chain, &CLOCK),
        Err(Decline::Layout(_))
    ));
    // The request's own minimum, zero included.
    let all = LegReq {
        slippage_bps: 10_000,
        ..request(MINT_A, 1_000, 999)
    };
    let leg = pool.leg(&all, &chain, &CLOCK).unwrap();
    assert_eq!(leg.swap.data[16..24], 0u64.to_le_bytes());
}

/// **A leg on a stable curve declares its compute by the turns its swap
/// takes**: priced again on the accounts held, 80,000 and 7,500 a turn;
/// where it does not price, at the most turns there are.
#[test]
fn a_leg_on_a_stable_curve_declares_its_compute_by_its_turns() {
    let chain = world()
        .patched(&POOL, AT_CURVE, &[1])
        .patched(&POOL, 875, &100u64.to_le_bytes())
        .patched(&POOL, 883, &1u64.to_le_bytes())
        .patched(&POOL, 891, &1u64.to_le_bytes());
    let pool = open(&chain);
    let typed = DammV1Pool::at(POOL, None, &chain).unwrap();
    let swap = typed
        .swap(&query(&chain, &CLOCK, MINT_A, 1_000_000, Mode::ExactIn))
        .unwrap();
    assert!(swap.settled && swap.turns > 0);
    let leg = pool
        .leg(&request(MINT_A, 1_000_000, 1), &chain, &CLOCK)
        .unwrap();
    assert_eq!(leg.compute_units, 80_000 + 7_500 * u32::from(swap.turns));
    assert_eq!(typed.compute_units(swap.turns), leg.compute_units);
    let unheld = chain.clone().without(&VAULT_A);
    let leg = pool
        .leg(&request(MINT_A, 1_000_000, 1), &unheld, &CLOCK)
        .unwrap();
    assert_eq!(leg.compute_units, 80_000 + 7_500 * 512);
    // A constant product, whatever it reads.
    assert_eq!(
        open(&world())
            .leg(&request(MINT_A, 1, 1), &unheld, &CLOCK)
            .unwrap()
            .compute_units,
        86_000
    );
}

#[test]
fn the_descriptor_and_the_pool_are_one_story() {
    let chain = world();
    let pool = open(&chain);
    for input in [MINT_A, MINT_B] {
        let quoted = ask(&chain, input, 1_000_000).unwrap();
        let req = request(input, 1_000_000, quoted.amount);
        check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
    }
}

/// **What a pool's account says before it is opened**: both mints, token
/// A's first, and no vault, the pool holding shares of its vaults and no
/// token account of its own; stopped where it is disabled or its point
/// of opening is of a kind the program does not have, and trading where
/// it only opens later; found by a scan of either mint, and of no other
/// address it carries. Held to the pool opened (`check::bytes`).
#[test]
fn a_pools_bytes_say_its_pair_its_stop_and_where_it_is_found() {
    let chain = world();
    let pool = open(&chain);
    let data = |chain: &Chain| chain.held[&POOL].data.to_vec();
    let named = MODULE.names(Role::Pool, &data(&chain)).unwrap();
    assert_eq!(
        (named.mints, named.vaults),
        ([MINT_A, MINT_B], [None, None])
    );
    assert_eq!(MODULE.names(Role::Other, &data(&chain)), None);
    assert_eq!(MODULE.trading(Role::Pool, &data(&chain)), Some(true));
    check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
    let disabled = world().patched(&POOL, AT_ENABLED, &[0]);
    assert_eq!(MODULE.trading(Role::Pool, &data(&disabled)), Some(false));
    check::bytes(&MODULE, &*open(&disabled), &disabled, &CLOCK).unwrap();
    let unknown_kind = world().patched(&POOL, AT_ACTIVATION_TYPE, &[2]);
    assert_eq!(
        MODULE.trading(Role::Pool, &data(&unknown_kind)),
        Some(false)
    );
    let later = world().patched(&POOL, AT_ACTIVATION_TYPE, &[1]).patched(
        &POOL,
        AT_ACTIVATION_POINT,
        &u64::MAX.to_le_bytes(),
    );
    assert_eq!(MODULE.trading(Role::Pool, &data(&later)), Some(true));
    let found = |mint: &Address| {
        MODULE
            .scan(mint)
            .iter()
            .filter(|scan| scan.matches(&PROGRAM, &data(&chain)))
            .count()
    };
    assert_eq!((found(&MINT_A), found(&MINT_B), found(&VAULT_A)), (1, 1, 0));
}

/// **A pool opened again answers as one opened from nothing**, and both
/// answer the state written since.
#[test]
fn a_pool_opened_again_answers_as_one_opened_from_nothing() {
    let chain = world();
    let pool = open(&chain);
    for written in [
        world().patched(&POOL, AT_ENABLED, &[0]),
        world().patched(&POOL, AT_FEES, &1_000u64.to_le_bytes()),
        world().patched(&POOL, AT_ACTIVATION_TYPE, &[2]),
        world().without(&VAULT_A),
    ] {
        let again = pool.reopen(&written).unwrap();
        let fresh = MODULE.open(&Candidate::account(POOL), &written);
        match (again, fresh) {
            (Ok(again), Ok(fresh)) => assert_eq!(
                again.quote(&query(&chain, &CLOCK, MINT_A, 1_000_000, Mode::ExactIn)),
                fresh.quote(&query(&chain, &CLOCK, MINT_A, 1_000_000, Mode::ExactIn))
            ),
            (Err(a), Err(b)) => assert_eq!(a, b),
            _ => panic!("reopen and open disagree"),
        }
    }
}

/// **The pools a launch curve's migration makes of a coin**: one under
/// each of the six configs, quoted in wrapped SOL and in USDC, found
/// from the coin; for a mint that is one of the two quotes, the pools of
/// it quoted in the other.
#[test]
fn a_coins_migrated_pools_are_derived_from_it() {
    let derived = MODULE.derive(&MINT_A);
    assert_eq!(derived.len(), 12);
    for quote in program::DERIVED_QUOTES {
        for config in program::MIGRATION_CONFIGS {
            let pool = program::config_pool(&config, &MINT_A, &quote).unwrap();
            assert!(derived.contains(&Candidate::of_mint(pool, MINT_A)));
        }
    }
    let sol = MODULE.derive(&program::DERIVED_QUOTES[0]);
    assert_eq!(sol.len(), 6);
    let _ = PoolState::MIN_LEN;
    let _ = TOKEN_2022_PROGRAM;
}

/// Every power of ten, once, twice and five times, to the most a u64
/// holds: the amounts the contract's page is held on.
fn spot_ladder() -> Vec<u64> {
    (0..=19u32)
        .flat_map(|k| [1u64, 2, 5].map(|m| 10u64.checked_pow(k).and_then(|p| p.checked_mul(m))))
        .flatten()
        .collect()
}

/// **The spot answer is held to the contract's page** ([`check::spot`])
/// on the pools of these tests, a constant product and a stable curve,
/// each way, on the trader's own amounts: no quote pays more than its
/// answer and the bound the pool declares for it
/// (`Pool::small_trade_bound`), the answers are one rate rounded once,
/// twice an amount is worth twice as much, an amount is worth an atom at
/// least, and the pool's own quotes point to the rate.
#[test]
fn the_spot_answer_is_held_to_the_contracts_page() {
    let stable = world()
        .patched(&POOL, AT_CURVE, &[1])
        .patched(&POOL, 875, &100u64.to_le_bytes())
        .patched(&POOL, 883, &1u64.to_le_bytes())
        .patched(&POOL, 891, &1u64.to_le_bytes());
    let held = [world(), stable].map(|chain| {
        let pool = open(&chain);
        [MINT_A, MINT_B].map(|input| {
            let held = check::spot(&*pool, &input, &spot_ladder(), Walk::WIDEST, &chain, &CLOCK)
                .unwrap_or_else(|why| panic!("{input}: {why}"));
            (
                held.answered,
                held.quoted,
                held.refused,
                held.pointed,
                held.beaten,
            )
        })
    });
    assert_eq!(
        held,
        [
            [(58, 53, 0, 5, 0), (58, 55, 0, 5, 0)],
            [(58, 56, 0, 2, 0), (58, 56, 0, 2, 0)]
        ]
    );
}

/// **The pool says what it holds**: what its shares of each vault are worth,
/// not what the vaults hold; nothing where a vault is not held.
#[test]
fn the_pool_holds_what_its_shares_are_worth() {
    let chain = world();
    let pool = open(&chain);
    // 4·10⁹ shares of 8.7·10¹² over 9·10¹² atoms, and 10⁹ at par.
    let worth = 4_000_000_000_u128 * 9_000_000_000_000 / 8_700_000_000_000;
    let worth = u64::try_from(worth).unwrap();
    assert_eq!(pool.reserves(&chain, &CLOCK), Some([worth, 1_000_000_000]));
    assert_eq!(pool.reserves(&Chain::default(), &CLOCK), None);
}

/// **The program's fee rounds down**, and the pool declares what that
/// leaves a swap: 799 atoms, charged one where the fee's fraction is
/// 1.9975, are paid more than the answer at the fraction, and no more
/// than the answer with the fee as charged, `⌈798 · rate⌉`. The bound
/// is that over the answer, to the atom.
#[test]
fn the_fees_floor_leaves_a_swap_over_the_answer_by_the_bound_declared() {
    let chain = world();
    let quoted = ask(&chain, MINT_B, 799).unwrap().amount;
    let (a, b) = DammV1Pool::at(POOL, None, &chain)
        .unwrap()
        .tracked_reserves(&chain, &CLOCK)
        .unwrap();
    // 799 less its fraction of a fee, at the reserves' rate; and less the
    // atom it is charged.
    let at_the_fraction = (799 * 99_750 * u128::from(a)).div_ceil(100_000 * u128::from(b));
    let as_charged = (798 * u128::from(a)).div_ceil(u128::from(b));
    let pool = open(&chain);
    let asked = query(&chain, &CLOCK, MINT_B, 799, Mode::ExactIn);
    let answer = pool.at_spot(&asked).unwrap();
    let bound = pool.small_trade_bound(&asked);
    assert!(
        quoted > answer && quoted <= answer + bound,
        "{quoted} {answer} {bound}"
    );
    assert_eq!(u128::from(answer), at_the_fraction);
    assert_eq!(u128::from(answer + bound), as_charged);
}

/// **The minimum a leg writes**: zero as the request asks it, which the
/// program takes; any other one atom over the request's, as the program
/// holds it against what the reserve released, which is what the trader
/// receives or one atom more; and the most a u64 holds as it is, which
/// no swap pays.
#[test]
fn a_minimum_above_zero_is_written_one_atom_higher() {
    let chain = world();
    let pool = open(&chain);
    for (asked, written) in [(0, 0), (1, 2), (9_999, 10_000), (u64::MAX, u64::MAX)] {
        assert_eq!(written_minimum(asked), written, "{asked}");
        let req = LegReq {
            slippage_bps: 0,
            ..request(MINT_A, 1_000_000, asked)
        };
        assert_eq!(req.min_out(), asked);
        let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
        let at = usize::from(trade::MIN_OUT_AT);
        assert_eq!(leg.swap.data[at..at + 8], written.to_le_bytes(), "{asked}");
    }
}

/// **The row admits no minimum the swap program would write into a leg**:
/// it has no floor rule, so a step of the swap program over a leg's own
/// data that writes the route's running minimum where the leg keeps its
/// own is refused by the program's permission
/// (`dad_wire::config::min_out_permitted`), and the leg keeps its own
/// minimum, one atom over the request's.
#[test]
fn the_row_lets_the_swap_program_write_no_minimum_into_a_leg() {
    use dad_wire::config::min_out_permitted;
    use dad_wire::encode::SwapBuilder;
    use dad_wire::wire::{AcctMeta, Patch, SwapView};

    let chain = world();
    let pool = open(&chain);
    let row = MODULE.row().of(MODULE.info()).unwrap();
    assert!(row.active_rules().is_empty());
    for input in [MINT_A, MINT_B] {
        let req = request(input, 1_000_000, 9_999);
        let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
        let at = usize::from(trade::MIN_OUT_AT);
        assert_eq!(
            leg.swap.data[at..at + 8],
            written_minimum(req.min_out()).to_le_bytes()
        );
        let mut swap = SwapBuilder::new(1_000_000, 1);
        let meta = |ix| AcctMeta::new(ix, true, false);
        swap.venue_step(0, 2, 3, 9, &[meta(2), meta(3)], &leg.swap.data)
            .patch(Patch::hop_min_out(trade::MIN_OUT_AT, 0).expect_from(&leg.swap.data));
        let wire = swap.encode_unchecked();
        let view = SwapView::parse(&wire, 64).unwrap();
        let step = view.step(0).unwrap();
        assert!(!min_out_permitted(
            row.active_rules().iter().copied(),
            &step
        ));
    }
}

/// **A pool worked out answers as it reads, and reads nothing**
/// ([`check::worked_out`]): on either curve, with a vault disabled, one
/// that does not count its shares, a protocol's account frozen, and a
/// vault not counted whose shares' mint is the pool's other one: its
/// supply is a supply of the pair, and the answers follow it.
#[test]
fn a_pool_worked_out_answers_as_it_reads_and_reads_nothing() {
    let amounts = [1, 1_000_000, 700_000_000, u64::MAX];
    let uncounted = || world().patched(&VAULT_B, AT_VAULT_COUNTED, &[0; 9]);
    let chains = [
        world(),
        world()
            .patched(&POOL, AT_CURVE, &[1])
            .patched(&POOL, 875, &100u64.to_le_bytes())
            .patched(&POOL, 883, &1u64.to_le_bytes())
            .patched(&POOL, 891, &1u64.to_le_bytes()),
        world().patched(&VAULT_A, AT_VAULT_ENABLED, &[0]),
        uncounted(),
        world().patched(&FEE_B, 108, &[2]),
        world().patched(&TOKEN_VAULT_A, 108, &[2]),
        // Token A is the mint of the shares of token B's vault.
        uncounted()
            .patched(&VAULT_B, 115, MINT_A.as_ref())
            .with(MINT_A, TOKEN_PROGRAM, mint_account(2_000_000_000_000))
            .with(
                POOL_LP_B,
                TOKEN_PROGRAM,
                token_account(MINT_A, key(40), 1_000_000_000),
            ),
    ];
    for (n, chain) in chains.iter().enumerate() {
        let pool = open(chain);
        let held = check::worked_out(&*pool, &amounts, chain, &CLOCK)
            .unwrap_or_else(|why| panic!("{n}: {why}"));
        assert!(held.priced > 0 || n == 5, "{n}: {held:?}");
    }
}
