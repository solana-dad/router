//! The module, from the outside: what Byreal's build changes of the module
//! it is parameterized from, on a pool of that program's layout opened from
//! recorded accounts, and its declaration as a registry reads it.
//!
//! The accounts are the fixtures of the program Byreal is built from
//! (`../raydium-clmm/tests/data/README.md`): a pool of the same layout,
//! stored here at the addresses Byreal's program derives for it. They are a
//! regression of what differs, not a proof of the program: the proof is a
//! conformance case of a Byreal pool against Byreal's own executable. The
//! walk, the leg and everything else the two programs share are tested in
//! that module.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, Image, Inverse, Kind, LegReq, Mode,
    PinsOutput, Pool, Query, Refusal, Registry, Role, SignerBound, Venue, VenueId, Walk,
};
use dad_venue_byreal::accounts::AmmConfig;
use dad_venue_byreal::program::{self, instruction, MEMO_PROGRAM, PROGRAM};
use dad_venue_byreal::MODULE;

const POOL: &[u8] = include_bytes!("../../raydium-clmm/tests/data/pool.bin");
const AMM_CONFIG: &[u8] = include_bytes!("../../raydium-clmm/tests/data/amm-config.bin");
const EXTENSION: &[u8] = include_bytes!("../../raydium-clmm/tests/data/bitmap-extension.bin");
const MINT_0: &[u8] = include_bytes!("../../raydium-clmm/tests/data/mint-0.bin");
const MINT_1: &[u8] = include_bytes!("../../raydium-clmm/tests/data/mint-1.bin");
const POOL_KEY: Address = Address::from_str_const("3ucNos4NbumPLZNWztqGHNFFgkHeRMBQAVemeeomsUxv");
const CONFIG_KEY: Address = Address::from_str_const("3h2e43PunVA5K34vwKCLHWhZF4aZpyaC9RmxvshGAQpL");
fn extension_key() -> Address {
    program::bitmap_extension(&POOL_KEY).expect("an extension address")
}
const USDC_MINT: Address = Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");

/// The five tick arrays around the pool's price, from the highest: their
/// first tick and their bytes.
const ARRAYS: [(i32, &[u8]); 5] = [
    (
        -25_140,
        include_bytes!("../../raydium-clmm/tests/data/tick-array_-25140.bin"),
    ),
    (
        -25_200,
        include_bytes!("../../raydium-clmm/tests/data/tick-array_-25200.bin"),
    ),
    (
        -25_260,
        include_bytes!("../../raydium-clmm/tests/data/tick-array_-25260.bin"),
    ),
    (
        -25_320,
        include_bytes!("../../raydium-clmm/tests/data/tick-array_-25320.bin"),
    ),
    (
        -25_380,
        include_bytes!("../../raydium-clmm/tests/data/tick-array_-25380.bin"),
    ),
];

fn array_key(start_tick: i32) -> Address {
    program::tick_array(&POOL_KEY, start_tick).expect("an array address")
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

/// What a caller holds: accounts.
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
}

