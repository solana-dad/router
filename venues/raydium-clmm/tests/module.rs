//! The module, from the outside: a registry's view of it, a pool of mainnet
//! opened from its recorded accounts (`data/README.md`), and pools written
//! by hand where a test needs a state the recorded one does not have.
//!
//! What a turn of the swap loop pays is `price`'s, tested there. Here the
//! questions are the module's own: which accounts it reads and refuses
//! without, which arrays it walks and names, which instruction it builds
//! for whom.

use std::collections::HashMap;
use std::sync::Arc;

use dad_num::cl::{swap_step_exact_in, swap_step_exact_out, MAX_TICK, MIN_SQRT_PRICE, MIN_TICK};
use dad_token::address::{SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::{compute, pda};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, Image, Inverse, Kind,
    LegReq, Mode, PinsOutput, Pool, Query, Refusal, Registry, Role, SignerBound, Venue, VenueId,
    Walk,
};
use dad_venue_raydium_clmm::accounts::{PoolState, TickArray};
use dad_venue_raydium_clmm::program::{self, account, instruction, MEMO_PROGRAM, PROGRAM};
use dad_venue_raydium_clmm::tick::sqrt_price_at_tick;
use dad_venue_raydium_clmm::{ARRAYS_MOST, MODULE};

const POOL: &[u8] = include_bytes!("data/pool.bin");
const AMM_CONFIG: &[u8] = include_bytes!("data/amm-config.bin");
const EXTENSION: &[u8] = include_bytes!("data/bitmap-extension.bin");
const MINT_0: &[u8] = include_bytes!("data/mint-0.bin");
const MINT_1: &[u8] = include_bytes!("data/mint-1.bin");
const ROW_ON_CHAIN: &[u8; 96] = include_bytes!("data/swap-row.bin");

const POOL_KEY: Address = Address::from_str_const("3ucNos4NbumPLZNWztqGHNFFgkHeRMBQAVemeeomsUxv");
const CONFIG_KEY: Address = Address::from_str_const("3h2e43PunVA5K34vwKCLHWhZF4aZpyaC9RmxvshGAQpL");
const EXTENSION_KEY: Address =
    Address::from_str_const("4NFvUKqknMpoe6CWTzK758B8ojVLzURL5pC6MtiaJ8TQ");
const USDC_MINT: Address = Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");

/// The five tick arrays around the pool's price, from the highest: their
/// first tick, where the chain holds them, and their bytes.
const ARRAYS: [(i32, &str, &[u8]); 5] = [
    (
        -25_140,
        "5UGyour8ZxNgNA2JCGcH7L8hbhASnqqSDZ1oWQy6LncA",
        include_bytes!("data/tick-array_-25140.bin"),
    ),
    (
        -25_200,
        "GsMHDaqRmofaSy41RJ8yhW2QUdFc4LJA2DYNBASfkjJd",
        include_bytes!("data/tick-array_-25200.bin"),
    ),
    (
        -25_260,
        "4QRViyU7AGqHmSQr3fAcSKQKu9gGiWJbunrW4xd5SoLt",
        include_bytes!("data/tick-array_-25260.bin"),
    ),
    (
        -25_320,
        "GjBttmasvmeF7rdRQDjgLSYkxkSGmUYgD7hrtQrCrKKz",
        include_bytes!("data/tick-array_-25320.bin"),
    ),
    (
        -25_380,
        "Dx7u93Y7Zo5hGSa9fXCTMWSwAi9PiBi2hkSgq9Le3x2A",
        include_bytes!("data/tick-array_-25380.bin"),
    ),
];

fn array_key(start_tick: i32) -> Address {
    ARRAYS
        .iter()
        .find(|(start, _, _)| *start == start_tick)
        .map(|(_, key, _)| key.parse().unwrap())
        .unwrap()
}

/// The clock of the slot the accounts were recorded at.
const CLOCK: Clock = Clock {
    slot: 469_034_178,
    unix_timestamp: 1_794_600_000,
    epoch: 1_085,
};

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);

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
    fn with(mut self, key: Address, owner: Address, data: &[u8]) -> Chain {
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
}

/// The recorded pool with everything recorded of it.
fn real_chain() -> Chain {
    let mut chain = Chain::default()
        .with(POOL_KEY, PROGRAM, POOL)
        .with(CONFIG_KEY, PROGRAM, AMM_CONFIG)
        .with(EXTENSION_KEY, PROGRAM, EXTENSION)
        .with(WRAPPED_SOL_MINT, TOKEN_PROGRAM, MINT_0)
        .with(USDC_MINT, TOKEN_PROGRAM, MINT_1);
    for (_, at, bytes) in ARRAYS {
        chain = chain.with(at.parse().unwrap(), PROGRAM, bytes);
    }
    chain
}

fn open(chain: &Chain, pool: Address) -> Arc<dyn Pool> {
    MODULE
        .open(&Candidate::account(pool), chain)
        .unwrap_or_else(|r| panic!("{r}"))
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
    assert_eq!(MODULE.info().id, VenueId(4));
    for spelling in [
        "RaydiumClmm",
        "Raydium CLMM",
        "raydium-cl",
        "CLMM",
        "raydiumclmm",
    ] {
        assert!(registry.by_name(spelling).is_some(), "{spelling}");
    }
    assert!(registry.by_program(&PROGRAM).is_some());
    // The accounts a feed sends: a pool, its config, its arrays and its
    // bitmap extension, each for what it is.
    let role = |owner: &Address, data: &[u8]| registry.roles(owner, data).next().map(|(_, r)| r);
    assert_eq!(role(&PROGRAM, POOL), Some(Role::Pool));
    assert_eq!(role(&PROGRAM, AMM_CONFIG), Some(Role::Config));
    assert_eq!(role(&PROGRAM, ARRAYS[0].2), Some(Role::Array));
    assert_eq!(role(&PROGRAM, EXTENSION), Some(Role::Array));
    // The same bytes under another program are not this venue's: other
    // programs of the family share the pool's discriminator.
    assert_eq!(role(&key(9), POOL), None);
    assert_eq!(role(&PROGRAM, MINT_0), None);
    // An array and the extension name their pool; a pool names none.
    assert_eq!(MODULE.pool_of(Role::Array, ARRAYS[0].2), Some(POOL_KEY));
    assert_eq!(MODULE.pool_of(Role::Array, EXTENSION), Some(POOL_KEY));
    assert_eq!(MODULE.pool_of(Role::Pool, POOL), None);
    assert_eq!(MODULE.pool_of(Role::Config, AMM_CONFIG), None);
    assert_eq!(MODULE.pool_of(Role::Other, ARRAYS[0].2), None);
    assert_eq!(MODULE.pool_of(Role::Array, &[1, 2, 3]), None);
}

/// **What the module says of its venue**, spelled out: a registry, a
/// search and an assembler read these and nothing else. The two images are
/// the lengths mainnet holds: the program's data account, and the memo
/// program `swap_v2` names, an account of the older loader.
#[test]
fn the_descriptor_says_what_the_venue_is() {
    let info = MODULE.info();
    assert_eq!(
        (info.id, info.name, info.label),
        (VenueId(4), "RaydiumClmm", "Raydium CLMM")
    );
    assert_eq!(info.aliases, ["RaydiumCL", "RaydiumCLMM", "clmm"]);
    assert_eq!(
        info.program.to_string(),
        "CAMMCzo5YL8w4VFF8KVHrK22GGUsp5VTaW7grrKgrWqK"
    );
    assert_eq!(info.program, PROGRAM);
    assert_eq!(info.image, Image::Upgradeable(1_700_205));
    assert_eq!(
        info.also_loads
            .iter()
            .map(|(program, image)| (program.to_string(), *image))
            .collect::<Vec<_>>(),
        vec![(
            "MemoSq4gqABAXKb96qnH8TysNcWxMyWCqXgDLGmfcHr".to_string(),
            Image::Account(74_800)
        )]
    );
    assert_eq!(MEMO_PROGRAM, info.also_loads[0].0);
    assert_eq!((info.kind, info.inverse), (Kind::Walk, Inverse::Closed));
    assert_eq!(
        info.pins_output,
        PinsOutput {
            buy: true,
            sell: true
        }
    );
    assert_eq!(info.signer_bound_output, SignerBound::NEITHER);
    // One build is proved: the conformance workspace runs the module
    // against it.
    assert_eq!(info.proved.len(), 1);
    assert_eq!(info.proved[0].program, PROGRAM);
    // The five kinds of account a feed is asked for, by the first eight
    // bytes the program writes: `sha256("account:<Name>")`.
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    for (discriminator, role) in [
        ([247, 237, 227, 245, 215, 195, 222, 70], Role::Pool),
        ([218, 244, 33, 104, 203, 203, 43, 111], Role::Config),
        ([192, 155, 85, 205, 49, 249, 129, 42], Role::Array),
        ([60, 150, 36, 219, 97, 128, 139, 153], Role::Array),
        ([122, 174, 197, 53, 129, 9, 165, 132], Role::Other),
    ] {
        let mut data = discriminator.to_vec();
        data.resize(64, 0);
        assert_eq!(
            registry
                .roles(&PROGRAM, &data)
                .map(|(_, role)| role)
                .collect::<Vec<_>>(),
            vec![role],
            "{discriminator:?}"
        );
    }
    assert_eq!(info.watch.len(), 5);
}

// --- opening a pool -------------------------------------------------------------

/// A pool of mainnet: SOL against USDC, one tick apart. Its derived
/// addresses are where the chain holds the accounts: the bitmap extension,
/// and each tick array by its first tick, negative ticks included.
#[test]
fn a_real_pool_opens_and_derives_the_addresses_the_chain_holds() {
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    assert_eq!(pool.key(), POOL_KEY);
    let pair = pool.pair();
    assert_eq!(
        (pair.base.mint, pair.quote.mint),
        (WRAPPED_SOL_MINT, USDC_MINT)
    );
    assert_eq!(pair.base.token_program, TOKEN_PROGRAM);
    assert_eq!(pair.quote.token_program, TOKEN_PROGRAM);
    // Wrapped SOL is a token here: the pool takes it from a token account.
    assert!(!pair.base.native && !pair.quote.native);
    assert!(std::ptr::eq(pool.info(), MODULE.info()));

    let state = PoolState::decode(POOL).unwrap();
    assert_eq!(state.amm_config, CONFIG_KEY);
    assert_eq!((state.tick_spacing, state.tick_current), (1, -25_241));
    assert_eq!(state.liquidity, 85_000_065_988_628);
    assert_eq!(state.sqrt_price, 5_222_167_982_106_070_735);
    assert_eq!((state.mint_decimals_0, state.mint_decimals_1), (9, 6));
    assert_eq!(state.dynamic_fee, None);
    // The price is the one of its tick: between that tick's and the next.
    assert!(sqrt_price_at_tick(-25_241).unwrap() <= state.sqrt_price);
    assert!(state.sqrt_price < sqrt_price_at_tick(-25_240).unwrap());

    assert_eq!(program::bitmap_extension(&POOL_KEY), Some(EXTENSION_KEY));
    for (start_tick, at, bytes) in ARRAYS {
        assert_eq!(
            program::tick_array(&POOL_KEY, start_tick),
            Some(at.parse().unwrap()),
            "{start_tick}"
        );
        let array = TickArray::decode(bytes).unwrap();
        assert_eq!((array.pool, array.start_tick), (POOL_KEY, start_tick));
    }

    // What a swap reads: the config, both mints, the extension, and the
    // arrays the bitmap names from the current one in the swap's
    // direction, as many as a leg names. The mints, whatever their
    // program: a leg's number is read off them.
    let down = pool.reads(&WRAPPED_SOL_MINT, Walk::WIDEST, &chain);
    assert_eq!(
        down[..4],
        [CONFIG_KEY, WRAPPED_SOL_MINT, USDC_MINT, EXTENSION_KEY]
    );
    assert_eq!(
        down[4..7],
        [array_key(-25_260), array_key(-25_320), array_key(-25_380)]
    );
    assert_eq!(down.len(), 4 + ARRAYS_MOST);
    let up = pool.reads(&USDC_MINT, Walk::WIDEST, &chain);
    assert_eq!(
        up[4..7],
        [array_key(-25_260), array_key(-25_200), array_key(-25_140)]
    );
    // A leg that names two arrays reads two.
    assert_eq!(
        pool.reads(&USDC_MINT, Walk(2), &chain)[4..],
        [array_key(-25_260), array_key(-25_200)]
    );
    // A mint that is not the pool's has no walk.
    assert_eq!(
        pool.reads(&key(99), Walk::WIDEST, &chain),
        vec![CONFIG_KEY, WRAPPED_SOL_MINT, USDC_MINT, EXTENSION_KEY]
    );
}

#[test]
fn a_pool_opens_only_from_its_own_account_with_its_mints_held() {
    let chain = real_chain();
    let candidate = Candidate::account(POOL_KEY);
    let refused = |chain: &Chain| MODULE.open(&candidate, chain).err();
    assert_eq!(refused(&chain), None);
    // The same bytes under another owner are not a pool, and bytes of the
    // program that are not a pool's are not one either.
    let foreign = chain.clone().with(POOL_KEY, key(9), POOL);
    assert!(matches!(refused(&foreign), Some(Refusal::Degenerate(_))));
    let config_there = chain.clone().with(POOL_KEY, PROGRAM, AMM_CONFIG);
    assert!(matches!(
        refused(&config_there),
        Some(Refusal::Degenerate(_))
    ));
    // What is not held is named: the pool, then each mint.
    assert_eq!(
        refused(&chain.clone().without(&POOL_KEY)),
        Some(Refusal::NotHeld(POOL_KEY))
    );
    assert_eq!(
        refused(&chain.clone().without(&WRAPPED_SOL_MINT)),
        Some(Refusal::NotHeld(WRAPPED_SOL_MINT))
    );
    assert_eq!(
        refused(&chain.clone().without(&USDC_MINT)),
        Some(Refusal::NotHeld(USDC_MINT))
    );
    assert_eq!(
        refused(&chain.clone().knowing_absent(USDC_MINT)),
        Some(Refusal::Absent(USDC_MINT))
    );
    // A mint that is nobody's token.
    let odd = chain.clone().with(USDC_MINT, key(9), MINT_1);
    assert!(matches!(refused(&odd), Some(Refusal::Degenerate(_))));
}

// --- quoting --------------------------------------------------------------------

/// A swap that stays within the pool's current tick is one turn of the
/// shared arithmetic on the pool's liquidity and price at the config's
/// rate, 400 millionths; the fee is charged in the token that goes in.
#[test]
fn a_small_swap_is_one_turn_at_the_configs_rate() {
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    let (liquidity, sqrt) = (85_000_065_988_628u128, 5_222_167_982_106_070_735u128);
    let sol = 1_000_000_000u64;
    // A target the swap does not reach: the turn ends with the input.
    let turn = swap_step_exact_in(sol, 400, liquidity, sqrt, MIN_SQRT_PRICE + 1, true).unwrap();
    let quoted = pool
        .quote(&query(&chain, WRAPPED_SOL_MINT, sol, Mode::ExactIn))
        .unwrap();
    assert_eq!(quoted.amount, turn.amount_out);
    assert_eq!(quoted.fee_amount, turn.fee);
    assert_eq!(quoted.fee_amount, 400_000);
    assert_eq!(quoted.fee_mint, WRAPPED_SOL_MINT);
    assert_eq!(quoted.walk_steps, Some(1));
    // One SOL at this price is about eighty USDC.
    assert_eq!(quoted.amount, 80_110_055);

    // The other way, the fee is in USDC.
    let usdc = 100_000_000u64;
    let quoted = pool
        .quote(&query(&chain, USDC_MINT, usdc, Mode::ExactIn))
        .unwrap();
    assert_eq!(quoted.fee_mint, USDC_MINT);
    assert_eq!(quoted.fee_amount, 40_000);
    assert_eq!(quoted.walk_steps, Some(1));
    assert_eq!(quoted.amount, 1_247_274_986);

    // The output pinned: the same turn, inverted, and the input it asks
    // buys the output.
    let want = 80_000_000u64;
    let turn = swap_step_exact_out(want, 400, liquidity, sqrt, MIN_SQRT_PRICE + 1, true).unwrap();
    let quoted = pool
        .quote(&query(&chain, WRAPPED_SOL_MINT, want, Mode::ExactOut))
        .unwrap();
    assert_eq!(quoted.amount, turn.amount_in + turn.fee);
    assert_eq!(quoted.fee_amount, turn.fee);
    assert_eq!((quoted.amount, quoted.fee_amount), (998_626_194, 399_451));
    let back = pool
        .quote(&query(
            &chain,
            WRAPPED_SOL_MINT,
            quoted.amount,
            Mode::ExactIn,
        ))
        .unwrap();
    assert!(back.amount >= want && back.amount <= want + 1, "{back:?}");
}

/// A larger swap crosses ticks, each a turn, into the next arrays; more in
/// pays more out at a worse price; and the input an exact-out asks for
/// buys its output.
#[test]
fn a_large_swap_walks_the_arrays_tick_by_tick() {
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    let out = |input: Address, amount: u64| {
        pool.quote(&query(&chain, input, amount, Mode::ExactIn))
            .unwrap()
    };
    let mut last = (0u64, 0u16, u128::MAX);
    for (sol, paid, turns) in [
        (1u64, 80_110_055u64, 1u16),
        (10, 801_076_550, 2),
        (100, 8_008_365_934, 8),
        (1_000, 79_805_733_219, 84),
    ] {
        let quoted = out(WRAPPED_SOL_MINT, sol * 1_000_000_000);
        assert_eq!((quoted.amount, quoted.walk_steps), (paid, Some(turns)));
        // Atoms of USDC a whole SOL: the price falls as the swap grows.
        let price = u128::from(quoted.amount) / u128::from(sol);
        assert!(quoted.amount > last.0 && turns >= last.1 && price < last.2);
        last = (quoted.amount, turns, price);
    }
    // A thousand SOL walks past the first array into the third.
    assert!(last.1 > 60, "{last:?}");
    let up = out(USDC_MINT, 100_000_000_000);
    assert_eq!((up.amount, up.walk_steps), (1_242_152_569_817, Some(83)));
    assert_eq!(up.fee_amount, 40_000_042);

    for (input, want) in [
        (WRAPPED_SOL_MINT, 100_000_000_000u64),
        (USDC_MINT, 1_500_000_000_000),
    ] {
        let asked = pool
            .quote(&query(&chain, input, want, Mode::ExactOut))
            .unwrap();
        assert!(asked.walk_steps > Some(60));
        let back = out(input, asked.amount);
        assert!(back.amount >= want, "{back:?} < {want}");
        assert!(back.amount - want <= u64::from(back.walk_steps.unwrap()));
    }
}

/// **A slot of an array is a tick only once it is initialized.** A slot
/// with no liquidity and no orders is passed over, whatever its tick field
/// says. Every slot of the recorded arrays is a tick, so two near the price
/// are emptied here, one on each side: left with the tick of their place
/// or blank, the quotes are the same, turn for turn, and are not the ones
/// of the pool with the two ticks in.
#[test]
fn an_empty_slot_of_an_array_is_not_a_tick() {
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    // Both are in the array the price is in.
    let (start, at, bytes) = ARRAYS[2];
    let emptied = |keep_the_tick: bool| {
        let mut bytes = bytes.to_vec();
        for tick in [-25_243, -25_238] {
            let place = (tick - start) as usize;
            let read = TickArray::decode(&bytes).unwrap().tick(place).unwrap();
            assert!(read.is_initialized() && read.tick == tick);
            let slot = 44 + place * 168;
            bytes[slot + 4..slot + 168].fill(0);
            if !keep_the_tick {
                bytes[slot..slot + 4].fill(0);
            }
        }
        real_chain().with(at.parse().unwrap(), PROGRAM, &bytes)
    };
    let (kept, blank) = (emptied(true), emptied(false));
    for (input, amount, mode) in [
        (WRAPPED_SOL_MINT, 100_000_000_000, Mode::ExactIn),
        (USDC_MINT, 10_000_000_000, Mode::ExactIn),
        (WRAPPED_SOL_MINT, 5_000_000_000, Mode::ExactOut),
        (USDC_MINT, 50_000_000_000, Mode::ExactOut),
    ] {
        let quote = |chain: &Chain| pool.quote(&query(chain, input, amount, mode)).unwrap();
        let with_the_ticks = quote(&chain);
        assert!(with_the_ticks.walk_steps >= Some(4), "{with_the_ticks:?}");
        assert_eq!(quote(&kept), quote(&blank), "{input} {mode:?}");
        assert_ne!(quote(&kept), with_the_ticks, "{input} {mode:?}");
    }
}

/// **The walk goes as far as the arrays the caller holds, and names the
/// one it would need next.** The recorded arrays hold more than a
/// thousand SOL of depth going down; past them the next array is not held, and its
/// name is the answer. Known absent, it is said absent. With the leg
/// naming fewer arrays than the swap needs, the swap has no depth.
#[test]
fn a_walk_names_the_array_it_needs_and_ends_where_the_leg_does() {
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    let down = |chain: &Chain, lamports: u64, walk: Walk| {
        pool.quote(&Query {
            walk,
            ..query(chain, WRAPPED_SOL_MINT, lamports, Mode::ExactIn)
        })
        .map(|q| q.walk_steps.unwrap())
    };
    let next = program::tick_array(&POOL_KEY, -25_440).unwrap();
    assert_eq!(pool.reads(&WRAPPED_SOL_MINT, Walk::WIDEST, &chain)[7], next);
    let huge = 50_000_000_000_000;
    assert_eq!(
        down(&chain, huge, Walk::WIDEST),
        Err(Refusal::NotHeld(next))
    );
    assert_eq!(
        down(&chain.clone().knowing_absent(next), huge, Walk::WIDEST),
        Err(Refusal::Absent(next))
    );
    // The first array not held: named before anything is walked.
    let first = array_key(-25_260);
    assert_eq!(
        down(&chain.clone().without(&first), 1_000, Walk::WIDEST),
        Err(Refusal::NotHeld(first))
    );
    // A hole in the middle ends the walk there: what fits before it is
    // quoted, what does not names the hole.
    let holed = chain.clone().without(&array_key(-25_320));
    assert!(down(&holed, 1_000_000_000, Walk::WIDEST).is_ok());
    assert_eq!(
        down(&holed, 1_000_000_000_000, Walk::WIDEST),
        Err(Refusal::NotHeld(array_key(-25_320)))
    );
    // A leg that names one array walks one: the same swap fits three, and
    // within fewer it has no depth.
    assert_eq!(down(&chain, 1_000_000_000_000, Walk(3)), Ok(84));
    assert_eq!(
        down(&chain, 1_000_000_000_000, Walk(2)),
        Err(Refusal::NoDepth)
    );
    assert_eq!(
        down(&chain, 1_000_000_000_000, Walk(1)),
        Err(Refusal::NoDepth)
    );
    assert_eq!(down(&chain, 100_000_000_000, Walk(1)), Ok(8));
    assert_eq!(down(&chain, 1_000, Walk(0)), Err(Refusal::NoDepth));
    // An array that is not the pool's own is not walked: another owner,
    // another pool's bytes, another array's bytes in its place.
    let foreign = chain.clone().with(first, key(9), ARRAYS[2].2);
    assert!(matches!(
        down(&foreign, 1_000, Walk::WIDEST),
        Err(Refusal::Degenerate(_))
    ));
    let misplaced = chain.clone().with(first, PROGRAM, ARRAYS[3].2);
    assert!(matches!(
        down(&misplaced, 1_000, Walk::WIDEST),
        Err(Refusal::Degenerate(_))
    ));
    // An array the walk does not come to is not read: a swap that ends in
    // the first is the same number whatever the second holds.
    let second = array_key(-25_320);
    assert_eq!(
        down(
            &chain.clone().with(second, PROGRAM, POOL),
            1_000,
            Walk::WIDEST
        ),
        down(&chain, 1_000, Walk::WIDEST)
    );
    assert_eq!(down(&chain, 1_000, Walk::WIDEST), Ok(1));
    // A tick whose two order counts do not add up within a u64, anywhere
    // in an array the walk reads: not an array of the program's.
    let mut overflowing = ARRAYS[2].2.to_vec();
    let slot = 44 + 59 * 168;
    overflowing[slot + 124..slot + 132].copy_from_slice(&u64::MAX.to_le_bytes());
    overflowing[slot + 132..slot + 140].copy_from_slice(&1u64.to_le_bytes());
    assert_eq!(
        down(
            &chain.clone().with(first, PROGRAM, &overflowing),
            1_000,
            Walk::WIDEST
        ),
        Err(Refusal::Degenerate(
            "a tick's limit orders do not fit a u64"
        ))
    );
    let mut stranger = ARRAYS[2].2.to_vec();
    stranger[8..40].copy_from_slice(key(9).as_ref());
    assert!(matches!(
        down(
            &chain.clone().with(first, PROGRAM, &stranger),
            1_000,
            Walk::WIDEST
        ),
        Err(Refusal::Degenerate(_))
    ));
}

#[test]
fn a_quote_names_what_it_does_not_hold_and_refuses_what_it_cannot_price() {
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    let buy = |chain: &Chain| pool.quote(&query(chain, USDC_MINT, 100_000_000, Mode::ExactIn));
    assert!(buy(&chain).is_ok());
    assert_eq!(
        buy(&chain.clone().without(&CONFIG_KEY)),
        Err(Refusal::NotHeld(CONFIG_KEY))
    );
    assert_eq!(
        buy(&chain.clone().knowing_absent(CONFIG_KEY)),
        Err(Refusal::Absent(CONFIG_KEY))
    );
    // The config under another owner, or bytes that are not one.
    let foreign = chain.clone().with(CONFIG_KEY, key(9), AMM_CONFIG);
    assert!(matches!(buy(&foreign), Err(Refusal::Degenerate(_))));
    let garbage = chain.clone().with(CONFIG_KEY, PROGRAM, POOL);
    assert!(matches!(buy(&garbage), Err(Refusal::Degenerate(_))));
    // A mint that is not the pool's; an amount of zero, which is no swap.
    assert_eq!(
        pool.quote(&query(&chain, key(99), 1, Mode::ExactIn)),
        Err(Refusal::NotThePool)
    );
    for (input, mode) in [
        (USDC_MINT, Mode::ExactIn),
        (WRAPPED_SOL_MINT, Mode::ExactOut),
        (key(99), Mode::ExactIn),
    ] {
        assert_eq!(
            pool.quote(&query(&chain, input, 0, mode)),
            Err(Refusal::Degenerate("zero amount"))
        );
    }
    // The extension the caller does not hold is not needed while the walk
    // stays in the pool's own bitmap; a bitmap extension that is another
    // pool's, or not one, is not read as this pool's.
    assert_eq!(buy(&chain.clone().without(&EXTENSION_KEY)), buy(&chain));
    assert_eq!(
        buy(&chain.clone().knowing_absent(EXTENSION_KEY)),
        buy(&chain)
    );
    let mut stranger = EXTENSION.to_vec();
    stranger[8..40].copy_from_slice(key(9).as_ref());
    assert!(matches!(
        buy(&chain.clone().with(EXTENSION_KEY, PROGRAM, &stranger)),
        Err(Refusal::Degenerate(_))
    ));
    assert!(matches!(
        buy(&chain.clone().with(EXTENSION_KEY, PROGRAM, AMM_CONFIG)),
        Err(Refusal::Degenerate(_))
    ));
    // An address somebody sent lamports to is not the extension: the pool
    // has none there.
    assert_eq!(
        buy(&chain.clone().with(EXTENSION_KEY, key(0), &[])),
        buy(&chain)
    );
}

/// The recorded pool with some of its own bytes changed.
fn changed(change: impl FnOnce(&mut Vec<u8>)) -> (Chain, Arc<dyn Pool>) {
    let mut bytes = POOL.to_vec();
    change(&mut bytes);
    let chain = real_chain().with(POOL_KEY, PROGRAM, &bytes);
    let pool = open(&chain, POOL_KEY);
    (chain, pool)
}

/// What the pool's own account rules out is answered before any other
/// account is asked for: with nothing else held the answer is the same.
#[test]
fn what_the_pool_itself_rules_out_needs_no_other_account() {
    let bare = Chain::default();
    let ask = |pool: &Arc<dyn Pool>, chain: &Chain, mode: Mode| {
        [WRAPPED_SOL_MINT, USDC_MINT].map(|input| pool.quote(&query(chain, input, 1_000_000, mode)))
    };
    // Swaps disabled.
    let (chain, pool) = changed(|d| d[389] = PoolState::SWAP_DISABLED);
    for chain in [&chain, &bare] {
        for answer in ask(&pool, chain, Mode::ExactIn) {
            assert_eq!(
                answer,
                Err(Refusal::Inactive("swaps are disabled on the pool"))
            );
        }
    }
    // Another bit of the status leaves swaps open.
    let (chain, pool) = changed(|d| d[389] = 0b1110_1111);
    assert!(ask(&pool, &chain, Mode::ExactIn).iter().all(Result::is_ok));

    // Not open yet: the clock must be past the opening time.
    for (open_time, opens) in [
        (CLOCK.unix_timestamp as u64 - 1, true),
        (CLOCK.unix_timestamp as u64, false),
        (CLOCK.unix_timestamp as u64 + 1, false),
    ] {
        let (chain, pool) = changed(|d| d[1_080..1_088].copy_from_slice(&open_time.to_le_bytes()));
        let answers = ask(&pool, &chain, Mode::ExactIn);
        if opens {
            assert!(answers.iter().all(Result::is_ok));
        } else {
            for chain in [&chain, &bare] {
                for answer in ask(&pool, chain, Mode::ExactIn) {
                    assert_eq!(answer, Err(Refusal::Inactive("the pool is not open yet")));
                }
            }
        }
    }

    // A clock before 1970 is before any opening time, zero included.
    let (chain, pool) = changed(|d| d[1_080..1_088].fill(0));
    assert!(ask(&pool, &chain, Mode::ExactIn).iter().all(Result::is_ok));
    let long_ago = Clock {
        unix_timestamp: -1,
        ..CLOCK
    };
    assert_eq!(
        pool.quote(&Query {
            clock: &long_ago,
            ..query(&chain, WRAPPED_SOL_MINT, 1_000_000, Mode::ExactIn)
        }),
        Err(Refusal::Inactive("the pool is not open yet"))
    );

    // No price, or no tick spacing: not a pool to quote.
    for at in [235usize..237, 253..269] {
        let (chain, pool) = changed(|d| d[at.clone()].fill(0));
        for chain in [&chain, &bare] {
            for answer in ask(&pool, chain, Mode::ExactIn) {
                assert_eq!(answer, Err(Refusal::Degenerate("the pool has no price")));
            }
        }
    }

    // A tick outside the scale: no account of the program says so, and
    // the walk is not started from it. The ends of the scale are ticks.
    for tick in [i32::MIN, MIN_TICK - 1, MAX_TICK + 1, i32::MAX] {
        let (chain, pool) = changed(|d| d[269..273].copy_from_slice(&tick.to_le_bytes()));
        for chain in [&chain, &bare] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                for answer in ask(&pool, chain, mode) {
                    assert_eq!(
                        answer,
                        Err(Refusal::Degenerate("the pool's tick is outside the scale")),
                        "{tick}"
                    );
                }
            }
        }
    }
    // No array is the one of such a tick: no leg, and nothing to hold for
    // one but what every swap names.
    let (chain, pool) = changed(|d| d[269..273].copy_from_slice(&(MAX_TICK + 1).to_le_bytes()));
    for input in [WRAPPED_SOL_MINT, USDC_MINT] {
        assert_eq!(
            pool.leg(&request(&pool, input, 1_000_000, 1), &chain, &CLOCK)
                .map(|_| ()),
            Err(Decline::Layout("the pool's tick is outside the scale"))
        );
        assert_eq!(
            pool.reads(&input, Walk::WIDEST, &chain),
            vec![CONFIG_KEY, WRAPPED_SOL_MINT, USDC_MINT, EXTENSION_KEY]
        );
    }
    for tick in [MIN_TICK, MAX_TICK] {
        let (_, pool) = changed(|d| d[269..273].copy_from_slice(&tick.to_le_bytes()));
        for answer in ask(&pool, &bare, Mode::ExactIn) {
            assert_eq!(answer, Err(Refusal::NotHeld(CONFIG_KEY)), "{tick}");
        }
    }

    // A fee mode this module does not know is not taken for one it does.
    let (chain, pool) = changed(|d| d[390] = 3);
    for chain in [&chain, &bare] {
        for answer in ask(&pool, chain, Mode::ExactIn) {
            assert!(matches!(answer, Err(Refusal::Unsupported(_))), "{answer:?}");
        }
    }
    assert!(!pool.quotes_exact_out(&WRAPPED_SOL_MINT));
}