/// The recorded pool with everything recorded of it.
fn real_chain() -> Chain {
    let mut chain = Chain::default()
        .with(POOL_KEY, PROGRAM, POOL)
        .with(CONFIG_KEY, PROGRAM, AMM_CONFIG)
        .with(extension_key(), PROGRAM, EXTENSION)
        .with(WRAPPED_SOL_MINT, TOKEN_PROGRAM, MINT_0)
        .with(USDC_MINT, TOKEN_PROGRAM, MINT_1);
    for (start, bytes) in ARRAYS {
        chain = chain.with(array_key(start), PROGRAM, bytes);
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

/// The recorded pool with some of its own bytes changed.
fn changed(change: impl FnOnce(&mut Vec<u8>)) -> (Chain, Arc<dyn Pool>) {
    let mut bytes = POOL.to_vec();
    change(&mut bytes);
    let chain = real_chain().with(POOL_KEY, PROGRAM, &bytes);
    let pool = open(&chain, POOL_KEY);
    (chain, pool)
}

// --- the module in a registry ---------------------------------------------------

/// **The row the module declares is the row the chain holds** for this
/// venue in the config of the `swap` program's reference deploy, byte for
/// byte.
#[test]
fn the_declared_row_is_the_row_on_chain() {
    let row = MODULE.row().of(MODULE.info()).unwrap();
    let bytes = row.encode();
    assert!(bytes.windows(32).any(|w| w == PROGRAM.as_ref()));
    assert!(bytes.windows(8).any(|w| w == instruction::SWAP_V2));
}

#[test]
fn the_module_registers_and_is_found_by_what_it_declares() {
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    assert_eq!(MODULE.info().id, VenueId(129));
    for spelling in ["Byreal", "byreal"] {
        assert!(registry.by_name(spelling).is_some(), "{spelling}");
    }
    assert!(registry.by_program(&PROGRAM).is_some());
    // The accounts a feed sends: a pool, its config, its arrays and its
    // bitmap extension, each for what it is.
    let role = |owner: &Address, data: &[u8]| registry.roles(owner, data).next().map(|(_, r)| r);
    assert_eq!(role(&PROGRAM, POOL), Some(Role::Pool));
    assert_eq!(role(&PROGRAM, AMM_CONFIG), Some(Role::Config));
    assert_eq!(role(&PROGRAM, ARRAYS[0].1), Some(Role::Array));
    assert_eq!(role(&PROGRAM, EXTENSION), Some(Role::Array));
    // The same bytes under another program are not this venue's: other
    // programs of the family share the pool's discriminator.
    assert_eq!(role(&key(9), POOL), None);
    assert_eq!(role(&PROGRAM, MINT_0), None);
    // An array and the extension name their pool; a pool names none.
    assert_eq!(MODULE.pool_of(Role::Array, ARRAYS[0].1), Some(POOL_KEY));
    assert_eq!(MODULE.pool_of(Role::Array, EXTENSION), Some(POOL_KEY));
    assert_eq!(MODULE.pool_of(Role::Pool, POOL), None);
    assert_eq!(MODULE.pool_of(Role::Config, AMM_CONFIG), None);
    assert_eq!(MODULE.pool_of(Role::Other, ARRAYS[0].1), None);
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
        (VenueId(129), "Byreal", "Byreal")
    );
    assert_eq!(info.aliases, ["byreal"]);
    assert_eq!(
        info.program.to_string(),
        "REALQqNEomY6cQGZJUGwywTBD2UmDT32rZcNnfxQ5N2"
    );
    assert_eq!(info.program, PROGRAM);
    assert_eq!(info.image, Image::Upgradeable(1_498_093));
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
    // The accounts a feed is asked for, by the first eight bytes the
    // program writes: `sha256("account:<Name>")`.
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    for (discriminator, role) in [
        ([247, 237, 227, 245, 215, 195, 222, 70], Role::Pool),
        ([218, 244, 33, 104, 203, 203, 43, 111], Role::Config),
        ([192, 155, 85, 205, 49, 249, 129, 42], Role::Array),
        ([106, 139, 152, 36, 117, 153, 184, 56], Role::Array),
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
    assert_eq!(info.watch.len(), 6);
}

// --- a pool ---------------------------------------------------------------------

/// **Its pools derive their addresses under its own program**: the
/// bitmap extension, and each tick array by its first tick, negative ticks
/// included; a swap reads and names those.
#[test]
fn a_pool_opens_and_derives_its_addresses_under_its_program() {
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    assert_eq!(pool.key(), POOL_KEY);
    assert!(std::ptr::eq(pool.info(), MODULE.info()));
    let down = pool.reads(&WRAPPED_SOL_MINT, Walk::WIDEST, &chain);
    assert_eq!(
        down[..7],
        [
            CONFIG_KEY,
            WRAPPED_SOL_MINT,
            USDC_MINT,
            extension_key(),
            array_key(-25_260),
            array_key(-25_320),
            array_key(-25_380)
        ]
    );
    // The leg calls its program, with the arrays and the extension its
    // program derives.
    let quoted = pool
        .quote(&query(&chain, WRAPPED_SOL_MINT, 50_000_000, Mode::ExactIn))
        .unwrap();
    let leg = pool
        .leg(
            &request(&pool, WRAPPED_SOL_MINT, 50_000_000, quoted.amount),
            &chain,
            &CLOCK,
        )
        .unwrap();
    let swap = &leg.swap;
    assert_eq!(swap.program_id, PROGRAM);
    assert!(swap.accounts.iter().any(|a| a.pubkey == array_key(-25_260)));
    assert_eq!(swap.accounts.last().unwrap().pubkey, extension_key());
}

/// The module keeps to its descriptor on the pool, both ways.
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

// --- what its build reads differently -------------------------------------------

/// **A decay fee (bit 0 of byte 1,096) is not quoted, nor a dynamic fee
/// (bit 4)**: `swap_v2` refuses that pool (`SwapDynamicFeeEnabled`, 6048,
/// seen on mainnet on Byreal's SOL/USDC pool). Bit 3, the quote token,
/// does not move a quote. Nothing else need be held for the refusal.
#[test]
fn a_pool_on_a_decay_or_dynamic_fee_is_not_quoted() {
    let bare = Chain::default();
    let ask = |pool: &Arc<dyn Pool>, chain: &Chain| {
        [WRAPPED_SOL_MINT, USDC_MINT]
            .map(|input| pool.quote(&query(chain, input, 1_000_000, Mode::ExactIn)))
    };
    let plain = open(&real_chain(), POOL_KEY);
    let (chain, pool) = changed(|d| d[1_096] = 8);
    let q = query(&chain, WRAPPED_SOL_MINT, 100_000_000, Mode::ExactIn);
    assert_eq!(pool.quote(&q).unwrap(), plain.quote(&q).unwrap());
    for flag in [1u8, 16, 24] {
        let (chain, pool) = changed(|d| d[1_096] = flag);
        for chain in [&chain, &bare] {
            for answer in ask(&pool, chain) {
                assert!(
                    matches!(answer, Err(Refusal::Unsupported(_))),
                    "{flag} {answer:?}"
                );
            }
        }
        assert!(pool.quotes_exact_out(&WRAPPED_SOL_MINT));
    }
}

/// **The fee is taken from the input.** Byte 390, which another
/// program reads as a fee mode, does not move the quote, the fee's mint
/// or whether an exact-out is priced.
#[test]
fn the_fee_is_taken_from_the_input() {
    let plain = open(&real_chain(), POOL_KEY);
    for mode in [0u8, 1, 2, 3] {
        let (chain, pool) = changed(|d| d[390] = mode);
        for input in [WRAPPED_SOL_MINT, USDC_MINT] {
            let q = query(&chain, input, 100_000_000, Mode::ExactIn);
            let quoted = pool.quote(&q).unwrap();
            assert_eq!(quoted, plain.quote(&q).unwrap(), "{mode} {input}");
            assert_eq!(quoted.fee_mint, input);
            assert!(pool.quotes_exact_out(&input));
            assert!(pool
                .quote(&query(&chain, input, 1_000_000, Mode::ExactOut))
                .is_ok());
        }
    }
    assert!(!plain.quotes_exact_out(&key(99)));
}

/// **The pool's own rate, where it sets one, is its fee** in place of its
/// config's: at the config's rate it quotes as the pool without one, at
/// another rate it does not.
#[test]
fn a_pools_own_rate_is_its_fee() {
    let config = AmmConfig::decode(AMM_CONFIG).unwrap().trade_fee_rate;
    let plain = open(&real_chain(), POOL_KEY);
    for (rate, same) in [(config, true), (config * 2, false)] {
        let (chain, pool) = changed(|d| d[393..397].copy_from_slice(&rate.to_le_bytes()));
        let q = query(&chain, WRAPPED_SOL_MINT, 100_000_000, Mode::ExactIn);
        let (own, theirs) = (pool.quote(&q).unwrap(), plain.quote(&q).unwrap());
        assert_eq!(own == theirs, same, "{rate}");
        assert!(own.fee_amount >= theirs.fee_amount, "{rate}");
    }
}

/// **No reads for a swap priced on chain**: a tick's net is not at a fixed
/// place of a dynamic array, and the module hands none.
#[test]
fn a_pool_hands_no_reads_for_a_swap_priced_on_chain() {
    let chain = real_chain();
    let pool = open(&chain, POOL_KEY);
    for input in [WRAPPED_SOL_MINT, USDC_MINT] {
        assert!(pool.jit(&input, &chain, &CLOCK).is_none());
    }
}