/// **A pool that takes its fee from one token**: a swap that gives that
/// token pays the fee out of its input, one that receives it out of its
/// output. An exact-out is priced only with the fee on the input, the pool
/// says so itself, and the pinned leg is built either way.
#[test]
fn a_fee_on_one_token_is_charged_on_whichever_side_it_is() {
    let plain = open(&real_chain(), POOL_KEY);
    for (mode, charged_in) in [(1u8, WRAPPED_SOL_MINT), (2, USDC_MINT)] {
        let (chain, pool) = changed(|d| d[390] = mode);
        let other = pool.pair().other(&charged_in).unwrap().mint;
        // Giving the charged token: as on a plain pool.
        let gives = query(&chain, charged_in, 100_000_000, Mode::ExactIn);
        assert_eq!(pool.quote(&gives), plain.quote(&gives));
        assert_eq!(pool.quote(&gives).unwrap().fee_mint, charged_in);
        // Receiving it, in one turn: the whole input trades, and the fee
        // is the rate of what the turn pays, rounded up, in the token it
        // pays.
        let receives = query(&chain, other, 100_000_000, Mode::ExactIn);
        let (on_output, on_input) = (
            pool.quote(&receives).unwrap(),
            plain.quote(&receives).unwrap(),
        );
        assert_eq!(on_output.walk_steps, Some(1));
        assert_eq!(on_output.fee_mint, charged_in);
        assert_eq!(on_input.fee_mint, other);
        let gross = on_output.amount + on_output.fee_amount;
        assert_eq!(
            u128::from(on_output.fee_amount),
            (u128::from(gross) * 400).div_ceil(1_000_000)
        );
        assert_ne!(on_output.fee_amount, on_input.fee_amount);
        // Across ticks the two pools part: the fee taken from the output
        // lets the whole input move the price.
        let far = if other == USDC_MINT {
            10_000_000_000
        } else {
            100_000_000_000
        };
        let receives = query(&chain, other, far, Mode::ExactIn);
        assert_ne!(
            pool.quote(&receives).unwrap().amount,
            plain.quote(&receives).unwrap().amount
        );

        // Exact-out: priced with the fee on the input, not on the output.
        assert!(pool.quotes_exact_out(&charged_in));
        assert!(!pool.quotes_exact_out(&other));
        assert!(pool
            .quote(&query(&chain, charged_in, 1_000_000, Mode::ExactOut))
            .is_ok());
        assert_eq!(
            pool.quote(&query(&chain, other, 1_000_000, Mode::ExactOut)),
            Err(Refusal::Unsupported(
                "an exact-out on a pool that takes its fee from the output"
            ))
        );
        // The descriptor holds on both sides, the narrowed one included.
        for input in [charged_in, other] {
            let quoted = pool
                .quote(&query(&chain, input, 50_000_000, Mode::ExactIn))
                .unwrap();
            let req = request(&pool, input, 50_000_000, quoted.amount);
            assert_eq!(
                check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK),
                Ok(()),
                "mode {mode}, {input}"
            );
        }
    }
    // A plain pool quotes an exact-out both ways, and no other mint's.
    assert!(plain.quotes_exact_out(&WRAPPED_SOL_MINT) && plain.quotes_exact_out(&USDC_MINT));
    assert!(!plain.quotes_exact_out(&key(99)));
}

/// A Token-2022 mint: `base` with one extension appended to its 82 bytes.
fn extended_mint(base: &[u8], extension: u16, value: &[u8]) -> Vec<u8> {
    let mut d = base.to_vec();
    d.resize(165, 0);
    d.push(1);
    d.extend_from_slice(&extension.to_le_bytes());
    d.extend_from_slice(&(value.len() as u16).to_le_bytes());
    d.extend_from_slice(value);
    d
}

/// A pool with a mint under Token-2022, either of the two: the mint is
/// read at every quote, whichever side the swap gives, one that withholds
/// a fee is priced, and one that is paused or calls a program on transfer
/// is not.
#[test]
fn a_mint_that_does_not_move_whole_is_not_priced() {
    for (mint, base, other, first) in [
        (WRAPPED_SOL_MINT, MINT_0, USDC_MINT, true),
        (USDC_MINT, MINT_1, WRAPPED_SOL_MINT, false),
    ] {
        let with_mint = |extension: u16, value: &[u8]| {
            let bytes = extended_mint(base, extension, value);
            let chain = real_chain().with(mint, TOKEN_2022_PROGRAM, &bytes);
            let pool = open(&chain, POOL_KEY);
            let answers = [mint, other]
                .map(|input| pool.quote(&query(&chain, input, 1_000_000, Mode::ExactIn)));
            (chain, pool, answers)
        };
        // `Pausable`: an authority and the flag.
        let mut pausable = [7u8; 33];
        pausable[32] = 0;
        let (chain, pool, answers) = with_mint(26, &pausable);
        assert!(answers.iter().all(Result::is_ok), "{answers:?}");
        let pair = pool.pair();
        let (side, other_side) = if first {
            (pair.base, pair.quote)
        } else {
            (pair.quote, pair.base)
        };
        assert_eq!((side.mint, side.token_program), (mint, TOKEN_2022_PROGRAM));
        assert_eq!(
            (other_side.mint, other_side.token_program),
            (other, TOKEN_PROGRAM)
        );
        // Both mints are among what the pool lists, and a quote reads the
        // one under Token-2022 and names it when it is not held.
        for input in [mint, other] {
            let reads = pool.reads(&input, Walk::WIDEST, &chain);
            assert!(reads.contains(&mint), "{input}");
            assert!(reads.contains(&other), "{input}");
            assert_eq!(
                pool.quote(&query(
                    &chain.clone().without(&mint),
                    input,
                    1_000_000,
                    Mode::ExactIn
                )),
                Err(Refusal::NotHeld(mint)),
                "{input}"
            );
        }
        pausable[32] = 1;
        for answer in with_mint(26, &pausable).2 {
            assert_eq!(
                answer,
                Err(Refusal::Inactive("a mint of the pool is paused"))
            );
        }
        // A transfer fee: two schedules of 100 basis points after the two
        // authorities and the withheld amount. Priced, either way.
        let mut fee = vec![0u8; 72];
        for _ in 0..2 {
            fee.extend_from_slice(&0u64.to_le_bytes());
            fee.extend_from_slice(&1_000u64.to_le_bytes());
            fee.extend_from_slice(&100u16.to_le_bytes());
        }
        let answers = with_mint(1, &fee).2;
        assert!(answers.iter().all(Result::is_ok), "{answers:?}");
        // A transfer hook with a program.
        let mut hook = [0u8; 64];
        hook[32..].copy_from_slice(key(77).as_ref());
        for answer in with_mint(14, &hook).2 {
            assert!(matches!(answer, Err(Refusal::Unsupported(_))), "{answer:?}");
        }
    }
}

/// **What a leg declares for the wallets' two accounts at their
/// costliest**, written out: the transfer from the trader's account of
/// the input, with the call that clears its delegate, and the one to the
/// recipient's of the output (`dad_token::compute::own_units`), and 29
/// units for each account the program reads.
fn wallets_units(chain: &Chain, pool: &Arc<dyn Pool>, input: Address) -> u32 {
    let pair = pool.pair();
    let (gives, receives) = if input == pair.base.mint {
        (pair.base, pair.quote)
    } else {
        (pair.quote, pair.base)
    };
    let own = |side: &dad_venue::Side, from: bool| {
        let mint = chain.get(&side.mint);
        let Held::Present(mint) = mint else {
            panic!("{}: no mint", side.mint)
        };
        compute::own_units(&mint.data, &side.token_program, from).unwrap()
    };
    own(&gives, true)
        + compute::cleared_units(&gives.token_program)
        + own(&receives, false)
        + 2 * 29
}

/// **A leg declares the wallets' two accounts at the costliest state
/// their owner can leave them in**: from the trader's account of the
/// input under SPL Token 6 units and 1 for the call that clears its
/// delegate, to the recipient's nothing; under Token-2022 326 and 8 from
/// it, 269 to it, and 125 more each way for each extension of the mint
/// that lets its accounts take a confidential state; and 29 for each of
/// the two accounts the program reads. On the recorded pool, both mints
/// under SPL Token; and USDC under Token-2022, of no extension, and
/// given a confidential state's extension against one of another kind
/// and the same length.
#[test]
fn a_leg_declares_the_wallets_accounts_at_their_costliest() {
    let legs = |chain: &Chain| {
        let pool = open(chain, POOL_KEY);
        [WRAPPED_SOL_MINT, USDC_MINT].map(|input| {
            let req = LegReq {
                walk_steps: Some(1),
                ..request(&pool, input, 1_000_000, 1)
            };
            pool.leg(&req, chain, &CLOCK).unwrap().compute_units
        })
    };
    let line = 47_184 + 10_600 + 3;
    // Both under SPL Token: 6 and 1 from the trader's, nothing to the
    // recipient's, each way.
    assert_eq!(legs(&real_chain()), [line + 112 + 105 + 65; 2]);
    // USDC under Token-2022, of no extension: SOL in, 7 from the
    // trader's and 269 to the recipient's of USDC; USDC in, 334 from the
    // trader's and nothing to the recipient's of SOL.
    let chain = real_chain().with(USDC_MINT, TOKEN_2022_PROGRAM, MINT_1);
    let usdc = compute::transfer_units(&USDC_MINT, MINT_1, &TOKEN_2022_PROGRAM).unwrap()
        + compute::handed_units(MINT_1.len())
        + 267;
    assert_eq!(
        legs(&chain),
        [
            line + 112 + usdc + 7 + 269 + 58,
            line + 112 + usdc + 334 + 58
        ]
    );
    // A confidential state's extension, against one of another kind and
    // the same length: 125 more each way.
    let written = |kind: u16| {
        real_chain().with(
            USDC_MINT,
            TOKEN_2022_PROGRAM,
            &extended_mint(MINT_1, kind, &[0u8; 65]),
        )
    };
    let (confidential, other) = (legs(&written(4)), legs(&written(99)));
    assert_eq!(
        [confidential[0] - other[0], confidential[1] - other[1]],
        [125, 125]
    );
}

/// **A leg declares each transfer and each look of the program by its
/// mints**: besides the fixed part and the turns, the transfer of each
/// mint at what its token program burns for it and a unit for every 250
/// bytes of it; and under Token-2022 the program's own look through the
/// mint for a transfer fee, once for the input and for the output, and
/// twice for the output where the swap pins it: 267 units a look for a
/// mint with no extension, 444 for one with extensions and 54 for each
/// it goes past, 37 where bytes follow the last, and for a fee 233 where
/// it takes nothing and 935 where it names a rate.
#[test]
fn a_leg_declares_each_transfer_and_each_look_by_its_mints() {
    // A turn within the price's array, and 3 for the pool's one reward,
    // ended.
    let line = 47_184 + 10_600 + 3;
    // The leg less what it declares for the wallets' two accounts
    // (`wallets_units`).
    let units = |chain: &Chain, input: Address, mode: Mode| {
        let pool = open(chain, POOL_KEY);
        let req = LegReq {
            mode,
            walk_steps: Some(1),
            ..request(&pool, input, 1_000_000, 1)
        };
        pool.leg(&req, chain, &CLOCK).unwrap().compute_units - wallets_units(chain, &pool, input)
    };
    // Both mints under SPL Token: wrapped SOL and USDC.
    let chain = real_chain();
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        for input in [WRAPPED_SOL_MINT, USDC_MINT] {
            assert_eq!(units(&chain, input, mode), line + 112 + 105, "{mode:?}");
        }
    }
    // USDC under Token-2022, of no extension and with more.
    let mut pausable = [7u8; 33];
    pausable[32] = 0;
    let fee = |maximum: u64, bps: u16| {
        let mut fee = vec![0u8; 72];
        for _ in 0..2 {
            fee.extend_from_slice(&0u64.to_le_bytes());
            fee.extend_from_slice(&maximum.to_le_bytes());
            fee.extend_from_slice(&bps.to_le_bytes());
        }
        fee
    };
    let mut padded = extended_mint(MINT_1, 26, &pausable);
    padded.extend([0u8; 8]);
    for (bytes, look) in [
        (MINT_1.to_vec(), 267),
        (extended_mint(MINT_1, 26, &pausable), 444 + 54),
        (padded, 444 + 54 + 37),
        (extended_mint(MINT_1, 1, &fee(0, 0)), 444 + 54 + 233),
        // A rate capped at no atom: it takes nothing, and the program
        // computes it all the same.
        (extended_mint(MINT_1, 1, &fee(0, 100)), 444 + 54 + 935),
    ] {
        let chain = real_chain().with(USDC_MINT, TOKEN_2022_PROGRAM, &bytes);
        let transfer = compute::transfer_units(&USDC_MINT, &bytes, &TOKEN_2022_PROGRAM).unwrap()
            + compute::handed_units(bytes.len());
        let what = format!("{} bytes", bytes.len());
        // USDC in: one look, either way.
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            assert_eq!(
                units(&chain, USDC_MINT, mode),
                line + 112 + transfer + look,
                "{what}: {mode:?}"
            );
        }
        // USDC out: one look, and two where the swap pins it.
        assert_eq!(
            units(&chain, WRAPPED_SOL_MINT, Mode::ExactIn),
            line + 112 + transfer + look,
            "{what}"
        );
        assert_eq!(
            units(&chain, WRAPPED_SOL_MINT, Mode::ExactOut),
            line + 112 + transfer + 2 * look,
            "{what}"
        );
    }
}

/// Writes reward `index` of a pool's bytes: its state, when it opens and
/// ends, when it was last brought up, what it emits a second.
fn reward(d: &mut [u8], index: usize, state: u8, (open, end, last): (u64, u64, u64), emits: u128) {
    let at = 397 + 169 * index;
    d[at] = state;
    d[at + 1..at + 9].copy_from_slice(&open.to_le_bytes());
    d[at + 9..at + 17].copy_from_slice(&end.to_le_bytes());
    d[at + 17..at + 25].copy_from_slice(&last.to_le_bytes());
    d[at + 25..at + 41].copy_from_slice(&emits.to_le_bytes());
}

/// **A leg declares the pool's rewards**: 3,416 units for each reward the
/// swap may bring up to the clock, one initialized and not brought up to
/// its end, open yet or not; and 3 a turn for each initialized reward,
/// whose growth the program carries over every tick the swap crosses.
/// A reward ended, or not initialized, is brought up to nothing.
#[test]
fn a_leg_declares_each_reward_its_swap_may_bring_up() {
    let now = CLOCK.unix_timestamp as u64;
    let units = |chain: &Chain, turns: u16| {
        let pool = open(chain, POOL_KEY);
        let req = LegReq {
            walk_steps: Some(turns),
            ..request(&pool, WRAPPED_SOL_MINT, 1_000_000, 1)
        };
        pool.leg(&req, chain, &CLOCK).unwrap().compute_units
    };
    let (plain, _) = changed(|_| {});
    let base = [units(&plain, 1), units(&plain, 5)];
    // The recorded pool's one reward is ended: initialized, brought up
    // to its end. Its turns are counted, and nothing for bringing it up.
    let recorded = PoolState::rewards(POOL).unwrap();
    assert!(recorded[0].is_initialized() && !recorded[0].may_be_brought_up());
    assert!(!recorded[1].is_initialized() && !recorded[2].is_initialized());
    let day = 86_400;
    let open = (now - day, now + day, now - 3_600);
    for (what, write, more) in [
        (
            "one open",
            Box::new(|d: &mut Vec<u8>| reward(d, 1, 2, open, 1 << 74)) as Box<dyn Fn(&mut Vec<u8>)>,
            [3_416 + 3, 3_416 + 3 * 5],
        ),
        (
            "two open, the ended one written open",
            Box::new(|d: &mut Vec<u8>| {
                reward(d, 0, 2, open, 1 << 74);
                reward(d, 2, 2, open, 1 << 74);
            }),
            [2 * 3_416 + 3, 2 * 3_416 + 3 * 5],
        ),
        (
            "one emitting nothing",
            Box::new(|d: &mut Vec<u8>| reward(d, 1, 2, open, 0)),
            [3_416 + 3, 3_416 + 3 * 5],
        ),
        (
            "one not open yet",
            Box::new(|d: &mut Vec<u8>| {
                reward(d, 1, 1, (now + day, now + 2 * day, now + day), 1 << 74)
            }),
            [3_416 + 3, 3_416 + 3 * 5],
        ),
        (
            "two ended",
            Box::new(|d: &mut Vec<u8>| {
                reward(d, 1, 3, (now - 2 * day, now - day, now - day), 1 << 74);
                reward(d, 2, 3, (now - 2 * day, now - day, now - day), 1 << 74);
            }),
            [2 * 3, 2 * 3 * 5],
        ),
    ] {
        let (chain, _) = changed(|d| write(d));
        assert_eq!(
            [units(&chain, 1), units(&chain, 5)],
            [base[0] + more[0], base[1] + more[1]],
            "{what}"
        );
    }
}

/// A tick array of the recorded pool, the one of index `index`, holding
/// one tick at `place`: a unit of liquidity refers to it, and `orders`
/// rest on it.
fn an_array(index: i32, place: usize, orders: u64) -> Vec<u8> {
    let start = index * 60;
    let mut array = ARRAYS[0].2.to_vec();
    array[40..44].copy_from_slice(&start.to_le_bytes());
    array[44..44 + 60 * 168].fill(0);
    let slot = 44 + place * 168;
    array[slot..slot + 4].copy_from_slice(&(start + place as i32).to_le_bytes());
    array[slot + 20..slot + 36].copy_from_slice(&1u128.to_le_bytes());
    array[slot + 124..slot + 132].copy_from_slice(&orders.to_le_bytes());
    array
}

/// **A leg declares what its walk reads of the bitmap extension to find
/// its arrays**: 940 units for each word of 512 arrays a step from one
/// array to the next reads past the first, and one for each array of the
/// extension it passes, from the array of the pool's price through the
/// arrays it names, as many steps as the turns. Written over the recorded
/// pool: its price in the last array of its own bitmap, 511, and arrays
/// at 512 and further on in the extension.
#[test]
fn a_leg_declares_what_its_walk_reads_of_the_extension() {
    let span: i32 = 60;
    let with_arrays = |third: i32| {
        let mut d = POOL.to_vec();
        d[269..273].copy_from_slice(&(511 * span + 10).to_le_bytes());
        d[904..904 + 128].fill(0);
        // Array 511: the last bit of the pool's own bitmap.
        d[904 + 120..904 + 128].copy_from_slice(&(1u64 << 63).to_le_bytes());
        let mut extension = EXTENSION.to_vec();
        extension[40..].fill(0);
        for index in [512, third] {
            let offset = (index - 512) as usize;
            let at = 40 + (offset / 512) * 64 + (offset % 512 / 64) * 8;
            let word =
                u64::from_le_bytes(extension[at..at + 8].try_into().unwrap()) | 1 << (offset % 64);
            extension[at..at + 8].copy_from_slice(&word.to_le_bytes());
        }
        let mut chain =
            real_chain()
                .with(POOL_KEY, PROGRAM, &d)
                .with(EXTENSION_KEY, PROGRAM, &extension);
        // A tick ahead of the price in each array.
        for (index, place) in [(511, 30), (512, 25), (third, 25)] {
            let key = program::tick_array(&POOL_KEY, index * span).unwrap();
            chain = chain.with(key, PROGRAM, &an_array(index, place, 0));
        }
        chain
    };
    let units = |third: i32, turns: u16| {
        let chain = with_arrays(third);
        let pool = open(&chain, POOL_KEY);
        let req = LegReq {
            walk_steps: Some(turns),
            ..request(&pool, USDC_MINT, 1_000_000, 1)
        };
        let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
        assert_eq!(
            leg.swap.accounts[13..16]
                .iter()
                .map(|meta| meta.pubkey)
                .collect::<Vec<_>>(),
            [511, 512, third].map(|index| program::tick_array(&POOL_KEY, index * span).unwrap()),
            "{third}"
        );
        leg.compute_units
    };
    let next = units(514, 3);
    for (third, words, arrays) in [
        (1_023, 0, 509),
        (1_024, 1, 510),
        (3_000, 4, 2_486),
        (7_000, 12, 6_486),
    ] {
        assert_eq!(units(third, 3), next + 940 * words + arrays, "{third}");
        // A walk of one turn reaches the array at 512 and no further.
        assert_eq!(units(third, 1), units(514, 1), "{third}");
    }
}

/// **A leg declares what its walk reads of the bitmap extension, both
/// ways**: each word of 512 arrays a step reads toward the pool's own
/// bitmap past the first bitmap it reads, and that bitmap where the step
/// comes to it from the extension, at 1,610 units; each word it
/// reads outward past the first at 940, all of them where the step first
/// read the pool's own bitmap or the other side's words; and one for
/// each array of the extension passed outward. Written over the
/// recorded pool: its price in the first array named, and the arrays
/// from the far ends of the extension to the middle, upward (USDC in)
/// and downward (wrapped SOL in), across the pool's own bitmap, and from
/// one side of the extension to the other.
#[test]
fn a_leg_declares_what_its_walk_reads_of_the_extension_both_ways() {
    let span: i32 = 60;
    let with_arrays = |arrays: &[i32]| {
        let mut d = POOL.to_vec();
        d[269..273].copy_from_slice(&(arrays[0] * span + 10).to_le_bytes());
        d[904..904 + 128].fill(0);
        let mut extension = EXTENSION.to_vec();
        extension[40..].fill(0);
        for &index in arrays {
            // The pool's own bitmap from array −512 up; the extension's,
            // fourteen words of 512 arrays from 512 up, then fourteen from
            // −513 down, each of those written from its far end.
            let (bytes, at, bit) = if (-512..512).contains(&index) {
                let bit = (index + 512) as usize;
                (&mut d, 904 + bit / 64 * 8, bit % 64)
            } else {
                let (base, offset) = if index >= 512 {
                    (40, (index - 512) as usize)
                } else {
                    (40 + 14 * 64, (-index - 513) as usize)
                };
                let bit = if index >= 512 {
                    offset % 512
                } else {
                    511 - offset % 512
                };
                (
                    &mut extension,
                    base + offset / 512 * 64 + bit / 64 * 8,
                    bit % 64,
                )
            };
            let word = u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap()) | 1 << bit;
            bytes[at..at + 8].copy_from_slice(&word.to_le_bytes());
        }
        let mut chain =
            real_chain()
                .with(POOL_KEY, PROGRAM, &d)
                .with(EXTENSION_KEY, PROGRAM, &extension);
        // A tick ahead of the price in each array: up from ten ticks into
        // the first, down from there.
        let up = arrays[1] > arrays[0];
        for (i, index) in arrays.iter().enumerate() {
            let place = match (i, up) {
                (0, true) => 30,
                (0, false) => 5,
                _ => 25,
            };
            let key = program::tick_array(&POOL_KEY, index * span).unwrap();
            chain = chain.with(key, PROGRAM, &an_array(*index, place, 0));
        }
        chain
    };
    let units = |arrays: &[i32]| {
        let chain = with_arrays(arrays);
        let pool = open(&chain, POOL_KEY);
        let input = if arrays[1] > arrays[0] {
            USDC_MINT
        } else {
            WRAPPED_SOL_MINT
        };
        let req = LegReq {
            walk_steps: Some(3),
            ..request(&pool, input, 1_000_000, 1)
        };
        let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
        assert_eq!(
            leg.swap.accounts[13..13 + arrays.len()]
                .iter()
                .map(|meta| meta.pubkey)
                .collect::<Vec<_>>(),
            arrays
                .iter()
                .map(|index| program::tick_array(&POOL_KEY, index * span).unwrap())
                .collect::<Vec<_>>(),
            "{arrays:?}"
        );
        leg.compute_units
    };
    // A step to the next array reads one bitmap: nothing more.
    let (up, down) = (units(&[511, 512, 513]), units(&[-512, -513, -514]));
    assert_eq!(up, units(&[-514, -513, -511]));
    assert_eq!(down, units(&[513, 512, 510]));
    let mirror = |arrays: &[i32]| arrays.iter().map(|index| -index - 1).collect::<Vec<_>>();
    // (arrays, words read inward past the first bitmap with the pool's
    // own, words read outward, arrays of the extension passed)
    for (arrays, inward, outward, passed) in [
        // Inward on one side, two words.
        (&[-1_100, -600, -599][..], 1, 0, 0),
        // From the far end of a side to its first word, then the pool's
        // own bitmap, then the far end of the other side.
        (&[-7_001, -600, -599], 12, 0, 0),
        (&[-7_001, 100, 101], 13, 0, 0),
        (&[-7_001, 7_000, 7_001], 13, 13, 6_488),
        // From inside the pool's own bitmap out: every word counts.
        (&[0, 7_000, 7_001], 0, 13, 6_488),
        (&[509, 512, 513], 0, 1, 0),
        // From its edge out: the first word is every step's.
        (&[511, 7_000, 7_001], 0, 12, 6_488),
    ] {
        for (arrays, base) in [(arrays.to_vec(), up), (mirror(arrays), down)] {
            assert_eq!(
                units(&arrays),
                base + 1_610 * inward + 940 * outward + passed,
                "{arrays:?}"
            );
        }
    }
}

/// **A leg declares the limit orders its walk may fill**: 9,637 units
/// for each tick with orders among the initialized ticks ahead of the
/// pool's price, in the swap's order, as many as its quote's turns. On
/// the recorded pool, orders written on the first and the third tick a
/// swap down meets, the first its own tick, which a swap up does not
/// meet; and on the first a swap up meets.
#[test]
fn a_leg_declares_the_limit_orders_its_walk_may_fill() {
    let current = PoolState::decode(POOL).unwrap().tick_current;
    // The initialized ticks of the recorded arrays, from the highest.
    let mut ticks = Vec::new();
    for (_, _, bytes) in ARRAYS {
        let array = TickArray::decode(bytes).unwrap();
        for i in (0..60).rev() {
            let tick = array.tick(i).unwrap();
            if tick.is_initialized() {
                ticks.push(tick.tick);
            }
        }
    }
    let below: Vec<i32> = ticks.iter().copied().filter(|t| *t <= current).collect();
    let above: Vec<i32> = ticks
        .iter()
        .rev()
        .copied()
        .filter(|t| *t > current)
        .collect();
    assert_eq!(below[0], current, "the pool stands on a tick");
    let with_orders = |on: &[i32]| {
        let mut chain = real_chain();
        for (start, at, bytes) in ARRAYS {
            let mut array = bytes.to_vec();
            for tick in on {
                if (start..start + 60).contains(tick) {
                    let slot = 44 + (tick - start) as usize * 168;
                    array[slot + 124..slot + 132].copy_from_slice(&1_000u64.to_le_bytes());
                }
            }
            chain = chain.with(at.parse().unwrap(), PROGRAM, &array);
        }
        chain
    };
    let units = |chain: &Chain, input: Address, turns: u16| {
        let pool = open(chain, POOL_KEY);
        let req = LegReq {
            walk_steps: Some(turns),
            ..request(&pool, input, 1_000_000, 1)
        };
        pool.leg(&req, chain, &CLOCK).unwrap().compute_units
    };
    let plain = real_chain();
    let down = with_orders(&[below[0], below[2]]);
    let up = with_orders(&[above[0]]);
    for turns in [1u16, 2, 3, 40] {
        let more = |chain: &Chain, input: Address| {
            units(chain, input, turns) - units(&plain, input, turns)
        };
        let (down_more, up_more) = match turns {
            1 | 2 => (9_637, 9_637),
            _ => (2 * 9_637, 9_637),
        };
        assert_eq!(more(&down, WRAPPED_SOL_MINT), down_more, "{turns}");
        assert_eq!(more(&down, USDC_MINT), 0, "{turns}");
        assert_eq!(more(&up, USDC_MINT), up_more, "{turns}");
        assert_eq!(more(&up, WRAPPED_SOL_MINT), 0, "{turns}");
    }
}

/// **A leg declares its mints as the pool read them when it was opened,
/// and the pool opened again as they are**: USDC written under
/// Token-2022 with a fee that takes nothing, and then made to name a rate
/// capped at nothing, which the module quotes all the same. The pool held
/// since declares 1,088 units less: 386 for the transfer of a fee that
/// names a rate, and 702 for the program's look that computes it; for
/// the output of a swap that pins it, which the program looks through
/// twice, 1,790. Both mints are among what the pool lists.
#[test]
fn a_pool_opened_again_declares_its_mints_as_they_are() {
    let fee = |bps: u16| {
        let mut fee = vec![0u8; 72];
        for _ in 0..2 {
            fee.extend_from_slice(&0u64.to_le_bytes());
            fee.extend_from_slice(&0u64.to_le_bytes());
            fee.extend_from_slice(&bps.to_le_bytes());
        }
        fee
    };
    let with = |bps: u16| {
        real_chain().with(
            USDC_MINT,
            TOKEN_2022_PROGRAM,
            &extended_mint(MINT_1, 1, &fee(bps)),
        )
    };
    let units = |pool: &Arc<dyn Pool>, chain: &Chain| {
        [
            (USDC_MINT, Mode::ExactIn),
            (WRAPPED_SOL_MINT, Mode::ExactIn),
            (WRAPPED_SOL_MINT, Mode::ExactOut),
        ]
        .map(|(input, mode)| {
            let req = LegReq {
                mode,
                walk_steps: Some(1),
                ..request(pool, input, 1_000_000, 1)
            };
            pool.leg(&req, chain, &CLOCK).unwrap().compute_units
        })
    };
    let nothing = with(0);
    let held = open(&nothing, POOL_KEY);
    assert!(held
        .reads(&WRAPPED_SOL_MINT, Walk::WIDEST, &nothing)
        .starts_with(&[CONFIG_KEY, WRAPPED_SOL_MINT, USDC_MINT]));
    let before = units(&held, &nothing);
    let rated = with(100);
    let again = held.reopen(&rated).unwrap().unwrap();
    assert_eq!(units(&held, &rated), before);
    assert_eq!(
        units(&again, &rated),
        [before[0] + 1_088, before[1] + 1_088, before[2] + 1_790]
    );
}

// --- the descriptor and the legs ------------------------------------------------

/// The module keeps to its descriptor on the real pool, both ways.
#[test]
fn the_pool_keeps_to_the_descriptor() {
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    for input in [WRAPPED_SOL_MINT, USDC_MINT] {
        let quoted = pool
            .quote(&query(&chain, input, 50_000_000, Mode::ExactIn))
            .unwrap();
        let req = request(&pool, input, 50_000_000, quoted.amount);
        assert_eq!(
            check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK),
            Ok(()),
            "{input}"
        );
    }
}

/// A sale of SOL as `swap_v2`: the thirteen accounts in the program's
/// order, then the tick arrays the caller holds in the swap's order and,
/// after them, the bitmap extension, the amount where the leg says, the
/// minimum lowered by the slippage.
#[test]
fn a_swap_is_the_instruction_with_the_arrays_the_caller_holds() {
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    let state = PoolState::decode(POOL).unwrap();
    let req = LegReq {
        walk_steps: Some(103),
        ..request(&pool, WRAPPED_SOL_MINT, 3_000_000_000_000, 239_159_045_901)
    };
    let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
    let trader_sol = pda::ata(&TRADER, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT).unwrap();
    let trader_usdc = pda::ata(&TRADER, &TOKEN_PROGRAM, &USDC_MINT).unwrap();
    let keys: Vec<Address> = leg.swap.accounts.iter().map(|m| m.pubkey).collect();
    assert_eq!(
        keys,
        vec![
            TRADER,
            CONFIG_KEY,
            POOL_KEY,
            trader_sol,
            trader_usdc,
            state.token_vault_0,
            state.token_vault_1,
            state.observation_key,
            TOKEN_PROGRAM,
            TOKEN_2022_PROGRAM,
            MEMO_PROGRAM,
            WRAPPED_SOL_MINT,
            USDC_MINT,
            array_key(-25_260),
            array_key(-25_320),
            array_key(-25_380),
            EXTENSION_KEY,
        ]
    );
    assert_eq!(leg.swap.program_id, PROGRAM);
    assert_eq!(leg.swap.data.len(), 41);
    assert_eq!(leg.swap.data[..8], instruction::SWAP_V2);
    let at_amount = usize::from(leg.amount_in_at.unwrap());
    assert_eq!(
        leg.swap.data[at_amount..at_amount + 8],
        3_000_000_000_000u64.to_le_bytes()
    );
    assert_eq!(req.min_out(), 236_767_455_441);
    assert_eq!(leg.swap.data[16..24], req.min_out().to_le_bytes());
    assert_eq!(leg.swap.data[40], 1);
    assert_eq!((leg.source, leg.destination), (trader_sol, trader_usdc));
    assert_eq!(
        (leg.input_token_program, leg.output_token_program),
        (TOKEN_PROGRAM, TOKEN_PROGRAM)
    );
    // Both token accounts must exist: the trader's of what goes in and of
    // what comes out.
    assert_eq!(
        leg.token_accounts
            .iter()
            .map(|t| (t.address, t.owner, t.mint, t.token_program))
            .collect::<Vec<_>>(),
        vec![
            (trader_sol, TRADER, WRAPPED_SOL_MINT, TOKEN_PROGRAM),
            (trader_usdc, TRADER, USDC_MINT, TOKEN_PROGRAM),
        ]
    );
    assert!(leg.before.is_empty());
    assert_eq!(leg.payer_rent, 0);
    // 47,184 and 10,600 a turn of the quote's walk, 2,312 for each of
    // the two arrays its 103 ticks reach past the price's, the two
    // transfers, wrapped SOL in and USDC out, both under SPL Token, 3 a
    // turn for the pool's one reward, ended, and the wallets' two
    // accounts at their costliest, 65.
    assert_eq!(
        leg.compute_units,
        47_184 + 103 * (10_600 + 3) + 2 * 2_312 + 112 + 105 + 65
    );
    // Without the quote's turns, the most a transaction has.
    let unknown = pool
        .leg(
            &LegReq {
                walk_steps: None,
                ..req
            },
            &chain,
            &CLOCK,
        )
        .unwrap();
    assert_eq!(unknown.compute_units, 1_400_000);
    assert_eq!(unknown.swap, leg.swap);
    // A walk of many turns is declared at what they add up to, also past
    // what a transaction has: known, and not to be sent.
    for (turns, declared) in [(127, 1_398_671), (128, 1_409_274), (518, 5_544_444)] {
        let long = pool
            .leg(
                &LegReq {
                    walk_steps: Some(turns),
                    ..req
                },
                &chain,
                &CLOCK,
            )
            .unwrap();
        assert_eq!(long.compute_units, declared, "{turns} turns");
        assert_eq!(long.swap, leg.swap);
    }

    // The other way: the vaults swap places, and the arrays are the ones
    // upward.
    let up = pool
        .leg(&request(&pool, USDC_MINT, 1_000_000, 1), &chain, &CLOCK)
        .unwrap();
    let keys: Vec<Address> = up.swap.accounts.iter().map(|m| m.pubkey).collect();
    assert_eq!(
        keys[3..7],
        [
            trader_usdc,
            trader_sol,
            state.token_vault_1,
            state.token_vault_0
        ]
    );
    assert_eq!(keys[11..13], [USDC_MINT, WRAPPED_SOL_MINT]);
    assert_eq!(
        keys[13..],
        [
            array_key(-25_260),
            array_key(-25_200),
            array_key(-25_140),
            EXTENSION_KEY
        ]
    );
    // The minimum is the request's, to zero: one atom lowered by the
    // request's slippage is none, and none is what the leg writes. Each
    // way, at a slippage of the whole too; and one atom at no slippage
    // is one atom.
    assert_eq!(request(&pool, USDC_MINT, 1_000_000, 1).min_out(), 0);
    assert_eq!(up.swap.data[16..24], 0u64.to_le_bytes());
    for input in [USDC_MINT, WRAPPED_SOL_MINT] {
        let any_price = LegReq {
            slippage_bps: 10_000,
            ..request(&pool, input, 1_000_000, 123_456)
        };
        assert_eq!(any_price.min_out(), 0);
        let leg = pool.leg(&any_price, &chain, &CLOCK).unwrap();
        assert_eq!(leg.swap.data[16..24], 0u64.to_le_bytes(), "{input}");
        let an_atom = LegReq {
            slippage_bps: 0,
            ..request(&pool, input, 1_000_000, 1)
        };
        let leg = pool.leg(&an_atom, &chain, &CLOCK).unwrap();
        assert_eq!(leg.swap.data[16..24], 1u64.to_le_bytes(), "{input}");
    }
}

/// An exact-out leg pins the output: its first amount is the output
/// wanted, its second the most the trader gives, and it is sent verbatim.
#[test]
fn an_exact_out_swap_pins_the_output_and_caps_the_input() {
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    let req = LegReq {
        mode: Mode::ExactOut,
        slippage_bps: 250,
        ..request(&pool, WRAPPED_SOL_MINT, 1_000_000_000, 80_000_000)
    };
    let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
    assert_eq!(leg.swap.data[8..16], 80_000_000u64.to_le_bytes());
    assert_eq!(req.max_in(), 1_025_000_000);
    assert_eq!(leg.swap.data[16..24], 1_025_000_000u64.to_le_bytes());
    assert_eq!(leg.swap.data[24..40], [0u8; 16]);
    assert_eq!(leg.swap.data[40], 0);
    assert_eq!(leg.amount_in_at, None);

    // The same on a pool that takes its fee from one token, on both of
    // its sides: the side whose exact-out the module prices, and the side
    // it only builds, where the fee comes out of the output. The most the
    // leg lets the program take is the request's there too, never more.
    for mode in [1u8, 2] {
        let (chain, pool) = changed(|d| d[390] = mode);
        for (input, priced) in [(WRAPPED_SOL_MINT, mode == 1), (USDC_MINT, mode == 2)] {
            assert_eq!(
                pool.quotes_exact_out(&input),
                priced,
                "mode {mode}, {input}"
            );
            for (slippage_bps, most) in [(250, 1_025_000_000u64), (0, 1_000_000_000)] {
                let req = LegReq {
                    mode: Mode::ExactOut,
                    slippage_bps,
                    ..request(&pool, input, 1_000_000_000, 80_000_000)
                };
                assert_eq!(req.max_in(), most);
                let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
                assert_eq!(leg.swap.data[8..16], 80_000_000u64.to_le_bytes());
                assert_eq!(
                    leg.swap.data[16..24],
                    most.to_le_bytes(),
                    "mode {mode}, {input}, {slippage_bps} bps"
                );
                assert_eq!(leg.swap.data[40], 0);
                assert_eq!(leg.amount_in_at, None);
            }
        }
    }
}

/// A swap for another wallet pays that wallet's token account, which the
/// leg asks to exist; what is the trader's stays the trader's.
#[test]
fn a_swap_reaches_another_wallet() {
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    for (input, output) in [(WRAPPED_SOL_MINT, USDC_MINT), (USDC_MINT, WRAPPED_SOL_MINT)] {
        let theirs = LegReq {
            recipient: OTHER_WALLET,
            ..request(&pool, input, 1_000_000, 1_000)
        };
        let leg = pool.leg(&theirs, &chain, &CLOCK).unwrap();
        let their_account = pda::ata(&OTHER_WALLET, &TOKEN_PROGRAM, &output).unwrap();
        let own_output = pda::ata(&TRADER, &TOKEN_PROGRAM, &output).unwrap();
        let own_input = pda::ata(&TRADER, &TOKEN_PROGRAM, &input).unwrap();
        assert_eq!((leg.source, leg.destination), (own_input, their_account));
        assert_eq!(leg.swap.accounts[3].pubkey, own_input);
        assert_eq!(leg.swap.accounts[4].pubkey, their_account);
        assert!(leg.swap.accounts.iter().all(|m| m.pubkey != own_output));
        assert_eq!(
            leg.token_accounts
                .iter()
                .map(|t| (t.address, t.owner, t.mint))
                .collect::<Vec<_>>(),
            vec![
                (own_input, TRADER, input),
                (their_account, OTHER_WALLET, output)
            ]
        );
        let signers: Vec<Address> = leg
            .swap
            .accounts
            .iter()
            .filter(|m| m.is_signer)
            .map(|m| m.pubkey)
            .collect();
        assert_eq!(signers, vec![TRADER]);
    }
}

/// Each side of a leg is under its own mint's token program: the trader's
/// account of the input, the recipient's of the output, and what the leg
/// says of the two.
#[test]
fn a_leg_takes_each_side_under_its_own_token_program() {
    let chain = real_chain().with(
        USDC_MINT,
        TOKEN_2022_PROGRAM,
        &extended_mint(MINT_1, 26, &[0u8; 33]),
    );
    let pool = open(&chain, POOL_KEY);
    for (input, input_program, output, output_program) in [
        (
            WRAPPED_SOL_MINT,
            TOKEN_PROGRAM,
            USDC_MINT,
            TOKEN_2022_PROGRAM,
        ),
        (
            USDC_MINT,
            TOKEN_2022_PROGRAM,
            WRAPPED_SOL_MINT,
            TOKEN_PROGRAM,
        ),
    ] {
        let req = LegReq {
            recipient: OTHER_WALLET,
            ..request(&pool, input, 1_000_000, 1_000)
        };
        let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
        let source = pda::ata(&TRADER, &input_program, &input).unwrap();
        let destination = pda::ata(&OTHER_WALLET, &output_program, &output).unwrap();
        assert_eq!((leg.source, leg.destination), (source, destination));
        assert_eq!(
            (leg.input_token_program, leg.output_token_program),
            (input_program, output_program)
        );
        assert_eq!(leg.swap.accounts[3].pubkey, source);
        assert_eq!(leg.swap.accounts[4].pubkey, destination);
        assert_eq!(
            leg.token_accounts
                .iter()
                .map(|t| (t.address, t.owner, t.mint, t.token_program))
                .collect::<Vec<_>>(),
            vec![
                (source, TRADER, input, input_program),
                (destination, OTHER_WALLET, output, output_program)
            ]
        );
    }
}

/// The arrays a leg names are the ones the caller holds, in order, up to
/// the first it does not hold and to what the request allows, and the
/// bitmap extension after them; without the first array there is no leg,
/// and the account is named.
#[test]
fn a_leg_names_the_arrays_held_and_declines_without_the_first() {
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    let req = request(&pool, WRAPPED_SOL_MINT, 1_000_000, 1_000);
    let arrays = |chain: &Chain, req: &LegReq| {
        pool.leg(req, chain, &CLOCK).map(|leg| {
            leg.swap.accounts[13..]
                .iter()
                .map(|m| m.pubkey)
                .collect::<Vec<_>>()
        })
    };
    let (first, second, third) = (array_key(-25_260), array_key(-25_320), array_key(-25_380));
    assert_eq!(
        arrays(&chain, &req),
        Ok(vec![first, second, third, EXTENSION_KEY])
    );
    // A hole: the leg stops before it, whatever is held after.
    assert_eq!(
        arrays(&chain.clone().without(&second), &req),
        Ok(vec![first, EXTENSION_KEY])
    );
    assert_eq!(
        arrays(&chain.clone().knowing_absent(third), &req),
        Ok(vec![first, second, EXTENSION_KEY])
    );
    // An address somebody funded is not an array.
    assert_eq!(
        arrays(&chain.clone().with(second, key(0), &[]), &req),
        Ok(vec![first, EXTENSION_KEY])
    );
    // What the request allows.
    assert_eq!(
        arrays(
            &chain,
            &LegReq {
                walk: Walk(2),
                ..req
            }
        ),
        Ok(vec![first, second, EXTENSION_KEY])
    );
    // Without the first array there is no leg.
    assert_eq!(
        arrays(&chain.clone().without(&first), &req),
        Err(Decline::NotHeld(first))
    );
    assert_eq!(
        arrays(&chain.clone().knowing_absent(first), &req),
        Err(Decline::Absent(first))
    );
    // A request that lets the leg name none is told so: the pool has them.
    assert_eq!(
        arrays(
            &chain,
            &LegReq {
                walk: Walk(0),
                ..req
            }
        ),
        Err(Decline::Layout(
            "the request lets the leg name no tick array"
        ))
    );
    // Mints that are not the pool's, either way round.
    for (input, output) in [
        (key(99), USDC_MINT),
        (WRAPPED_SOL_MINT, key(99)),
        (USDC_MINT, USDC_MINT),
    ] {
        let odd = LegReq {
            input,
            output,
            ..req
        };
        assert!(matches!(arrays(&chain, &odd), Err(Decline::Layout(_))));
    }
}

/// **A leg names twenty tick arrays at most**, and a quote walks no
/// further: on a pool with twenty-five initialized arrays one way, the
/// twenty nearest the price, in the swap's order.
#[test]
fn a_leg_names_twenty_arrays_and_no_more() {
    assert_eq!(ARRAYS_MOST, 20);
    // The recorded pool with the arrays −421 (the price's own) to −445 in
    // its bitmap and no other: bits 3 to 27 of the second word.
    let (chain, pool) = changed(|d| {
        d[904..904 + 128].fill(0);
        d[912..920].copy_from_slice(&(((1u64 << 25) - 1) << 3).to_le_bytes());
    });
    let nearest: Vec<Address> = (0..25)
        .map(|k| program::tick_array(&POOL_KEY, -25_260 - 60 * k).unwrap())
        .collect();
    let mut chain = chain;
    for key in &nearest {
        chain = chain.with(*key, PROGRAM, &[]);
    }
    for (walk, most) in [
        (Walk::WIDEST, 20),
        (Walk(21), 20),
        (Walk(20), 20),
        (Walk(19), 19),
    ] {
        let reads = pool.reads(&WRAPPED_SOL_MINT, walk, &chain);
        assert_eq!(
            reads[..4],
            [CONFIG_KEY, WRAPPED_SOL_MINT, USDC_MINT, EXTENSION_KEY]
        );
        assert_eq!(reads[4..], nearest[..most], "{walk:?}");
        let leg = pool
            .leg(
                &LegReq {
                    walk,
                    ..request(&pool, WRAPPED_SOL_MINT, 1_000, 1)
                },
                &chain,
                &CLOCK,
            )
            .unwrap();
        let named: Vec<Address> = leg.swap.accounts[13..].iter().map(|m| m.pubkey).collect();
        assert_eq!(named[..most], nearest[..most], "{walk:?}");
        assert_eq!(named[most..], [EXTENSION_KEY], "{walk:?}");
    }
}

/// **The bitmap extension is named last, whatever the caller holds of
/// it**: there, known not to be on chain, at an address somebody sent
/// lamports to, or not held, the leg is the same instruction, byte for
/// byte, with the extension's address after the tick arrays and writable
/// as they are: a swap that empties an array past the pool's own bitmap
/// writes the extension. The program takes its own account as the
/// extension wherever it is named, and stops reading the accounts at an
/// address that holds none of its accounts: named anywhere before the
/// last array, an extension that is not on chain would hide the arrays
/// after it. An account as long as an extension under another owner is
/// no state of that address: no quote and no leg. Neither is an account
/// of the program's own of another length than an extension's.
#[test]
fn a_leg_names_the_extension_after_the_arrays_whatever_is_held_of_it() {
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    let arrays = [array_key(-25_260), array_key(-25_320), array_key(-25_380)];
    for (input, mode) in [
        (WRAPPED_SOL_MINT, Mode::ExactIn),
        (WRAPPED_SOL_MINT, Mode::ExactOut),
        (USDC_MINT, Mode::ExactIn),
        (USDC_MINT, Mode::ExactOut),
    ] {
        let req = LegReq {
            mode,
            ..request(&pool, input, 1_000_000, 1_000)
        };
        let held = pool.leg(&req, &chain, &CLOCK).unwrap();
        let named = &held.swap.accounts[13..];
        let last = named.last().unwrap();
        assert_eq!(
            (last.pubkey, last.is_signer, last.is_writable),
            (EXTENSION_KEY, false, true),
            "{input} {mode:?}"
        );
        // Every array before it is written by the swap.
        assert!(
            named[..named.len() - 1]
                .iter()
                .all(|meta| meta.is_writable && !meta.is_signer),
            "{input} {mode:?}"
        );
        // Once, and after every array.
        assert_eq!(
            named
                .iter()
                .filter(|meta| meta.pubkey == EXTENSION_KEY)
                .count(),
            1,
            "{input} {mode:?}"
        );
        assert!(named.len() >= 2, "{input} {mode:?}: an array before it");
        if input == WRAPPED_SOL_MINT {
            let keys: Vec<Address> = named.iter().map(|meta| meta.pubkey).collect();
            assert_eq!(keys[..3], arrays, "{mode:?}");
            assert_eq!(keys.len(), 4, "{mode:?}");
        }
        for (what, other) in [
            ("known absent", chain.clone().knowing_absent(EXTENSION_KEY)),
            ("funded", chain.clone().with(EXTENSION_KEY, key(0), &[])),
            ("not held", chain.clone().without(&EXTENSION_KEY)),
        ] {
            assert_eq!(
                pool.leg(&req, &other, &CLOCK).as_ref(),
                Ok(&held),
                "{input} {mode:?}: the extension {what}"
            );
        }
        // An account as long as an extension under another owner: the
        // program takes it for the extension, and refuses its owner.
        let not_a_state =
            "the address of the pool's bitmap extension holds another owner's account";
        for owner in [key(0), SYSTEM_PROGRAM, TOKEN_PROGRAM] {
            for data in [EXTENSION.to_vec(), vec![0u8; EXTENSION.len()]] {
                let others = chain.clone().with(EXTENSION_KEY, owner, &data);
                assert_eq!(
                    pool.leg(&req, &others, &CLOCK),
                    Err(Decline::Layout(not_a_state)),
                    "{input} {mode:?}: {owner}"
                );
                assert_eq!(
                    pool.quote(&query(&others, input, 1_000_000, mode)),
                    Err(Refusal::Degenerate(not_a_state)),
                    "{input} {mode:?}: {owner}"
                );
            }
            // Of any other length it is no extension, as lamports there
            // are none: the same leg.
            for len in [1, 8, EXTENSION.len() - 1, EXTENSION.len() + 1] {
                let others = chain.clone().with(EXTENSION_KEY, owner, &vec![0u8; len]);
                assert_eq!(
                    pool.leg(&req, &others, &CLOCK).as_ref(),
                    Ok(&held),
                    "{input} {mode:?}: {owner}, {len} bytes"
                );
            }
        }
        // The program's own account there is the extension at an
        // extension's length, to the byte: the recorded one a byte
        // longer, or a byte shorter, does not read as one.
        assert_eq!(EXTENSION.len(), 1_832);
        let does_not_read = "the pool's bitmap extension does not read";
        let mut longer = EXTENSION.to_vec();
        longer.push(0);
        for data in [&longer[..], &EXTENSION[..EXTENSION.len() - 1]] {
            let own = chain.clone().with(EXTENSION_KEY, PROGRAM, data);
            assert_eq!(
                pool.leg(&req, &own, &CLOCK),
                Err(Decline::Layout(does_not_read)),
                "{input} {mode:?}: {} bytes",
                data.len()
            );
            assert_eq!(
                pool.quote(&query(&own, input, 1_000_000, mode)),
                Err(Refusal::Degenerate(does_not_read)),
                "{input} {mode:?}: {} bytes",
                data.len()
            );
        }
        let whole = chain.clone().with(EXTENSION_KEY, PROGRAM, EXTENSION);
        assert_eq!(pool.leg(&req, &whole, &CLOCK).as_ref(), Ok(&held));
    }
}

/// The bitmap extension is asked for only while the leg can name more
/// arrays: a walk that ends at the leg's last array has no depth, whatever
/// the extension would say.
#[test]
fn the_extension_matters_only_while_the_leg_can_name_more() {
    // The recorded pool with nothing in its own bitmap but its three
    // recorded arrays downward: the arrays −423, −422 and −421, bits 25 to
    // 27 of the second word.
    let (chain, pool) = changed(|d| {
        d[904..904 + 128].fill(0);
        d[912..920].copy_from_slice(&(0b111u64 << 25).to_le_bytes());
    });
    let chain = chain.without(&EXTENSION_KEY);
    let down = |lamports: u64, walk: Walk| {
        pool.quote(&Query {
            walk,
            ..query(&chain, WRAPPED_SOL_MINT, lamports, Mode::ExactIn)
        })
        .map(|q| q.walk_steps.unwrap())
    };
    assert_eq!(
        pool.reads(&WRAPPED_SOL_MINT, Walk::WIDEST, &chain),
        vec![
            CONFIG_KEY,
            WRAPPED_SOL_MINT,
            USDC_MINT,
            EXTENSION_KEY,
            array_key(-25_260),
            array_key(-25_320),
            array_key(-25_380)
        ]
    );
    assert_eq!(down(1_000_000_000_000, Walk(3)), Ok(84));
    assert_eq!(down(1_000_000_000_000, Walk::WIDEST), Ok(84));
    let huge = 50_000_000_000_000;
    assert_eq!(down(huge, Walk(3)), Err(Refusal::NoDepth));
    assert_eq!(down(huge, Walk(2)), Err(Refusal::NoDepth));
    assert_eq!(down(huge, Walk(4)), Err(Refusal::NotHeld(EXTENSION_KEY)));
    assert_eq!(
        down(huge, Walk::WIDEST),
        Err(Refusal::NotHeld(EXTENSION_KEY))
    );
}

/// **A pool priced past its own bitmap has a bitmap extension**: the array
/// its price is in has its bit there. Not held, the extension is named.
/// Known not to be on chain, the pool is not a state of the program, and
/// nothing of its own bitmap is walked in its place. One array nearer, the
/// pool's own bitmap is all the walk needs.
#[test]
fn a_pool_priced_past_its_own_bitmap_has_an_extension() {
    let at_tick = |tick: i32| {
        changed(|d| {
            d[253..269].copy_from_slice(&sqrt_price_at_tick(tick).unwrap().to_le_bytes());
            d[269..273].copy_from_slice(&tick.to_le_bytes());
        })
    };
    let no_extension = "the pool is priced past its own bitmap and has no bitmap extension";
    // One tick apart, arrays of sixty: the pool's own bitmap ends with the
    // arrays 511 and −512.
    for (tick, past) in [
        (30_720, true),
        (30_719, false),
        (-30_721, true),
        (-30_720, false),
    ] {
        let (chain, pool) = at_tick(tick);
        for input in [WRAPPED_SOL_MINT, USDC_MINT] {
            let quote = |chain: &Chain| pool.quote(&query(chain, input, 1_000_000, Mode::ExactIn));
            let leg = |chain: &Chain| {
                pool.leg(&request(&pool, input, 1_000_000, 1), chain, &CLOCK)
                    .map(|_| ())
            };
            let absent = chain.clone().knowing_absent(EXTENSION_KEY);
            let funded = chain.clone().with(EXTENSION_KEY, key(0), &[]);
            let not_held = chain.clone().without(&EXTENSION_KEY);
            if past {
                for chain in [&absent, &funded] {
                    assert_eq!(
                        quote(chain),
                        Err(Refusal::Degenerate(no_extension)),
                        "{tick}"
                    );
                    assert_eq!(leg(chain), Err(Decline::Layout(no_extension)), "{tick}");
                    assert_eq!(
                        pool.reads(&input, Walk::WIDEST, chain),
                        vec![CONFIG_KEY, WRAPPED_SOL_MINT, USDC_MINT, EXTENSION_KEY],
                        "{tick}"
                    );
                }
                assert_eq!(
                    quote(&not_held),
                    Err(Refusal::NotHeld(EXTENSION_KEY)),
                    "{tick}"
                );
                assert_eq!(
                    leg(&not_held),
                    Err(Decline::NotHeld(EXTENSION_KEY)),
                    "{tick}"
                );
            } else {
                for chain in [&absent, &funded, &not_held] {
                    assert!(
                        !matches!(quote(chain), Err(Refusal::Degenerate(_))),
                        "{tick}: {:?}",
                        quote(chain)
                    );
                    assert!(
                        !matches!(
                            leg(chain),
                            Err(Decline::Layout(why)) if why == no_extension
                        ),
                        "{tick}"
                    );
                }
            }
        }
    }
}

/// A pool with no array at all in a direction: nothing to walk, and no
/// leg. With the bitmap extension not held the answer is its name: it
/// could say there is one.
#[test]
fn a_pool_with_no_array_that_way_has_no_depth_and_no_leg() {
    // The recorded pool with its own bitmap emptied (sixteen words from
    // 904), and an extension that names no array either.
    let (chain, pool) = changed(|d| d[904..904 + 128].fill(0));
    let mut empty = EXTENSION.to_vec();
    empty[40..].fill(0);
    let chain = chain.with(EXTENSION_KEY, PROGRAM, &empty);
    let ask = |chain: &Chain| pool.quote(&query(chain, WRAPPED_SOL_MINT, 1_000, Mode::ExactIn));
    let leg = |chain: &Chain| {
        pool.leg(&request(&pool, WRAPPED_SOL_MINT, 1_000, 1), chain, &CLOCK)
            .map(|_| ())
    };
    assert_eq!(ask(&chain), Err(Refusal::NoDepth));
    assert!(matches!(leg(&chain), Err(Decline::Layout(_))));
    let absent = chain.clone().knowing_absent(EXTENSION_KEY);
    assert_eq!(ask(&absent), Err(Refusal::NoDepth));
    assert!(matches!(leg(&absent), Err(Decline::Layout(_))));
    let not_held = chain.clone().without(&EXTENSION_KEY);
    assert_eq!(ask(&not_held), Err(Refusal::NotHeld(EXTENSION_KEY)));
    assert_eq!(leg(&not_held), Err(Decline::NotHeld(EXTENSION_KEY)));
    assert_eq!(
        pool.reads(&WRAPPED_SOL_MINT, Walk::WIDEST, &not_held),
        vec![CONFIG_KEY, WRAPPED_SOL_MINT, USDC_MINT, EXTENSION_KEY]
    );
    // The pool's real extension names arrays far below its own bitmap:
    // with it, the walk goes on to the first of them, which is not held.
    let far = real_chain().with(POOL_KEY, PROGRAM, &{
        let mut d = POOL.to_vec();
        d[904..904 + 128].fill(0);
        d
    });
    let reads = pool.reads(&WRAPPED_SOL_MINT, Walk::WIDEST, &far);
    assert!(reads.len() > 4);
    assert_eq!(ask(&far), Err(Refusal::NotHeld(reads[4])));
    assert_eq!(leg(&far), Err(Decline::NotHeld(reads[4])));
    // The discriminators of the accounts are the program's.
    assert_eq!(POOL[..8], account::POOL_STATE);
    assert_eq!(AMM_CONFIG[..8], account::AMM_CONFIG);
    assert_eq!(EXTENSION[..8], account::TICK_ARRAY_BITMAP_EXTENSION);
    assert_eq!(ARRAYS[0].2[..8], account::TICK_ARRAY_STATE);
}

/// The recorded pool priced at `tick`, with every array of its own bitmap
/// initialized when `dense`.
fn priced(tick: i32, dense: bool) -> Vec<u8> {
    let mut d = POOL.to_vec();
    let on_scale = tick.clamp(MIN_TICK, MAX_TICK - 1);
    d[253..269].copy_from_slice(&sqrt_price_at_tick(on_scale).unwrap().to_le_bytes());
    d[269..273].copy_from_slice(&tick.to_le_bytes());
    if dense {
        d[904..904 + 128].fill(0xff);
    }
    d
}

/// Everything a pool answers: the reads and the leg of three walks each
/// way, and three quotes each way.
fn all_answers(pool: &Arc<dyn Pool>, chain: &Chain) -> String {
    let mut out = String::new();
    for input in [WRAPPED_SOL_MINT, USDC_MINT] {
        for walk in [Walk::WIDEST, Walk(3), Walk(0)] {
            out += &format!("{:?}", pool.reads(&input, walk, chain));
            let req = LegReq {
                walk,
                ..request(pool, input, 1_000, 1)
            };
            out += &format!("{:?}", pool.leg(&req, chain, &CLOCK));
        }
        for amount in [1_000u64, 1_000_000_000, 50_000_000_000_000] {
            out += &format!(
                "{:?}",
                pool.quote(&query(chain, input, amount, Mode::ExactIn))
            );
        }
    }
    out
}

/// **A pool followed write by write answers as one opened from nothing, at
/// every state**: along 64 prices, by steps of up to ten arrays either
/// way, then at the edges of the pool's own bitmap, at the ends of the
/// scale and past them. The pool it was opened from goes on answering its
/// own state. Following the pool derives a sixth of the addresses that
/// opening it from nothing at each state does, most of them at the far
/// jumps.
#[test]
fn a_pool_followed_along_a_moving_price_answers_as_one_opened_from_nothing() {
    use dad_token::pda::count::derived;
    let mut derivations = Vec::new();
    for dense in [false, true] {
        let mut ticks: Vec<i32> = vec![
            -25_241, -25_181, -25_121, -25_001, -24_941, -24_641, -25_241,
        ];
        let mut state = 0x1234_5678_u64;
        let mut tick = -25_241i32;
        for _ in 0..40 {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            let step = ((state >> 33) % 1_201) as i32 - 600;
            tick = (tick + step).clamp(-30_000, 30_000);
            ticks.push(tick);
        }
        ticks.extend([
            0,
            -1,
            59,
            60,
            30_719,
            30_720,
            -30_720,
            -30_721,
            200_000,
            443_635,
            443_636,
            -443_636,
            443_637,
            -443_637,
            i32::MAX,
            i32::MIN,
            -25_241,
        ]);
        assert_eq!(ticks.len(), 64);
        let mut held_chain = real_chain().with(POOL_KEY, PROGRAM, &priced(ticks[0], dense));
        let mut held = open(&held_chain, POOL_KEY);
        let (mut followed, mut opened) = (0u64, 0u64);
        for (n, tick) in ticks.iter().enumerate() {
            let chain = real_chain().with(POOL_KEY, PROGRAM, &priced(*tick, dense));
            let walks = |pool: &Arc<dyn Pool>| {
                for input in [WRAPPED_SOL_MINT, USDC_MINT] {
                    pool.reads(&input, Walk::WIDEST, &chain);
                    let _ = pool.quote(&query(&chain, input, 1_000_000_000, Mode::ExactIn));
                }
            };
            let before = derived();
            let again = held.reopen(&chain).unwrap().unwrap();
            walks(&again);
            let between = derived();
            let fresh = open(&chain, POOL_KEY);
            walks(&fresh);
            followed += between - before;
            opened += derived() - between;
            assert_eq!(
                all_answers(&again, &chain),
                all_answers(&fresh, &chain),
                "dense {dense}, step {n}, tick {tick}"
            );
            // The pool it was opened from still answers its own state.
            assert_eq!(
                all_answers(&held, &held_chain),
                all_answers(&open(&held_chain, POOL_KEY), &held_chain),
                "dense {dense}, step {n}: the pool before"
            );
            held = again;
            held_chain = chain;
        }
        derivations.push((followed, opened));
    }
    assert_eq!(
        derivations,
        [(420, 2_294), (311, 2_310)],
        "addresses derived by the pool followed and by pools opened from nothing: the recorded \
         bitmap, then every array initialized"
    );
}

/// **An account that reads with another tick spacing starts the kept
/// addresses over.** An array's index names another array under another
/// spacing: the pool opened again names the arrays of the new one, as a
/// pool opened from nothing does, and the pool it was opened from goes on
/// naming its own. The program does not rewrite a pool's spacing; what is
/// kept does not rest on that.
#[test]
fn a_pool_opened_again_at_another_tick_spacing_keeps_no_address() {
    // At tick 100, with the arrays of index 0 to 4 initialized.
    let write = |spacing: u16| {
        let mut d = POOL.to_vec();
        d[235..237].copy_from_slice(&spacing.to_le_bytes());
        d[253..269].copy_from_slice(&sqrt_price_at_tick(100).unwrap().to_le_bytes());
        d[269..273].copy_from_slice(&100i32.to_le_bytes());
        d[904..904 + 128].fill(0);
        d[904 + 64..904 + 72].copy_from_slice(&0b11111u64.to_le_bytes());
        d
    };
    let arrays = |ticks: &[i32]| -> Vec<Address> {
        ticks
            .iter()
            .map(|tick| program::tick_array(&POOL_KEY, *tick).unwrap())
            .collect()
    };
    let chain_1 = real_chain().with(POOL_KEY, PROGRAM, &write(1));
    let chain_2 = real_chain().with(POOL_KEY, PROGRAM, &write(2));
    let first = open(&chain_1, POOL_KEY);
    let walked = first.reads(&USDC_MINT, Walk::WIDEST, &chain_1);
    // After the fee config, the two mints and the bitmap extension, the
    // arrays of the pool's own bitmap; the extension's come after them.
    assert_eq!(walked[4..8], arrays(&[60, 120, 180, 240]));
    let again = first.reopen(&chain_2).unwrap().unwrap();
    let named = again.reads(&USDC_MINT, Walk::WIDEST, &chain_2);
    assert_eq!(named[4..9], arrays(&[0, 120, 240, 360, 480]));
    assert_eq!(
        all_answers(&again, &chain_2),
        all_answers(&open(&chain_2, POOL_KEY), &chain_2)
    );
    // The pool it was opened from, after the new one walked.
    assert_eq!(first.reads(&USDC_MINT, Walk::WIDEST, &chain_1), walked);
    // And back: the first spacing's arrays are not the second's.
    let back = again.reopen(&chain_1).unwrap().unwrap();
    assert_eq!(back.reads(&USDC_MINT, Walk::WIDEST, &chain_1), walked);
}

// --- the spot price ------------------------------------------------------------------

/// The amounts the pool is asked for at its spot rate: from an atom to
/// more than a balance holds twice.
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

/// The recorded pool's liquidity in range and its price.
const LIQUIDITY: u128 = 85_000_065_988_628;
const SQRT_PRICE: u128 = 5_222_167_982_106_070_735;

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

/// The recorded pool with its liquidity in range written to nothing, and
/// the two initialized ticks either side of its price written as the
/// edges of positions of `depth` that begin there, each with `orders`
/// resting on it: the pool's own tick, −25,241, which a swap down meets
/// first, and the next up, −25,240.
fn emptied(depth: i128, orders: u64) -> (Chain, Arc<dyn Pool>) {
    let (start, at, bytes) = ARRAYS[2];
    let mut array = bytes.to_vec();
    for (tick, net) in [(-25_241, -depth), (-25_240, depth)] {
        let slot = 44 + (tick - start) as usize * 168;
        array[slot + 4..slot + 20].copy_from_slice(&net.to_le_bytes());
        array[slot + 124..slot + 132].copy_from_slice(&orders.to_le_bytes());
        array[slot + 132..slot + 140].fill(0);
    }
    let mut pool = POOL.to_vec();
    pool[237..253].fill(0);
    let chain =
        real_chain()
            .with(POOL_KEY, PROGRAM, &pool)
            .with(at.parse().unwrap(), PROGRAM, &array);
    let opened = open(&chain, POOL_KEY);
    (chain, opened)
}

/// **What an amount is worth before a swap moves the pool is the square
/// of the pool's `√P` at the config's rate**, on the recorded pool, each
/// way: the ladder is held to the contract's page ([`check::spot`]), and
/// the answers are worked by hand, in whole numbers, from the pool's
/// price of 5,222,167,982,106,070,735 in Q64.64 and the config's 400
/// millionths. A SOL is worth 80.110323 USDC there, and is quoted
/// 80.110055: the swap moved the price.
#[test]
fn the_spot_answer_is_the_square_of_the_pools_price_at_the_configs_rate() {
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    let state = PoolState::decode(POOL).unwrap();
    assert_eq!((state.liquidity, state.sqrt_price), (LIQUIDITY, SQRT_PRICE));
    let mut total = (0, 0, 0);
    for input in [WRAPPED_SOL_MINT, USDC_MINT] {
        let held = check::spot(&*pool, &input, &SPOT_LADDER, Walk::WIDEST, &chain, &CLOCK)
            .unwrap_or_else(|why| panic!("{input}: {why}"));
        assert_eq!((held.answered, held.refused), (11, 0));
        assert!(held.nearest_ppm.is_some_and(|ppm| ppm <= 5), "{held:?}");
        total = (total.0 + held.quoted, total.1 + held.pinned, total.2 + 1);
    }
    assert_eq!(total, (14, 17, 2), "quotes held, pinned quotes held");
    // `amount · √P² · 999,600 / (2¹²⁸ · 10⁶)` and its inverse, by hand.
    let sol = 1_000_000_000;
    assert_eq!(
        at_spot(&pool, &chain, WRAPPED_SOL_MINT, sol, Mode::ExactIn),
        Ok(80_110_323)
    );
    assert_eq!(
        pool.quote(&query(&chain, WRAPPED_SOL_MINT, sol, Mode::ExactIn))
            .map(|quoted| quoted.amount),
        Ok(80_110_055)
    );
    assert_eq!(
        at_spot(&pool, &chain, USDC_MINT, 100_000_000, Mode::ExactIn),
        Ok(1_247_280_168)
    );
    assert_eq!(
        pool.quote(&query(&chain, USDC_MINT, 100_000_000, Mode::ExactIn))
            .map(|quoted| quoted.amount),
        Ok(1_247_274_986)
    );
    // What an output costs: 80 USDC, and a SOL.
    assert_eq!(
        at_spot(&pool, &chain, WRAPPED_SOL_MINT, 80_000_000, Mode::ExactOut),
        Ok(998_622_872)
    );
    assert_eq!(
        pool.quote(&query(&chain, WRAPPED_SOL_MINT, 80_000_000, Mode::ExactOut))
            .map(|quoted| quoted.amount),
        Ok(998_626_194)
    );
    assert_eq!(
        at_spot(&pool, &chain, USDC_MINT, sol, Mode::ExactOut),
        Ok(80_174_448)
    );
    // The rate is the config's as the caller holds it now: at 2,500
    // millionths a SOL is worth less.
    let mut dearer = AMM_CONFIG.to_vec();
    dearer[47..51].copy_from_slice(&2_500u32.to_le_bytes());
    let dearer = chain.clone().with(CONFIG_KEY, PROGRAM, &dearer);
    assert_eq!(
        at_spot(&pool, &dearer, WRAPPED_SOL_MINT, sol, Mode::ExactIn),
        Ok(79_942_024)
    );
    // Where the pool takes its fee from the output a pinned swap is not
    // priced, and an output has its cost all the same: the same one.
    let (on_token_1, fee_pool) = changed(|d| d[390] = 2);
    assert!(matches!(
        fee_pool.quote(&query(
            &on_token_1,
            WRAPPED_SOL_MINT,
            80_000_000,
            Mode::ExactOut
        )),
        Err(Refusal::Unsupported(_))
    ));
    for (input, amount, mode) in [
        (WRAPPED_SOL_MINT, 80_000_000, Mode::ExactOut),
        (WRAPPED_SOL_MINT, sol, Mode::ExactIn),
        (USDC_MINT, sol, Mode::ExactOut),
        (USDC_MINT, 100_000_000, Mode::ExactIn),
    ] {
        assert_eq!(
            at_spot(&fee_pool, &on_token_1, input, amount, mode),
            at_spot(&pool, &chain, input, amount, mode),
            "{input} {mode:?}"
        );
    }
}

/// **A small swap is paid the spot rate**: a millionth of what the range
/// the price is in holds of the token that goes in (`L · 2⁶⁴ / √P` of
/// token 0, `L · √P / 2⁶⁴` of token 1) is quoted the spot answer less a
/// millionth of it and the atoms of a turn, and no less. The atoms: what
/// an atom of the input is worth (the fee leaves a whole number), what a
/// unit of `√P` is worth in the output (the price lands on one), and two
/// of the output.
#[test]
fn a_swap_small_against_the_range_is_paid_the_spot_rate() {
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    let q64 = 1u128 << 64;
    let (token_0, token_1) = (LIQUIDITY * q64 / SQRT_PRICE, LIQUIDITY * SQRT_PRICE / q64);
    assert_eq!(
        (token_0, token_1),
        (300_253_547_743_649, 24_063_033_633_959)
    );
    for (input, held, atoms) in [
        // A lamport is worth under an atom of USDC, and a unit of √P
        // under one too.
        (WRAPPED_SOL_MINT, token_0, 1 + 1 + 2),
        // An atom of USDC is worth thirteen lamports, and a unit of √P
        // `L · 2⁶⁴ / √P²`, under one.
        (USDC_MINT, token_1, 13 + 1 + 2),
    ] {
        let amount = u64::try_from(held / 1_000_000).unwrap();
        let quoted = pool
            .quote(&query(&chain, input, amount, Mode::ExactIn))
            .unwrap();
        assert_eq!(quoted.walk_steps, Some(1));
        let worth = at_spot(&pool, &chain, input, amount, Mode::ExactIn).unwrap();
        let bound = worth.div_ceil(1_000_000) + atoms;
        assert!(
            quoted.amount <= worth && worth - quoted.amount <= bound,
            "{amount} of {input} is quoted {} and worth {worth}",
            quoted.amount
        );
        assert!(bound * 500_000 < worth, "a bound that says something");
    }
}

/// **With no liquidity at the pool's price, an amount is worth what the
/// next range pays, or the orders the walk meets first**: not what the
/// price the account stores would. The pool's liquidity in range is
/// written to nothing and the next initialized tick each way is written
/// as the edge of a position that begins there: the answer is the square
/// of that tick's `√P`, each way, and a small swap is quoted it. With
/// orders written on the ticks, the answer is the orders' price.
#[test]
fn with_no_liquidity_at_the_price_the_spot_answer_is_the_next_ranges() {
    use dad_venue_raydium_clmm::price::Next;
    let (chain, pool) = emptied(50_000_000_000_000, 0);
    let (below, above) = (
        sqrt_price_at_tick(-25_241).unwrap(),
        sqrt_price_at_tick(-25_240).unwrap(),
    );
    assert!(below < SQRT_PRICE && SQRT_PRICE < above);
    let amount = 10_000_000;
    for (input, zero_for_one, edge) in [(WRAPPED_SOL_MINT, true, below), (USDC_MINT, false, above)]
    {
        let next = Next::Range {
            sqrt_price: edge,
            rate: 400,
        };
        let stored = Next::Range {
            sqrt_price: SQRT_PRICE,
            rate: 400,
        };
        for (mode, exact_in) in [(Mode::ExactIn, true), (Mode::ExactOut, false)] {
            let answer = at_spot(&pool, &chain, input, amount, mode).unwrap();
            assert_eq!(Some(answer), next.at(amount, zero_for_one, exact_in));
            assert_ne!(Some(answer), stored.at(amount, zero_for_one, exact_in));
        }
        // The stored price would say the amount is worth more than any
        // swap is paid: it is inside the tick, where nothing trades.
        let worth = at_spot(&pool, &chain, input, amount, Mode::ExactIn).unwrap();
        let at_stored = stored.at(amount, zero_for_one, true).unwrap();
        assert!(at_stored > worth, "{at_stored} {worth}");
        let quoted = pool
            .quote(&query(&chain, input, amount, Mode::ExactIn))
            .unwrap();
        assert_eq!(quoted.walk_steps, Some(2), "the jump, and the turn");
        assert!(
            quoted.amount <= worth && (worth - quoted.amount) * 100_000 < worth,
            "{} {worth}",
            quoted.amount
        );
        let held = check::spot(
            &*pool,
            &input,
            &SPOT_LADDER[..7],
            Walk::WIDEST,
            &chain,
            &CLOCK,
        )
        .unwrap_or_else(|why| panic!("{input}: {why}"));
        assert_eq!(held.answered, 7);
    }
    // Orders resting on those ticks are met first: at the tick's price in
    // Q64.64, rounded down for token 0 in and up for token 1 in.
    let (chain, pool) = emptied(50_000_000_000_000, 7_000_000_000);
    for (input, zero_for_one, edge) in [(WRAPPED_SOL_MINT, true, below), (USDC_MINT, false, above)]
    {
        let square = edge * edge;
        let price = if zero_for_one {
            square >> 64
        } else {
            square.div_ceil(1 << 64)
        };
        let next = Next::Orders { price, rate: 400 };
        for (mode, exact_in) in [(Mode::ExactIn, true), (Mode::ExactOut, false)] {
            assert_eq!(
                at_spot(&pool, &chain, input, amount, mode).ok(),
                next.at(amount, zero_for_one, exact_in),
                "{input} {mode:?}"
            );
        }
        let worth = at_spot(&pool, &chain, input, amount, Mode::ExactIn).unwrap();
        let quoted = pool
            .quote(&query(&chain, input, amount, Mode::ExactIn))
            .unwrap();
        assert!(
            quoted.amount <= worth && worth - quoted.amount <= 16,
            "{} {worth}",
            quoted.amount
        );
    }
    // Nothing in range and nothing ahead in the arrays the walk has: no
    // depth, as for every quote.
    let (chain, pool) = emptied(50_000_000_000_000, 0);
    for input in [WRAPPED_SOL_MINT, USDC_MINT] {
        let narrow = Query {
            walk: Walk(0),
            ..query(&chain, input, amount, Mode::ExactIn)
        };
        assert_eq!(pool.at_spot(&narrow), Err(Refusal::NoDepth));
        assert_eq!(pool.quote(&narrow), Err(Refusal::NoDepth));
    }
}

/// **With nothing in the whole array the price is in, the next atom trades
/// in the next array, and the answer is there.** The pool's liquidity in
/// range is written to nothing, every tick of the array of its price is
/// written uninitialized, and the first tick of the next array each way
/// is written as the edge of a position that begins there: tick −25,261
/// down, the last of its array, and tick −25,200 up, the first of its
/// own. The answer is the square of that tick's `√P`, each way and each
/// mode, a small swap is quoted it, and the ladder is held to the
/// contract's page. A walk that stopped at the first array would find
/// nothing.
#[test]
fn with_an_empty_array_at_the_price_the_spot_answer_is_in_the_next_array() {
    use dad_venue_raydium_clmm::price::Next;
    let depth = 50_000_000_000_000i128;
    let mut chain = real_chain();
    let mut pool = POOL.to_vec();
    pool[237..253].fill(0);
    chain = chain.with(POOL_KEY, PROGRAM, &pool);
    // The array of the price, with no tick of its own.
    let (start, at, bytes) = ARRAYS[2];
    assert_eq!(start, -25_260);
    let mut array = bytes.to_vec();
    for position in 0..60 {
        let slot = 44 + position * 168;
        array[slot + 4..slot + 36].fill(0);
        array[slot + 124..slot + 140].fill(0);
    }
    chain = chain.with(at.parse().unwrap(), PROGRAM, &array);
    // The next array each way, with the edge of a position on its first
    // tick that way.
    for ((start, at, bytes), tick, net) in
        [(ARRAYS[3], -25_261, -depth), (ARRAYS[1], -25_200, depth)]
    {
        let mut array = bytes.to_vec();
        let slot = 44 + (tick - start) as usize * 168;
        array[slot + 4..slot + 20].copy_from_slice(&net.to_le_bytes());
        array[slot + 20..slot + 36].copy_from_slice(&(depth as u128).to_le_bytes());
        array[slot + 124..slot + 140].fill(0);
        chain = chain.with(at.parse().unwrap(), PROGRAM, &array);
    }
    let pool = open(&chain, POOL_KEY);
    let amount = 10_000_000;
    for (input, zero_for_one, tick) in [
        (WRAPPED_SOL_MINT, true, -25_261),
        (USDC_MINT, false, -25_200),
    ] {
        let next = Next::Range {
            sqrt_price: sqrt_price_at_tick(tick).unwrap(),
            rate: 400,
        };
        for (mode, exact_in) in [(Mode::ExactIn, true), (Mode::ExactOut, false)] {
            assert_eq!(
                at_spot(&pool, &chain, input, amount, mode).ok(),
                next.at(amount, zero_for_one, exact_in),
                "{input}, {mode:?}"
            );
        }
        let worth = at_spot(&pool, &chain, input, amount, Mode::ExactIn).unwrap();
        let quoted = pool
            .quote(&query(&chain, input, amount, Mode::ExactIn))
            .unwrap();
        assert!(
            quoted.amount <= worth && (worth - quoted.amount) * 100_000 < worth,
            "{} {worth}",
            quoted.amount
        );
        let held = check::spot(
            &*pool,
            &input,
            &SPOT_LADDER[..7],
            Walk::WIDEST,
            &chain,
            &CLOCK,
        )
        .unwrap_or_else(|why| panic!("{input}: {why}"));
        assert_eq!(held.answered, 7);
        // With one array the walk has nothing: no quote, and no answer.
        let one = Query {
            walk: Walk(1),
            ..query(&chain, input, amount, Mode::ExactIn)
        };
        assert_eq!(pool.at_spot(&one).err(), pool.quote(&one).err());
        assert!(pool.at_spot(&one).is_err());
    }
}

/// **A mint that withholds a Token-2022 transfer fee is priced as
/// `swap_v2` moves it**: USDC under Token-2022 at 100 basis points with no
/// cap. Of an exact input of USDC, the pool swaps what is left once the
/// mint took its fee; of an exact input of SOL, the trader receives what
/// the mint leaves of what the pool sends. Of an exact output of USDC, the
/// pool sends what leaves the amount; of one of SOL, the trader sends what
/// leaves the pool its cost. Each against the same pool whose USDC
/// withholds nothing.
///
/// Red (the module refusing a mint that withholds): no quote.
#[test]
fn a_mint_that_withholds_is_priced_as_the_program_moves_it() {
    use dad_token::TransferFee;
    let fee = TransferFee {
        epoch: 0,
        maximum_fee: u64::MAX,
        transfer_fee_basis_points: 100,
    };
    let taxed = extended_mint(MINT_1, 1, &{
        let mut bytes = vec![0u8; 72];
        for _ in 0..2 {
            bytes.extend_from_slice(&0u64.to_le_bytes());
            bytes.extend_from_slice(&u64::MAX.to_le_bytes());
            bytes.extend_from_slice(&100u16.to_le_bytes());
        }
        bytes
    });
    // The same mint under Token-2022 that withholds nothing: the pool the
    // fee is measured against.
    let plain_mint = extended_mint(MINT_1, 1, &{
        let mut bytes = vec![0u8; 72];
        for _ in 0..2 {
            bytes.extend_from_slice(&0u64.to_le_bytes());
            bytes.extend_from_slice(&0u64.to_le_bytes());
            bytes.extend_from_slice(&0u16.to_le_bytes());
        }
        bytes
    });
    let chain = real_chain().with(USDC_MINT, TOKEN_2022_PROGRAM, &taxed);
    let bare = real_chain().with(USDC_MINT, TOKEN_2022_PROGRAM, &plain_mint);
    let (pool, plain) = (open(&chain, POOL_KEY), open(&bare, POOL_KEY));
    let quote = |pool: &Arc<dyn Pool>, held: &Chain, input, amount, mode| {
        pool.quote(&query(held, input, amount, mode))
            .unwrap_or_else(|why| panic!("{input} {amount} {mode:?}: {why:?}"))
            .amount
    };
    let after = |amount: u64| amount - fee.fee(amount).unwrap();
    let sent = |amount: u64| amount + fee.fee(fee.pre_fee_amount(amount).unwrap()).unwrap();
    for amount in [10_000u64, 1_000_000, 50_000_000] {
        // Exact in: USDC in, then SOL in.
        assert_eq!(
            quote(&pool, &chain, USDC_MINT, amount, Mode::ExactIn),
            quote(&plain, &bare, USDC_MINT, after(amount), Mode::ExactIn),
            "USDC in, {amount}"
        );
        assert_eq!(
            quote(&pool, &chain, WRAPPED_SOL_MINT, amount, Mode::ExactIn),
            after(quote(
                &plain,
                &bare,
                WRAPPED_SOL_MINT,
                amount,
                Mode::ExactIn
            )),
            "SOL in, {amount}"
        );
        // Exact out: USDC out, then SOL out.
        assert_eq!(
            quote(&pool, &chain, WRAPPED_SOL_MINT, amount, Mode::ExactOut),
            quote(
                &plain,
                &bare,
                WRAPPED_SOL_MINT,
                sent(amount),
                Mode::ExactOut
            ),
            "USDC out, {amount}"
        );
        assert_eq!(
            quote(&pool, &chain, USDC_MINT, amount, Mode::ExactOut),
            sent(quote(&plain, &bare, USDC_MINT, amount, Mode::ExactOut)),
            "SOL out, {amount}"
        );
        // The spot answer of an exact input takes the fee the same way.
        let spot = |pool: &Arc<dyn Pool>, held: &Chain, input| {
            at_spot(pool, held, input, amount, Mode::ExactIn).unwrap()
        };
        assert_eq!(
            spot(&pool, &chain, WRAPPED_SOL_MINT),
            after(spot(&plain, &bare, WRAPPED_SOL_MINT)),
            "SOL in at spot, {amount}"
        );
        assert!(spot(&pool, &chain, USDC_MINT) <= spot(&plain, &bare, USDC_MINT));
    }
}

/// **The spot answer is refused as a quote is, for what is wrong first**,
/// and reads what a quote reads before its walk, then the one array the
/// next atom trades in: the fee config, the bitmap extension, the array
/// of the current tick. What only a longer walk reads does not matter to
/// it.
#[test]
fn the_spot_answer_is_refused_as_a_quote_is() {
    use dad_token::pda::count::derived;
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    let bare = Chain::default();
    let first = array_key(-25_260);
    // The same refusal, either way and in either mode, for every state a
    // quote is refused for.
    let same = |pool: &Arc<dyn Pool>, held: &Chain, amount: u64, what: &str| {
        for input in [WRAPPED_SOL_MINT, USDC_MINT, key(99)] {
            let refusal = pool
                .quote(&query(held, input, amount, Mode::ExactIn))
                .err()
                .unwrap_or_else(|| panic!("{what}: quoted"));
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                assert_eq!(
                    at_spot(pool, held, input, amount, mode),
                    Err(refusal.clone()),
                    "{what}: {input}, {mode:?}"
                );
            }
        }
    };
    same(&pool, &chain, 0, "zero");
    assert_eq!(
        at_spot(&pool, &bare, key(99), 5, Mode::ExactOut),
        Err(Refusal::NotThePool)
    );
    // What the pool's own account rules out, with nothing else held.
    for (what, change) in [
        (
            "swaps disabled",
            Box::new(|d: &mut Vec<u8>| d[389] = PoolState::SWAP_DISABLED)
                as Box<dyn FnOnce(&mut Vec<u8>)>,
        ),
        (
            "not open yet",
            Box::new(|d: &mut Vec<u8>| d[1_080..1_088].copy_from_slice(&u64::MAX.to_le_bytes())),
        ),
        (
            "no tick spacing",
            Box::new(|d: &mut Vec<u8>| d[235..237].fill(0)),
        ),
        ("no price", Box::new(|d: &mut Vec<u8>| d[253..269].fill(0))),
        (
            "a tick outside the scale",
            Box::new(|d: &mut Vec<u8>| d[269..273].copy_from_slice(&(MAX_TICK + 1).to_le_bytes())),
        ),
        (
            "a fee mode not known",
            Box::new(|d: &mut Vec<u8>| d[390] = 3),
        ),
    ] {
        let (_, written) = changed(change);
        same(&written, &bare, 1_000_000, what);
    }
    // What a quote reads before its walk, and the first array.
    let taxed = extended_mint(MINT_1, 1, &{
        let mut fee = vec![0u8; 72];
        for _ in 0..2 {
            fee.extend_from_slice(&0u64.to_le_bytes());
            fee.extend_from_slice(&u64::MAX.to_le_bytes());
            fee.extend_from_slice(&100u16.to_le_bytes());
        }
        fee
    });
    let mut stranger = EXTENSION.to_vec();
    stranger[8..40].copy_from_slice(key(9).as_ref());
    for (what, held) in [
        ("the config not held", chain.clone().without(&CONFIG_KEY)),
        (
            "the config absent",
            chain.clone().knowing_absent(CONFIG_KEY),
        ),
        (
            "the config another program's",
            chain.clone().with(CONFIG_KEY, key(9), AMM_CONFIG),
        ),
        (
            "bytes that are no config",
            chain.clone().with(CONFIG_KEY, PROGRAM, POOL),
        ),
        (
            "another pool's extension",
            chain.clone().with(EXTENSION_KEY, PROGRAM, &stranger),
        ),
        ("the first array not held", chain.clone().without(&first)),
        (
            "the first array absent",
            chain.clone().knowing_absent(first),
        ),
        (
            "the first array another program's",
            chain.clone().with(first, key(9), ARRAYS[2].2),
        ),
        (
            "another array's bytes in its place",
            chain.clone().with(first, PROGRAM, ARRAYS[3].2),
        ),
    ] {
        same(&pool, &held, 1_000, what);
    }
    // A mint that withholds a fee on a transfer: the pool is opened with
    // it under Token-2022, and priced as `swap_v2` moves it, by the quote
    // and the spot answer alike (below).
    let with_fee = chain.clone().with(USDC_MINT, TOKEN_2022_PROGRAM, &taxed);
    let taxed_pool = open(&with_fee, POOL_KEY);
    for input in [WRAPPED_SOL_MINT, USDC_MINT] {
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            assert!(
                taxed_pool
                    .quote(&query(&with_fee, input, 1_000_000, mode))
                    .is_ok(),
                "{input}, {mode:?}"
            );
            assert!(
                at_spot(&taxed_pool, &with_fee, input, 1_000_000, mode).is_ok(),
                "{input}, {mode:?}"
            );
        }
    }
    // A leg that names no array walks none: no depth for a quote, and no
    // atom to trade.
    for input in [WRAPPED_SOL_MINT, USDC_MINT] {
        let none = Query {
            walk: Walk(0),
            ..query(&chain, input, 1_000, Mode::ExactIn)
        };
        assert_eq!(pool.quote(&none), Err(Refusal::NoDepth));
        assert_eq!(pool.at_spot(&none), Err(Refusal::NoDepth));
    }

    // What it reads: the config, the extension and the first array, as a
    // quote that ends in its first array; and it derives no address on a
    // pool that has walked there.
    let asked = Asked::of(&chain);
    for input in [WRAPPED_SOL_MINT, USDC_MINT] {
        pool.quote(&Query {
            accounts: &asked,
            ..query(&chain, input, 1_000, Mode::ExactIn)
        })
        .unwrap();
        let read = asked.asked();
        assert_eq!(read, [CONFIG_KEY, EXTENSION_KEY, first]);
        let before = derived();
        for mode in [Mode::ExactIn, Mode::ExactOut] {
            for amount in [1, 1_000, u64::MAX] {
                at_spot(&pool, &asked, input, amount, mode).unwrap();
                assert_eq!(asked.asked(), read, "{input}, {mode:?}");
            }
        }
        assert_eq!(derived(), before);
    }
    // An amount whose quote walks past what the caller holds names the
    // array it lacks; the amount has its rate without it. So has an
    // amount no pool fills, and one too small to be paid an atom.
    let next = program::tick_array(&POOL_KEY, -25_440).unwrap();
    let huge = 50_000_000_000_000;
    assert_eq!(
        pool.quote(&query(&chain, WRAPPED_SOL_MINT, huge, Mode::ExactIn)),
        Err(Refusal::NotHeld(next))
    );
    assert_eq!(
        at_spot(&pool, &chain, WRAPPED_SOL_MINT, huge, Mode::ExactIn),
        Ok(4_005_516_104_850)
    );
    // The second array of the walk is not read: whatever is there, and
    // whether it is held, the answer is the same.
    let second = array_key(-25_320);
    for held in [
        chain.clone().without(&second),
        chain.clone().with(second, PROGRAM, POOL),
    ] {
        assert_eq!(
            at_spot(&pool, &held, WRAPPED_SOL_MINT, 1_000_000_000, Mode::ExactIn),
            Ok(80_110_323)
        );
    }
}

/// **A pool worked out answers as it reads, and reads nothing**
/// ([`check::worked_out`]): on the recorded pool whole; with an array of
/// the walk absent, not held, or of bytes that are none; its extension
/// absent and not held; a mint under Token-2022; emptied around its
/// price; and with limit orders past a u64.
#[test]
fn a_pool_worked_out_answers_as_it_reads_and_reads_nothing() {
    let amounts = [1, 1_000_000, 5_000_000_000, 400_000_000_000, u64::MAX];
    let recorded = real_chain();
    let price = PoolState::decode(POOL).unwrap().tick_current;
    let at = array_key(price.div_euclid(60) * 60);
    let next = array_key(price.div_euclid(60) * 60 - 60);
    let mut overflowing = recorded.held[&next].data.to_vec();
    // Every place's orders past a u64: where a place's two amounts are.
    for place in 0..60 {
        overflowing[44 + place * 168 + 116..44 + place * 168 + 140].fill(0xFF);
    }
    // No array in the pool's own bitmap: the next is the extension's.
    let mut bare = POOL.to_vec();
    bare[904..1_032].fill(0);
    let bare = recorded.clone().with(POOL_KEY, PROGRAM, &bare);
    let chains = [
        recorded.clone(),
        recorded.clone().knowing_absent(next),
        recorded.clone().without(&next),
        recorded.clone().without(&at),
        recorded.clone().with(next, PROGRAM, &[1; 9]),
        recorded.clone().with(next, PROGRAM, &overflowing),
        recorded.clone().knowing_absent(EXTENSION_KEY),
        recorded.clone().without(&EXTENSION_KEY),
        recorded.clone().with(USDC_MINT, TOKEN_2022_PROGRAM, MINT_1),
        emptied(0, 0).0,
        emptied(7, 900).0,
        bare.clone(),
        bare.without(&EXTENSION_KEY),
    ];
    for (n, chain) in chains.iter().enumerate() {
        let pool = open(chain, POOL_KEY);
        let held = check::worked_out(&*pool, &amounts, chain, &CLOCK)
            .unwrap_or_else(|why| panic!("{n}: {why}"));
        assert!(held.priced > 0 || n == 3 || n > 8, "{n}: {held:?}");
    }
}
