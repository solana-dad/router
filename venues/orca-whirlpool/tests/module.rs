//! The module, from the outside: a registry's view of it, pools of mainnet
//! opened from their recorded accounts (`data/README.md`), and pools
//! written by hand where a test needs a state the recorded ones do not
//! have.
//!
//! What a turn of the swap loop pays is `price`'s, tested there, and what
//! the program answered on the recorded pools is in `recorded.rs`. Here
//! the questions are the module's own: which accounts it reads and
//! refuses without, which arrays it walks and names, which instruction it
//! builds for whom, and what it declares for it.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::pda;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, Image, Inverse, Kind,
    LegReq, Mode, PinsOutput, Pool, Query, Quoted, Refusal, Registry, Role, SignerBound, Venue,
    VenueId, Walk,
};
use dad_venue_orca_whirlpool::program::{self, account, instruction, MEMO_PROGRAM, PROGRAM};
use dad_venue_orca_whirlpool::tick::{sqrt_price_at_tick, MAX_TICK, MIN_TICK};
use dad_venue_orca_whirlpool::{Whirlpool, ARRAYS_MOST, MODULE};

const ROW_ON_CHAIN: &[u8; 96] = include_bytes!("data/swap-row.bin");
const STABLE_POOL: &[u8] = include_bytes!("data/stable/pool.bin");
const STABLE_ARRAY: &[u8] = include_bytes!("data/stable/tick-array_0.bin");
const ADAPTIVE_ORACLE: &[u8] = include_bytes!("data/adaptive/oracle.bin");
const ADAPTIVE_ARRAY: &[u8] = include_bytes!("data/adaptive/tick-array_-25344.bin");
const FEE_MINT: &[u8] = include_bytes!("data/transfer-fee/mint-b.bin");

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const POOL: Address = key(10);
const MINT_A: Address = key(11);
const MINT_B: Address = key(12);
const VAULT_A: Address = key(13);
const VAULT_B: Address = key(14);
const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);
const PAYER: Address = key(52);

const CLOCK: Clock = Clock {
    slot: 470_000_000,
    unix_timestamp: 1_794_900_000,
    epoch: 1_089,
};
const NOW: u64 = 1_794_900_000;
const L: u128 = 1_000_000_000_000;

/// What a caller holds: accounts, addresses known to hold none, and
/// addresses it holds nothing of.
#[derive(Default, Clone)]
struct Chain {
    held: HashMap<Address, Account>,
    absent: Vec<Address>,
    not_held: Vec<Address>,
    /// Every other address is known to hold nothing.
    rest_absent: bool,
}

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        if self.not_held.contains(key) {
            return Held::NotHeld;
        }
        if let Some(account) = self.held.get(key) {
            return Held::Present(account.clone());
        }
        if self.rest_absent || self.absent.contains(key) {
            Held::Absent
        } else {
            Held::NotHeld
        }
    }
}

impl Chain {
    fn with(mut self, key: Address, owner: Address, data: &[u8]) -> Chain {
        self.absent.retain(|absent| *absent != key);
        self.not_held.retain(|other| *other != key);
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

    /// The caller holds nothing of `key`.
    fn without(mut self, key: &Address) -> Chain {
        self.held.remove(key);
        self.absent.retain(|absent| absent != key);
        self.not_held.push(*key);
        self
    }

    /// The caller knows `key` holds nothing.
    fn knowing_absent(mut self, key: Address) -> Chain {
        self.held.remove(&key);
        self.not_held.retain(|other| *other != key);
        self.absent.push(key);
        self
    }

    /// The caller knows of no address but the ones it was told of.
    fn knowing_only(mut self, absent: &[Address]) -> Chain {
        self.rest_absent = false;
        self.absent = absent.to_vec();
        self
    }
}

/// A pool written by hand: its fields, a mint each side, and whatever a
/// test adds.
#[derive(Clone, Copy)]
struct Written {
    tick_spacing: u16,
    fee_tier_index: u16,
    fee_rate: u16,
    liquidity: u128,
    tick_current: i32,
    /// The price, where it is not the tick's own.
    sqrt_price: Option<u128>,
    last_update: u64,
    rewards: u8,
}

/// A pool of an adaptive fee tier (its fee tier index is not its tick
/// spacing), so that an oracle can be at its address: [`FIXED`] is the
/// same pool of a fixed tier, which never has one.
const PLAIN: Written = Written {
    tick_spacing: 8,
    fee_tier_index: 1_032,
    fee_rate: 3_000,
    liquidity: L,
    tick_current: 400,
    sqrt_price: None,
    last_update: NOW - 60,
    rewards: 0,
};

/// [`PLAIN`] of a fixed fee tier: its fee tier index is its tick spacing.
const FIXED: Written = Written {
    fee_tier_index: 8,
    ..PLAIN
};

impl Written {
    fn bytes(&self) -> Vec<u8> {
        let mut d = vec![0u8; 653];
        d[..8].copy_from_slice(&account::WHIRLPOOL);
        d[8..40].copy_from_slice(key(1).as_ref());
        d[41..43].copy_from_slice(&self.tick_spacing.to_le_bytes());
        d[43..45].copy_from_slice(&self.fee_tier_index.to_le_bytes());
        d[45..47].copy_from_slice(&self.fee_rate.to_le_bytes());
        d[49..65].copy_from_slice(&self.liquidity.to_le_bytes());
        let sqrt_price = self
            .sqrt_price
            .unwrap_or_else(|| sqrt_price_at_tick(self.tick_current).unwrap());
        d[65..81].copy_from_slice(&sqrt_price.to_le_bytes());
        d[81..85].copy_from_slice(&self.tick_current.to_le_bytes());
        d[101..133].copy_from_slice(MINT_A.as_ref());
        d[133..165].copy_from_slice(VAULT_A.as_ref());
        d[181..213].copy_from_slice(MINT_B.as_ref());
        d[213..245].copy_from_slice(VAULT_B.as_ref());
        d[261..269].copy_from_slice(&self.last_update.to_le_bytes());
        for reward in 0..usize::from(self.rewards) {
            d[269 + reward * 128] = 9;
        }
        d
    }

    /// The pool, its two mints under the token program, and every other
    /// address known to hold nothing: no oracle, no tick array.
    fn chain(&self) -> Chain {
        Chain {
            rest_absent: true,
            ..Chain::default()
        }
        .with(POOL, PROGRAM, &self.bytes())
        .with(MINT_A, TOKEN_PROGRAM, &plain_mint())
        .with(MINT_B, TOKEN_PROGRAM, &plain_mint())
    }
}

/// A mint without extensions: initialized, six decimals.
fn plain_mint() -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[44] = 6;
    d[45] = 1;
    d
}

/// A mint under Token-2022 with `extensions`, each a type and a value.
fn extended_mint(extensions: &[(u16, &[u8])]) -> Vec<u8> {
    let mut d = plain_mint();
    d.resize(165, 0);
    d.push(1);
    for (kind, value) in extensions {
        d.extend_from_slice(&kind.to_le_bytes());
        d.extend_from_slice(&(value.len() as u16).to_le_bytes());
        d.extend_from_slice(value);
    }
    d
}

/// The value of a transfer fee extension charging `bps` up to `most`
/// from epoch 0.
fn fee_value(bps: u16, most: u64) -> Vec<u8> {
    let mut v = vec![0u8; 108];
    for at in [72, 90] {
        v[at + 8..at + 16].copy_from_slice(&most.to_le_bytes());
        v[at + 16..at + 18].copy_from_slice(&bps.to_le_bytes());
    }
    v
}

fn array_key(start_tick: i32) -> Address {
    program::tick_array(&POOL, start_tick).unwrap().0
}

fn oracle_key() -> Address {
    program::oracle(&POOL).unwrap().0
}

/// A tick array of the written pool, fixed or dynamic, with the ticks at
/// the places of `on` initialized, each with its net liquidity.
fn array(start_tick: i32, dynamic: bool, on: &[(usize, i128)]) -> Vec<u8> {
    array_of(&POOL, start_tick, dynamic, on)
}

fn array_of(pool: &Address, start_tick: i32, dynamic: bool, on: &[(usize, i128)]) -> Vec<u8> {
    if dynamic {
        let mut d = Vec::new();
        d.extend_from_slice(&account::DYNAMIC_TICK_ARRAY);
        d.extend_from_slice(&start_tick.to_le_bytes());
        d.extend_from_slice(pool.as_ref());
        let bitmap = on.iter().fold(0u128, |bits, (place, _)| bits | 1 << place);
        d.extend_from_slice(&bitmap.to_le_bytes());
        for place in 0..88 {
            match on.iter().find(|(at, _)| *at == place) {
                Some((_, net)) => {
                    d.push(1);
                    d.extend_from_slice(&net.to_le_bytes());
                    d.extend_from_slice(&[0; 96]);
                }
                None => d.push(0),
            }
        }
        d
    } else {
        let mut d = vec![0u8; 9_988];
        d[..8].copy_from_slice(&account::TICK_ARRAY);
        d[8..12].copy_from_slice(&start_tick.to_le_bytes());
        for (place, net) in on {
            let at = 12 + place * 113;
            d[at] = 1;
            d[at + 1..at + 17].copy_from_slice(&net.to_le_bytes());
        }
        d[9_956..].copy_from_slice(pool.as_ref());
        d
    }
}

/// An oracle of the written pool: the recorded one's tier, with its
/// references at `group` and just moved, and trading enabled.
fn oracle(group: i32, group_size: u16) -> Vec<u8> {
    let mut d = ADAPTIVE_ORACLE.to_vec();
    d[8..40].copy_from_slice(POOL.as_ref());
    d[40..48].fill(0);
    d[62..64].copy_from_slice(&group_size.to_le_bytes());
    d[64..66].copy_from_slice(&group_size.to_le_bytes());
    d[82..90].copy_from_slice(&NOW.to_le_bytes());
    d[90..98].copy_from_slice(&NOW.to_le_bytes());
    d[98..102].fill(0);
    d[102..106].copy_from_slice(&group.to_le_bytes());
    d[106..110].fill(0);
    d
}

fn open(chain: &Chain) -> Arc<dyn Pool> {
    MODULE
        .open(&Candidate::account(POOL), chain)
        .unwrap_or_else(|refusal| panic!("{refusal}"))
}

fn ask(
    pool: &dyn Pool,
    chain: &Chain,
    input: Address,
    amount: u64,
    mode: Mode,
    walk: Walk,
) -> Result<Quoted, Refusal> {
    pool.quote(&Query {
        accounts: chain,
        clock: &CLOCK,
        input,
        amount,
        mode,
        walk,
    })
}

fn quoted(pool: &dyn Pool, chain: &Chain, input: Address, amount: u64) -> Result<Quoted, Refusal> {
    ask(pool, chain, input, amount, Mode::ExactIn, Walk::WIDEST)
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
        slippage_bps: 100,
        mode: Mode::ExactIn,
        walk_steps: Some(1),
        walk: Walk::WIDEST,
    }
}

// --- what the module declares ---------------------------------------------------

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
    assert_eq!(MODULE.info().id, VenueId(10));
    for spelling in [
        "OrcaWhirlpool",
        "Orca Whirlpool",
        "orca",
        "whirlpool",
        "ORCAWHIRLPOOL",
    ] {
        assert!(registry.by_name(spelling).is_some(), "{spelling}");
    }
    assert!(registry.by_name("orca-clmm").is_none());
    // Orca V2 is the second token-swap program, its own module.
    assert!(registry.by_name("Orca V2").is_none());
    assert!(registry.by_program(&PROGRAM).is_some());
    // The accounts a feed sends: a pool, its arrays of both layouts and
    // its oracle, each for what it is.
    let role = |owner: &Address, data: &[u8]| registry.roles(owner, data).next().map(|(_, r)| r);
    assert_eq!(role(&PROGRAM, STABLE_POOL), Some(Role::Pool));
    assert_eq!(role(&PROGRAM, STABLE_ARRAY), Some(Role::Array));
    assert_eq!(role(&PROGRAM, ADAPTIVE_ARRAY), Some(Role::Array));
    assert_eq!(role(&PROGRAM, ADAPTIVE_ORACLE), Some(Role::Other));
    // The same bytes under another program are not this venue's.
    assert_eq!(role(&key(9), STABLE_POOL), None);
    assert_eq!(role(&PROGRAM, FEE_MINT), None);
    // An array and an oracle name their pool; a pool names none, and
    // neither is taken for the other.
    let stable: Address = "4fuUiYxTQ6QCrdSq9ouBYcTM7bqSwYTSyLueGZLTy4T4"
        .parse()
        .unwrap();
    let adaptive: Address = "2jZ6KxhLVMVVhTXBGTBJkq7bSbYGwsZBvnXDmnh7FtfS"
        .parse()
        .unwrap();
    assert_eq!(MODULE.pool_of(Role::Array, STABLE_ARRAY), Some(stable));
    assert_eq!(MODULE.pool_of(Role::Array, ADAPTIVE_ARRAY), Some(adaptive));
    assert_eq!(MODULE.pool_of(Role::Other, ADAPTIVE_ORACLE), Some(adaptive));
    assert_eq!(MODULE.pool_of(Role::Pool, STABLE_POOL), None);
    assert_eq!(MODULE.pool_of(Role::Pool, STABLE_ARRAY), None);
    assert_eq!(MODULE.pool_of(Role::Config, ADAPTIVE_ORACLE), None);
    assert_eq!(MODULE.pool_of(Role::Array, &[1, 2, 3]), None);
    // A coin alone finds no pool: its address takes a config and a fee
    // tier too.
    assert!(MODULE.derive(&stable).is_empty());
}

/// **What the module says of its venue**, spelled out: a registry, a
/// search and an assembler read these and nothing else. The two images
/// are the lengths mainnet holds: the program's data account, and the
/// memo program `swap_v2` names.
#[test]
fn the_descriptor_says_what_the_venue_is() {
    let info = MODULE.info();
    assert_eq!(
        (info.id, info.name, info.label),
        (VenueId(10), "OrcaWhirlpool", "Orca Whirlpool")
    );
    assert_eq!(info.aliases, ["Orca", "whirlpool"]);
    assert_eq!(
        info.program.to_string(),
        "whirLbMiicVdio4qvUfM5KAg6Ct8VwpYzGff3uctyCc"
    );
    assert_eq!(info.program, PROGRAM);
    assert_eq!(info.image, Image::Upgradeable(10_485_760));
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
    assert_eq!(info.proved.len(), 1);
    assert_eq!(info.proved[0].program, PROGRAM);
    assert_eq!(info.proved[0].deployed_slot, 457_152_296);
    // The four kinds of account a feed is asked for, by the first eight
    // bytes the program writes.
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    for (discriminator, role) in [
        ([63, 149, 209, 12, 225, 128, 99, 9], Role::Pool),
        ([69, 97, 189, 190, 110, 7, 66, 187], Role::Array),
        ([17, 216, 246, 142, 225, 199, 218, 56], Role::Array),
        ([139, 194, 131, 179, 140, 179, 229, 244], Role::Other),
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
    assert_eq!(info.watch.len(), 4);
    // The row's two rules are the two instructions with the input pinned.
    let row = MODULE.row();
    assert_eq!(row.rules.len(), 2);
    assert_eq!(
        (row.rules[0].disc, row.rules[0].data_len),
        (instruction::SWAP, 42)
    );
    assert_eq!(
        (row.rules[1].disc, row.rules[1].data_len),
        (instruction::SWAP_V2, 43)
    );
    for rule in row.rules {
        assert_eq!(
            (rule.mode_off, rule.mode_val, rule.min_off),
            (40, 1, 16),
            "the byte that says the input is pinned, and the minimum"
        );
    }
}

// --- opening a pool -------------------------------------------------------------

/// A pool opens from its own account with its two mints held, and from
/// nothing else: another owner, other bytes, a mint not held or not a
/// token program's.
#[test]
fn a_pool_opens_only_from_its_own_account_with_its_mints_held() {
    let chain = PLAIN.chain();
    let pool = open(&chain);
    assert_eq!(pool.key(), POOL);
    let pair = pool.pair();
    assert_eq!((pair.base.mint, pair.quote.mint), (MINT_A, MINT_B));
    assert_eq!(
        (pair.base.token_program, pair.quote.token_program),
        (TOKEN_PROGRAM, TOKEN_PROGRAM)
    );
    assert!(!pair.base.native && !pair.quote.native);
    assert_eq!(pool.info().name, "OrcaWhirlpool");
    assert!(pool.quotes_exact_out(&MINT_A) && pool.quotes_exact_out(&MINT_B));
    assert!(!pool.quotes_exact_out(&key(99)));
    let own = Whirlpool::at(POOL, &chain).unwrap();
    assert_eq!(own.oracle(), oracle_key());
    assert_eq!(own.state().tick_current, 400);

    let opened = |chain: &Chain| MODULE.open(&Candidate::account(POOL), chain).map(|_| ());
    // Under another owner the bytes are not a pool.
    let other = chain.clone().with(POOL, TOKEN_PROGRAM, &PLAIN.bytes());
    assert!(matches!(opened(&other), Err(Refusal::Degenerate(_))));
    // Bytes that are not a pool's: an array, a pool cut short.
    let not_a_pool = chain.clone().with(POOL, PROGRAM, &array(0, false, &[]));
    assert!(matches!(opened(&not_a_pool), Err(Refusal::Degenerate(_))));
    let short = chain.clone().with(POOL, PROGRAM, &PLAIN.bytes()[..652]);
    assert!(matches!(opened(&short), Err(Refusal::Degenerate(_))));
    // The pool itself, and each mint: not held, and not on chain.
    for missing in [POOL, MINT_A, MINT_B] {
        assert_eq!(
            opened(&chain.clone().without(&missing)),
            Err(Refusal::NotHeld(missing))
        );
        let gone = chain.clone().knowing_absent(missing);
        assert_eq!(opened(&gone), Err(Refusal::Absent(missing)));
    }
    // A mint under a program that is no token program.
    let odd = chain.clone().with(MINT_B, key(77), &plain_mint());
    assert!(matches!(opened(&odd), Err(Refusal::Degenerate(_))));
    // A mint under Token-2022 is its side's program.
    let extended = chain
        .clone()
        .with(MINT_B, TOKEN_2022_PROGRAM, &extended_mint(&[]));
    assert_eq!(
        open(&extended).pair().quote.token_program,
        TOKEN_2022_PROGRAM
    );
}

// --- what a quote reads ---------------------------------------------------------

/// The arrays of a swap are the three from the array of the pool's tick
/// in its direction; upward from the last place of an array, the three
/// after it. `reads` lists them after the oracle and each mint under
/// Token-2022, as many as the walk allows, held or not.
#[test]
fn a_swap_reads_the_oracle_the_mints_and_three_arrays_its_way() {
    // Tick 400 at a spacing of 8: place 50 of the array that starts at 0.
    let chain = PLAIN.chain();
    let pool = open(&chain);
    let down = [
        oracle_key(),
        array_key(0),
        array_key(-704),
        array_key(-1_408),
    ];
    let up = [oracle_key(), array_key(0), array_key(704), array_key(1_408)];
    assert_eq!(pool.reads(&MINT_A, Walk::WIDEST, &chain), down);
    assert_eq!(pool.reads(&MINT_B, Walk::WIDEST, &chain), up);
    // Held or not, the list is the same.
    assert_eq!(pool.reads(&MINT_A, Walk::WIDEST, &()), down);
    // As many as the walk allows.
    assert_eq!(pool.reads(&MINT_A, Walk(2), &chain), down[..3]);
    assert_eq!(pool.reads(&MINT_B, Walk(1), &chain), up[..2]);
    assert_eq!(pool.reads(&MINT_B, Walk(0), &chain), up[..1]);
    assert_eq!(pool.reads(&MINT_B, Walk(4), &chain), up);
    assert_eq!(ARRAYS_MOST, 3);
    // Another mint: the oracle alone.
    assert_eq!(pool.reads(&key(99), Walk::WIDEST, &chain), down[..1]);

    // The last place of the array: upward the next tick is in the next
    // array, and that is the first. Downward nothing changes.
    for (tick_current, first_up) in [
        (695, 0),
        (696, 704),
        (703, 704),
        (704, 704),
        (1_399, 704),
        (1_400, 1_408),
    ] {
        let at = Written {
            tick_current,
            ..PLAIN
        };
        let chain = at.chain();
        let pool = open(&chain);
        let listed = pool.reads(&MINT_B, Walk::WIDEST, &chain);
        assert_eq!(
            listed[1..],
            [
                array_key(first_up),
                array_key(first_up + 704),
                array_key(first_up + 1_408)
            ],
            "upward from {tick_current}"
        );
        let own = tick_current.div_euclid(704) * 704;
        assert_eq!(
            pool.reads(&MINT_A, Walk::WIDEST, &chain)[1..],
            [array_key(own), array_key(own - 704), array_key(own - 1_408)],
            "downward from {tick_current}"
        );
    }
    // Under zero the arrays are counted toward minus infinity.
    let under = Written {
        tick_current: -1,
        ..PLAIN
    };
    let chain = under.chain();
    assert_eq!(
        open(&chain).reads(&MINT_A, Walk::WIDEST, &chain)[1..],
        [array_key(-704), array_key(-1_408), array_key(-2_112)]
    );
    // A mint under Token-2022 is read, each side.
    let extended = PLAIN
        .chain()
        .with(MINT_A, TOKEN_2022_PROGRAM, &extended_mint(&[]))
        .with(MINT_B, TOKEN_2022_PROGRAM, &extended_mint(&[]));
    let pool = open(&extended);
    assert_eq!(
        pool.reads(&MINT_A, Walk(0), &extended),
        [oracle_key(), MINT_A, MINT_B]
    );
}

/// At the ends of the scale a swap has fewer arrays: the pool's lowest
/// array starts under the lowest tick, and none starts past the highest.
#[test]
fn at_the_ends_of_the_scale_a_swap_has_fewer_arrays() {
    // A spacing of 64: arrays of 5,632 ticks; the lowest starts at
    // −444,928, the highest at 439,296.
    let low = Written {
        tick_spacing: 64,
        tick_current: MIN_TICK + 10,
        ..PLAIN
    };
    let chain = low.chain();
    let pool = open(&chain);
    assert_eq!(
        pool.reads(&MINT_A, Walk::WIDEST, &chain)[1..],
        [array_key(-444_928)]
    );
    assert_eq!(
        pool.reads(&MINT_B, Walk::WIDEST, &chain)[1..],
        [
            array_key(-444_928),
            array_key(-439_296),
            array_key(-433_664)
        ]
    );
    let high = Written {
        tick_spacing: 64,
        tick_current: MAX_TICK - 10,
        ..PLAIN
    };
    let chain = high.chain();
    let pool = open(&chain);
    assert_eq!(
        pool.reads(&MINT_B, Walk::WIDEST, &chain)[1..],
        [array_key(439_296)]
    );
    assert_eq!(
        pool.reads(&MINT_A, Walk::WIDEST, &chain)[1..],
        [array_key(439_296), array_key(433_664), array_key(428_032)]
    );
    // One array from the low end, downward: two.
    let near = Written {
        tick_spacing: 64,
        tick_current: -439_000,
        ..PLAIN
    };
    let chain = near.chain();
    assert_eq!(
        open(&chain).reads(&MINT_A, Walk::WIDEST, &chain)[1..],
        [array_key(-439_296), array_key(-444_928)]
    );
    // A walk to the low end of the scale is a quote while its amount
    // ends before it, and none after: the pool would fill a part.
    let chain = low.chain();
    let pool = open(&chain);
    let some = quoted(&*pool, &chain, MINT_A, 1_000).unwrap();
    assert_eq!(some.walk_steps, Some(1));
    assert_eq!(
        quoted(&*pool, &chain, MINT_A, u64::MAX),
        Err(Refusal::NoDepth)
    );
    // The tick a walk down to the end leaves: one under the scale. From
    // there the pool trades upward and not down; a tick further is no
    // pool's.
    let left = Written {
        tick_spacing: 64,
        tick_current: MIN_TICK - 1,
        sqrt_price: sqrt_price_at_tick(MIN_TICK),
        ..PLAIN
    };
    let chain = left.chain();
    let pool = open(&chain);
    assert_eq!(quoted(&*pool, &chain, MINT_A, 1_000), Err(Refusal::NoDepth));
    assert!(quoted(&*pool, &chain, MINT_B, 1).is_ok());
    assert_eq!(
        pool.reads(&MINT_B, Walk(1), &chain)[1..],
        [array_key(-444_928)]
    );
    let past = Written {
        tick_current: MIN_TICK - 2,
        ..left
    };
    let chain = past.chain();
    let pool = open(&chain);
    for input in [MINT_A, MINT_B] {
        assert!(matches!(
            quoted(&*pool, &chain, input, 1_000),
            Err(Refusal::Degenerate(_))
        ));
        assert_eq!(pool.reads(&input, Walk::WIDEST, &chain), [oracle_key()]);
    }
}

/// **A pool of a fixed fee tier has no oracle, and its address is not
/// read**: its fee tier index is its tick spacing, and the program makes
/// an oracle only as it makes a pool of an adaptive fee tier
/// (`initialize_pool_with_adaptive_fee`; an adaptive tier's index is
/// never its tick spacing). So the address is not among what a quote
/// reads, and a quote and a leg are the same whatever a caller holds
/// there: not held, known empty, or written (a state the chain cannot
/// reach). A pool that waited for that address would never be priced,
/// since nothing ever writes it. A pool of an adaptive tier still lists
/// it, and waits for it.
#[test]
fn a_pool_of_a_fixed_fee_tier_has_no_oracle_and_its_address_is_not_read() {
    let chain = FIXED.chain();
    let pool = open(&chain);
    let unheld = chain.clone().without(&oracle_key());
    let written = chain.clone().with(oracle_key(), PROGRAM, &oracle(50, 8));
    let req = request(MINT_A, 1_000_000, 990_000);
    for input in [MINT_A, MINT_B] {
        assert!(!pool
            .reads(&input, Walk::WIDEST, &unheld)
            .contains(&oracle_key()));
        for amount in [1_000, 1_000_000_000] {
            let known_empty = quoted(&*pool, &chain, input, amount);
            assert!(known_empty.is_ok());
            assert_eq!(quoted(&*pool, &unheld, input, amount), known_empty);
            assert_eq!(quoted(&*pool, &written, input, amount), known_empty);
        }
    }
    for other in [&unheld, &written] {
        assert_eq!(
            pool.leg(&req, other, &CLOCK).map(|leg| leg.swap),
            pool.leg(&req, &chain, &CLOCK).map(|leg| leg.swap)
        );
    }
    // An adaptive tier: listed, and not held it is refused.
    let tiered_chain = PLAIN.chain();
    let tiered_pool = open(&tiered_chain);
    let tiered_unheld = tiered_chain.clone().without(&oracle_key());
    assert!(tiered_pool
        .reads(&MINT_A, Walk::WIDEST, &tiered_unheld)
        .contains(&oracle_key()));
    assert_eq!(
        quoted(&*tiered_pool, &tiered_unheld, MINT_A, 1_000),
        Err(Refusal::NotHeld(oracle_key()))
    );
    assert_eq!(
        tiered_pool.leg(&req, &tiered_unheld, &CLOCK).err(),
        Some(Decline::NotHeld(oracle_key()))
    );
}

/// A quote says what it lacks by its address, and refuses what is no
/// state of the program: zero first, then the mint, the pool's own
/// fields, the oracle, the mints, the arrays.
#[test]
fn a_quote_names_what_it_does_not_hold_and_refuses_what_it_cannot_read() {
    let chain = PLAIN.chain();
    let pool = open(&chain);
    // Zero before anything else is looked at, the mint and the mode
    // included.
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        for input in [MINT_A, key(99)] {
            assert!(matches!(
                ask(&*pool, &(Chain::default()), input, 0, mode, Walk::WIDEST),
                Err(Refusal::Degenerate("zero amount"))
            ));
        }
    }
    assert_eq!(quoted(&*pool, &chain, key(99), 5), Err(Refusal::NotThePool));
    // The oracle's address not held, on a pool of an adaptive fee tier:
    // the fee is not known (on a fixed tier there is no oracle:
    // `a_pool_of_a_fixed_fee_tier_needs_no_oracle_held`).
    let tiered = Written {
        fee_tier_index: 1_031,
        ..PLAIN
    }
    .chain();
    let no_oracle = tiered.clone().without(&oracle_key());
    assert_eq!(
        quoted(&*open(&tiered), &no_oracle, MINT_A, 1_000),
        Err(Refusal::NotHeld(oracle_key()))
    );
    // The first array not held is named; one known absent is an array
    // with no tick, and the walk goes through it.
    let no_array = chain.clone().knowing_only(&[oracle_key()]);
    assert_eq!(
        quoted(&*pool, &no_array, MINT_A, 1_000),
        Err(Refusal::NotHeld(array_key(0)))
    );
    assert_eq!(
        quoted(&*pool, &no_array, MINT_B, 1_000),
        Err(Refusal::NotHeld(array_key(0)))
    );
    assert!(quoted(&*pool, &chain, MINT_A, 1_000).is_ok());
    // The second array not held: named only by a swap that needs it.
    let first_only = no_array.knowing_absent(array_key(0));
    let inside = quoted(&*pool, &first_only, MINT_A, 1_000).unwrap();
    assert_eq!(inside, quoted(&*pool, &chain, MINT_A, 1_000).unwrap());
    assert_eq!(
        quoted(&*pool, &first_only, MINT_A, 100_000_000_000),
        Err(Refusal::NotHeld(array_key(-704)))
    );
    // Held as absent too, the walk ends with the arrays: no depth.
    assert_eq!(
        quoted(&*pool, &chain, MINT_A, 100_000_000_000),
        Err(Refusal::NoDepth)
    );
    // What is at an array's address and is no array of the pool's.
    for (label, owner, bytes) in [
        ("another program's", TOKEN_PROGRAM, array(0, false, &[])),
        ("another pool's", PROGRAM, array_of(&key(77), 0, false, &[])),
        ("another first tick's", PROGRAM, array(704, false, &[])),
        ("an oracle", PROGRAM, oracle(50, 8)),
        ("cut short", PROGRAM, array(0, false, &[])[..9_987].to_vec()),
        (
            "the System program's, with data",
            SYSTEM_PROGRAM,
            vec![0; 8],
        ),
    ] {
        let odd = chain.clone().with(array_key(0), owner, &bytes);
        assert!(
            matches!(
                quoted(&*pool, &odd, MINT_A, 1_000),
                Err(Refusal::Degenerate(_))
            ),
            "{label}"
        );
        assert!(
            matches!(
                pool.leg(&request(MINT_A, 1_000, 1), &odd, &CLOCK),
                Err(Decline::Layout(_))
            ),
            "{label}: a leg"
        );
    }
    // An address somebody sent lamports to holds no array: as absent.
    let sent = chain.clone().with(array_key(0), SYSTEM_PROGRAM, &[]);
    assert_eq!(quoted(&*pool, &sent, MINT_A, 1_000), Ok(inside));
    // A tick whose bytes do not say whether it is initialized.
    let mut unreadable = array(0, false, &[(10, 5)]);
    unreadable[12 + 10 * 113] = 2;
    let odd = chain.clone().with(array_key(0), PROGRAM, &unreadable);
    assert!(matches!(
        quoted(&*pool, &odd, MINT_A, 100_000_000_000),
        Err(Refusal::Degenerate(_))
    ));
}

/// What the pool's own account rules out needs no other account, and the
/// clock is the chain's: not before the pool's last update, and not
/// before 1970.
#[test]
fn what_the_pool_itself_rules_out() {
    let no_spacing = Written {
        tick_spacing: 0,
        ..PLAIN
    };
    let chain = no_spacing.chain();
    let pool = open(&chain);
    assert!(matches!(
        quoted(&*pool, &chain, MINT_A, 5),
        Err(Refusal::Degenerate(_))
    ));
    assert!(matches!(
        pool.leg(&request(MINT_A, 5, 1), &chain, &CLOCK),
        Err(Decline::Layout(_))
    ));
    assert_eq!(pool.reads(&MINT_A, Walk::WIDEST, &chain), [oracle_key()]);
    for tick_current in [MAX_TICK + 1, MIN_TICK - 2, i32::MIN, i32::MAX] {
        let outside = Written {
            tick_current,
            sqrt_price: Some(1 << 64),
            ..PLAIN
        };
        let chain = outside.chain();
        let pool = open(&chain);
        for input in [MINT_A, MINT_B] {
            assert!(
                matches!(
                    quoted(&*pool, &chain, input, 5),
                    Err(Refusal::Degenerate(_))
                ),
                "{tick_current}"
            );
        }
    }
    // The clock: at the pool's last update it trades, a second before it
    // does not; nor before 1970.
    let chain = PLAIN.chain();
    let pool = open(&chain);
    let at = |unix_timestamp: i64| {
        pool.quote(&Query {
            accounts: &chain,
            clock: &Clock {
                unix_timestamp,
                ..CLOCK
            },
            input: MINT_A,
            amount: 1_000,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        })
    };
    assert!(at(NOW as i64 - 60).is_ok());
    assert!(matches!(at(NOW as i64 - 61), Err(Refusal::Degenerate(_))));
    assert!(matches!(at(-1), Err(Refusal::Degenerate(_))));
    let leg_at = |unix_timestamp: i64| {
        pool.leg(
            &request(MINT_A, 1_000, 1),
            &chain,
            &Clock {
                unix_timestamp,
                ..CLOCK
            },
        )
    };
    assert!(leg_at(NOW as i64 - 60).is_ok());
    assert!(matches!(leg_at(NOW as i64 - 61), Err(Decline::Layout(_))));
    // A price at the end of the scale that way does not start.
    let at_end = Written {
        tick_current: MAX_TICK,
        ..PLAIN
    };
    let chain = at_end.chain();
    let pool = open(&chain);
    assert_eq!(quoted(&*pool, &chain, MINT_B, 5), Err(Refusal::NoDepth));
    // The other way an atom of token A is worth more than a u64 of token
    // B there: the pool has no amount to send.
    assert_eq!(quoted(&*pool, &chain, MINT_A, 5), Err(Refusal::NoDepth));
    let high = Written {
        tick_current: 200_000,
        ..PLAIN
    };
    let chain = high.chain();
    let pool = open(&chain);
    assert!(quoted(&*pool, &chain, MINT_A, 5).is_ok());
    assert!(quoted(&*pool, &chain, MINT_B, 5_000_000_000).is_ok());
}

// --- the walk -------------------------------------------------------------------

/// A walk crosses the initialized ticks of its arrays in its order, in
/// either layout, from the place of the pool's tick: that place included
/// going down, the one after it going up. It ends on the far edge of its
/// last array, which it reaches and does not cross.
#[test]
fn a_walk_crosses_the_ticks_of_its_arrays_in_either_layout() {
    // The pool at tick 400 (place 50 of the array at 0). Ticks at the
    // places 50 and 30 below, 51 and 70 above; one in the array under it
    // and one in the array over it.
    let net = 100_000_000_000i128;
    for dynamic in [false, true] {
        let chain = PLAIN
            .chain()
            .with(
                array_key(0),
                PROGRAM,
                &array(0, dynamic, &[(30, net), (50, net), (51, -net), (70, -net)]),
            )
            .with(
                array_key(-704),
                PROGRAM,
                &array(-704, dynamic, &[(87, net)]),
            )
            .with(array_key(704), PROGRAM, &array(704, dynamic, &[(0, -net)]));
        let pool = open(&chain);
        // Turns by amount: the first tick each way is one turn away.
        let turns = |input: Address, amount: u64| {
            quoted(&*pool, &chain, input, amount).map(|q| q.walk_steps.unwrap())
        };
        // Downward the tick of the pool's own place is crossed first, on
        // a turn that trades nothing: the price is on it.
        assert_eq!(turns(MINT_A, 1_000), Ok(2), "{dynamic}");
        assert_eq!(turns(MINT_B, 1_000), Ok(1), "{dynamic}");
        // Everything to the ends: down, the ticks at 400, 240, −8 and the
        // edge of the last array; up, the ticks at 408, 560, 704 and the
        // edge.
        let all = |input: Address| {
            let mut most = 0;
            let (mut low, mut high) = (1u64, u64::MAX / 4);
            while low < high {
                let middle = low + (high - low) / 2 + 1;
                match turns(input, middle) {
                    Ok(walked) => {
                        most = most.max(walked);
                        low = middle;
                    }
                    Err(Refusal::NoDepth) => high = middle - 1,
                    Err(other) => panic!("{other}"),
                }
            }
            (most, low)
        };
        let (down_turns, down_depth) = all(MINT_A);
        let (up_turns, up_depth) = all(MINT_B);
        assert_eq!((down_turns, up_turns), (4, 4), "{dynamic}");
        assert_eq!(turns(MINT_A, down_depth + 1), Err(Refusal::NoDepth));
        assert_eq!(turns(MINT_B, up_depth + 1), Err(Refusal::NoDepth));
        // Narrower walks end sooner: on the edge of the first array, of
        // the second.
        let depth = |input: Address, walk: Walk| {
            let (mut low, mut high) = (1u64, u64::MAX / 4);
            while low < high {
                let middle = low + (high - low) / 2 + 1;
                match ask(&*pool, &chain, input, middle, Mode::ExactIn, walk) {
                    Ok(_) => low = middle,
                    Err(Refusal::NoDepth) => high = middle - 1,
                    Err(other) => panic!("{other}"),
                }
            }
            low
        };
        let (one, two) = (depth(MINT_A, Walk(1)), depth(MINT_A, Walk(2)));
        assert!(one < two && two < down_depth, "{one} {two} {down_depth}");
        assert_eq!(depth(MINT_A, Walk(3)), down_depth);
        assert_eq!(depth(MINT_A, Walk::WIDEST), down_depth);
        assert_eq!(
            ask(&*pool, &chain, MINT_A, 5, Mode::ExactIn, Walk(0)),
            Err(Refusal::NoDepth)
        );
        // The same amounts in both layouts.
        let fixed = PLAIN
            .chain()
            .with(
                array_key(0),
                PROGRAM,
                &array(0, false, &[(30, net), (50, net), (51, -net), (70, -net)]),
            )
            .with(array_key(-704), PROGRAM, &array(-704, false, &[(87, net)]))
            .with(array_key(704), PROGRAM, &array(704, false, &[(0, -net)]));
        let fixed_pool = open(&fixed);
        for input in [MINT_A, MINT_B] {
            for amount in [1_000u64, 3_000_000_000, down_depth.min(up_depth)] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    assert_eq!(
                        ask(&*pool, &chain, input, amount, mode, Walk::WIDEST),
                        ask(&*fixed_pool, &fixed, input, amount, mode, Walk::WIDEST),
                        "{input} {amount} {mode:?}"
                    );
                }
            }
        }
    }
}

/// The liquidity a walk meets is the ticks': a tick crossed downward
/// takes its net, one crossed upward adds it; and a tick behind the
/// pool's place is not one of the walk.
#[test]
fn a_walk_meets_the_liquidity_its_ticks_leave() {
    let net = 400_000_000_000i128;
    // Place 49 is under the pool's place and place 52 over it.
    let chain = PLAIN.chain().with(
        array_key(0),
        PROGRAM,
        &array(0, false, &[(49, net), (52, net)]),
    );
    let pool = open(&chain);
    let amount = 2_000_000_000;
    let down = quoted(&*pool, &chain, MINT_A, amount).unwrap();
    let up = quoted(&*pool, &chain, MINT_B, amount).unwrap();
    assert_eq!((down.walk_steps, up.walk_steps), (Some(2), Some(2)));
    // The same walk with the ticks' nets turned: more liquidity below,
    // less above.
    let turned = PLAIN.chain().with(
        array_key(0),
        PROGRAM,
        &array(0, false, &[(49, -net), (52, -net)]),
    );
    let turned_pool = open(&turned);
    assert!(
        quoted(&*turned_pool, &turned, MINT_A, amount)
            .unwrap()
            .amount
            > down.amount
    );
    assert!(
        quoted(&*turned_pool, &turned, MINT_B, amount)
            .unwrap()
            .amount
            < up.amount
    );
    // A tick that takes more than the range has is no state of the
    // program.
    let too_much = PLAIN.chain().with(
        array_key(0),
        PROGRAM,
        &array(0, false, &[(49, L as i128 + 1)]),
    );
    assert!(matches!(
        quoted(&*open(&too_much), &too_much, MINT_A, amount),
        Err(Refusal::Degenerate(_))
    ));
}

// --- the fee --------------------------------------------------------------------

/// The fee is the oracle's account's to say: none, the pool's own rate;
/// one, the rate adapts and a group of ticks is a turn; one that says
/// trading has not started, or is not the pool's, no quote.
#[test]
fn the_fee_is_the_pools_own_or_the_oracles() {
    let chain = PLAIN.chain();
    let pool = open(&chain);
    let amount = 3_000_000_000;
    let flat = quoted(&*pool, &chain, MINT_A, amount).unwrap();
    assert_eq!(flat.fee_mint, MINT_A);
    assert_eq!(flat.fee_amount, amount * 3_000 / 1_000_000);
    assert_eq!(
        quoted(&*pool, &chain, MINT_B, amount).unwrap().fee_mint,
        MINT_B
    );
    // With an oracle of groups of eight ticks, its references at the
    // pool's group.
    let adaptive = chain.clone().with(oracle_key(), PROGRAM, &oracle(50, 8));
    let with = quoted(&*pool, &adaptive, MINT_A, amount).unwrap();
    assert!(with.fee_amount > flat.fee_amount && with.amount < flat.amount);
    assert!(with.walk_steps > flat.walk_steps);
    // Whatever the pool's own account says of its fee tier.
    let tiered = Written {
        fee_tier_index: 1_031,
        ..PLAIN
    };
    let tiered_chain = tiered.chain();
    assert_eq!(
        quoted(&*open(&tiered_chain), &tiered_chain, MINT_A, amount),
        Ok(flat)
    );
    // Lamports at the oracle's address are no oracle.
    let sent = chain.clone().with(oracle_key(), SYSTEM_PROGRAM, &[]);
    assert_eq!(quoted(&*pool, &sent, MINT_A, amount), Ok(flat));
    // Trading starts at the clock: at it, a quote; a second later, none.
    let mut starts = oracle(50, 8);
    starts[40..48].copy_from_slice(&NOW.to_le_bytes());
    let on_time = chain.clone().with(oracle_key(), PROGRAM, &starts);
    assert_eq!(quoted(&*pool, &on_time, MINT_A, amount), Ok(with));
    starts[40..48].copy_from_slice(&(NOW + 1).to_le_bytes());
    let early = chain.clone().with(oracle_key(), PROGRAM, &starts);
    assert!(matches!(
        quoted(&*pool, &early, MINT_A, amount),
        Err(Refusal::Inactive(_))
    ));
    assert!(matches!(
        pool.leg(&request(MINT_A, amount, 1), &early, &CLOCK),
        Err(Decline::Layout(_))
    ));
    // What is at the oracle's address and is no oracle of the pool's.
    let mut another_pools = oracle(50, 8);
    another_pools[8..40].copy_from_slice(key(77).as_ref());
    for (label, owner, bytes) in [
        ("another program's", TOKEN_PROGRAM, oracle(50, 8)),
        ("another pool's", PROGRAM, another_pools),
        ("an array", PROGRAM, array(0, false, &[])),
        ("cut short", PROGRAM, oracle(50, 8)[..253].to_vec()),
        ("with groups of no ticks", PROGRAM, oracle(50, 0)),
        ("the System program's, with data", SYSTEM_PROGRAM, vec![1]),
    ] {
        let odd = chain.clone().with(oracle_key(), owner, &bytes);
        assert!(
            matches!(
                quoted(&*pool, &odd, MINT_A, amount),
                Err(Refusal::Degenerate(_))
            ),
            "{label}"
        );
        assert!(
            matches!(
                pool.leg(&request(MINT_A, amount, 1), &odd, &CLOCK),
                Err(Decline::Layout(_))
            ),
            "{label}: a leg"
        );
    }
    // A clock behind the oracle's is refused.
    let mut ahead = oracle(50, 8);
    ahead[82..90].copy_from_slice(&(NOW + 1).to_le_bytes());
    let behind = chain.clone().with(oracle_key(), PROGRAM, &ahead);
    assert!(matches!(
        quoted(&*pool, &behind, MINT_A, amount),
        Err(Refusal::Degenerate(_))
    ));
}

// --- mints under Token-2022 -----------------------------------------------------

/// A mint that withholds on a transfer is priced on both sides of the
/// pool: what arrives is priced going in, what is left is the answer
/// coming out; pinned, the pool sends what leaves the output whole and
/// the trader sends what leaves the pool its cost. The epoch chooses the
/// schedule. A mint that is paused does not trade, and one that calls a
/// program or does not transfer is not priced.
#[test]
fn a_mint_under_token_2022_is_priced_or_refused() {
    let base = PLAIN.chain();
    let flat = open(&base);
    let amount = 10_000_000u64;
    let plain_out = quoted(&*flat, &base, MINT_A, amount).unwrap().amount;
    let mint = |extensions: &[(u16, &[u8])]| extended_mint(extensions);
    // 3% on the way in: 97% of the amount is priced.
    let fee = fee_value(300, u64::MAX);
    let taxed_in = base
        .clone()
        .with(MINT_A, TOKEN_2022_PROGRAM, &mint(&[(1, &fee)]));
    let pool = open(&taxed_in);
    let in_quote = quoted(&*pool, &taxed_in, MINT_A, amount).unwrap();
    assert_eq!(
        in_quote.amount,
        quoted(&*flat, &base, MINT_A, amount - amount * 3 / 100)
            .unwrap()
            .amount
    );
    // The venue's fee is on what arrived.
    assert_eq!(
        in_quote.fee_amount,
        (amount - amount * 3 / 100) * 3_000 / 1_000_000
    );
    // 3% on the way out: 97% of what the pool sends, rounded against the
    // trader.
    let taxed_out = base
        .clone()
        .with(MINT_B, TOKEN_2022_PROGRAM, &mint(&[(1, &fee)]));
    let pool = open(&taxed_out);
    assert_eq!(
        quoted(&*pool, &taxed_out, MINT_A, amount).unwrap().amount,
        plain_out - (plain_out * 3).div_ceil(100)
    );
    // Pinned: what arrives is the amount asked, whichever side withholds.
    for chain in [&taxed_in, &taxed_out] {
        let pool = open(chain);
        for input in [MINT_A, MINT_B] {
            let cost = ask(
                &*pool,
                chain,
                input,
                1_000_000,
                Mode::ExactOut,
                Walk::WIDEST,
            )
            .unwrap();
            let back = quoted(&*pool, chain, input, cost.amount).unwrap();
            assert!(
                (1_000_000..1_000_000 + 40).contains(&back.amount),
                "{back:?}"
            );
            let less = quoted(&*pool, chain, input, cost.amount - 1).unwrap();
            assert!(less.amount < 1_000_000 + 40, "{less:?}");
        }
    }
    // An atom of which the mint withholds all: nothing to trade.
    assert_eq!(
        quoted(&*open(&taxed_in), &taxed_in, MINT_A, 1),
        Err(Refusal::NoDepth)
    );
    // The newer schedule from its epoch on: 3% until epoch 1,090, none
    // from there, or the other way round.
    let mut schedules = fee_value(300, u64::MAX);
    schedules[90..98].copy_from_slice(&1_090u64.to_le_bytes());
    schedules[106..108].copy_from_slice(&0u16.to_le_bytes());
    let by_epoch = base
        .clone()
        .with(MINT_A, TOKEN_2022_PROGRAM, &mint(&[(1, &schedules)]));
    let pool = open(&by_epoch);
    let at_epoch = |epoch: u64| {
        pool.quote(&Query {
            accounts: &by_epoch,
            clock: &Clock { epoch, ..CLOCK },
            input: MINT_A,
            amount,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        })
        .unwrap()
        .amount
    };
    assert_eq!(at_epoch(1_089), in_quote.amount);
    assert_eq!(at_epoch(1_090), plain_out);
    assert_eq!(at_epoch(1_091), plain_out);
    // The extension at no fee changes no amount.
    let free = base
        .clone()
        .with(MINT_A, TOKEN_2022_PROGRAM, &mint(&[(1, &fee_value(0, 0))]));
    assert_eq!(
        quoted(&*open(&free), &free, MINT_A, amount).unwrap().amount,
        plain_out
    );
    // Not held, the mint is named: what it withholds is not known.
    let unheld = taxed_in.clone().without(&MINT_A);
    assert_eq!(
        quoted(&*open(&taxed_in), &unheld, MINT_A, amount),
        Err(Refusal::NotHeld(MINT_A))
    );
    assert_eq!(
        quoted(&*open(&taxed_in), &unheld, MINT_B, amount),
        Err(Refusal::NotHeld(MINT_A))
    );
    // Paused, calling a program, or not transferable: no quote, no leg.
    let mut paused = [0u8; 33];
    paused[32] = 1;
    let mut hooked = [0u8; 64];
    hooked[32..].fill(7);
    for (label, extensions, inactive) in [
        ("paused", vec![(26u16, &paused[..])], true),
        ("calling a program", vec![(14, &hooked[..])], false),
        ("not transferable", vec![(9, &[][..])], false),
    ] {
        for side in [MINT_A, MINT_B] {
            let chain = base
                .clone()
                .with(side, TOKEN_2022_PROGRAM, &mint(&extensions));
            let pool = open(&chain);
            for input in [MINT_A, MINT_B] {
                let refusal = quoted(&*pool, &chain, input, amount).unwrap_err();
                assert_eq!(
                    (
                        matches!(refusal, Refusal::Inactive(_)),
                        matches!(refusal, Refusal::Unsupported(_))
                    ),
                    (inactive, !inactive),
                    "{label}: {refusal}"
                );
                assert!(
                    matches!(
                        pool.leg(&request(input, amount, 1), &chain, &CLOCK),
                        Err(Decline::Layout(_))
                    ),
                    "{label}: a leg"
                );
            }
        }
    }
    // The same extensions armed with nothing: not paused, no program.
    let idle = base.clone().with(
        MINT_A,
        TOKEN_2022_PROGRAM,
        &mint(&[(26, &[0u8; 33]), (14, &[0u8; 64])]),
    );
    assert_eq!(
        quoted(&*open(&idle), &idle, MINT_A, amount).unwrap().amount,
        plain_out
    );
}

// --- the leg --------------------------------------------------------------------

/// `swap` for a pool of two mints of the token program: eleven accounts
/// in the program's order, the three arrays of the swap's direction, the
/// trader read-only and the only signer, the oracle read-only without an
/// adaptive fee and written with one.
#[test]
fn a_swap_is_the_instruction_with_the_arrays_of_its_direction() {
    let chain = PLAIN.chain();
    let pool = open(&chain);
    let ata = |owner: &Address, mint: &Address| pda::ata(owner, &TOKEN_PROGRAM, mint).unwrap();
    for (input, a_to_b, arrays) in [
        (
            MINT_A,
            true,
            [array_key(0), array_key(-704), array_key(-1_408)],
        ),
        (
            MINT_B,
            false,
            [array_key(0), array_key(704), array_key(1_408)],
        ),
    ] {
        let leg = pool
            .leg(&request(input, 1_000_000, 990_000), &chain, &CLOCK)
            .unwrap();
        let ix = &leg.swap;
        assert_eq!(ix.program_id, PROGRAM);
        assert_eq!(ix.data.len(), 42);
        assert_eq!(ix.data[..8], instruction::SWAP);
        assert_eq!(ix.data[8..16], 1_000_000u64.to_le_bytes());
        // The request's minimum: 1% under the quoted output.
        assert_eq!(ix.data[16..24], 980_100u64.to_le_bytes());
        assert_eq!(ix.data[24..40], [0u8; 16], "no price limit");
        assert_eq!(ix.data[40..42], [1, u8::from(a_to_b)]);
        let (r, w, s) = ((false, false), (false, true), (true, false));
        let expected: Vec<(Address, (bool, bool))> = vec![
            (TOKEN_PROGRAM, r),
            (TRADER, s),
            (POOL, w),
            (ata(&TRADER, &MINT_A), w),
            (VAULT_A, w),
            (ata(&TRADER, &MINT_B), w),
            (VAULT_B, w),
            (arrays[0], w),
            (arrays[1], w),
            (arrays[2], w),
            (oracle_key(), r),
        ];
        let built: Vec<(Address, (bool, bool))> = ix
            .accounts
            .iter()
            .map(|m| (m.pubkey, (m.is_signer, m.is_writable)))
            .collect();
        assert_eq!(built, expected, "{a_to_b}");
        let (source, destination) = if a_to_b {
            (ata(&TRADER, &MINT_A), ata(&TRADER, &MINT_B))
        } else {
            (ata(&TRADER, &MINT_B), ata(&TRADER, &MINT_A))
        };
        assert_eq!((leg.source, leg.destination), (source, destination));
        assert_eq!(leg.amount_in_at, Some(8));
        assert_eq!(
            (leg.input_token_program, leg.output_token_program),
            (TOKEN_PROGRAM, TOKEN_PROGRAM)
        );
        assert!(leg.before.is_empty());
        assert_eq!(leg.payer_rent, 0);
        assert_eq!(
            leg.token_accounts
                .iter()
                .map(|t| (t.address, t.owner, t.mint, t.token_program))
                .collect::<Vec<_>>(),
            vec![
                (source, TRADER, input, TOKEN_PROGRAM),
                (
                    destination,
                    TRADER,
                    if a_to_b { MINT_B } else { MINT_A },
                    TOKEN_PROGRAM
                ),
            ]
        );
    }
    // With an oracle the swap writes it.
    let adaptive = chain.clone().with(oracle_key(), PROGRAM, &oracle(50, 8));
    let leg = pool
        .leg(&request(MINT_A, 1_000_000, 990_000), &adaptive, &CLOCK)
        .unwrap();
    let last = leg.swap.accounts.last().unwrap();
    assert_eq!((last.pubkey, last.is_writable), (oracle_key(), true));
    // Lamports at its address are no oracle: read-only.
    let sent = chain.clone().with(oracle_key(), SYSTEM_PROGRAM, &[]);
    let leg = pool
        .leg(&request(MINT_A, 1_000_000, 990_000), &sent, &CLOCK)
        .unwrap();
    assert!(!leg.swap.accounts.last().unwrap().is_writable);
    // Not held on a pool of an adaptive fee tier, the oracle is named:
    // its flag is not known.
    let tiered = Written {
        fee_tier_index: 1_031,
        ..PLAIN
    }
    .chain();
    let unheld = tiered.clone().without(&oracle_key());
    assert_eq!(
        open(&tiered)
            .leg(&request(MINT_A, 1_000_000, 990_000), &unheld, &CLOCK)
            .err(),
        Some(Decline::NotHeld(oracle_key()))
    );
}

/// `swap_v2` for a pool with a mint under Token-2022: fifteen accounts,
/// each side under its own token program, the oracle written on every
/// pool; and each of the wallet's accounts derived under its side's
/// program.
#[test]
fn a_pool_with_a_mint_under_token_2022_trades_by_swap_v2() {
    let chain = PLAIN
        .chain()
        .with(MINT_B, TOKEN_2022_PROGRAM, &extended_mint(&[]));
    let pool = open(&chain);
    let leg = pool
        .leg(&request(MINT_B, 1_000_000, 990_000), &chain, &CLOCK)
        .unwrap();
    let ix = &leg.swap;
    assert_eq!(ix.data.len(), 43);
    assert_eq!(ix.data[..8], instruction::SWAP_V2);
    assert_eq!(ix.data[40..43], [1, 0, 0]);
    let account_a = pda::ata(&TRADER, &TOKEN_PROGRAM, &MINT_A).unwrap();
    let account_b = pda::ata(&TRADER, &TOKEN_2022_PROGRAM, &MINT_B).unwrap();
    let (r, w, s) = ((false, false), (false, true), (true, false));
    let expected: Vec<(Address, (bool, bool))> = vec![
        (TOKEN_PROGRAM, r),
        (TOKEN_2022_PROGRAM, r),
        (MEMO_PROGRAM, r),
        (TRADER, s),
        (POOL, w),
        (MINT_A, r),
        (MINT_B, r),
        (account_a, w),
        (VAULT_A, w),
        (account_b, w),
        (VAULT_B, w),
        (array_key(0), w),
        (array_key(704), w),
        (array_key(1_408), w),
        (oracle_key(), w),
    ];
    let built: Vec<(Address, (bool, bool))> = ix
        .accounts
        .iter()
        .map(|m| (m.pubkey, (m.is_signer, m.is_writable)))
        .collect();
    assert_eq!(built, expected);
    assert_eq!((leg.source, leg.destination), (account_b, account_a));
    assert_eq!(
        (leg.input_token_program, leg.output_token_program),
        (TOKEN_2022_PROGRAM, TOKEN_PROGRAM)
    );
    // Token-2022 on side A alone, too.
    let other = PLAIN
        .chain()
        .with(MINT_A, TOKEN_2022_PROGRAM, &extended_mint(&[]));
    let leg = open(&other)
        .leg(&request(MINT_A, 1_000_000, 990_000), &other, &CLOCK)
        .unwrap();
    assert_eq!(leg.swap.accounts.len(), 15);
    assert_eq!(leg.swap.accounts[0].pubkey, TOKEN_2022_PROGRAM);
    assert_eq!(leg.swap.accounts[1].pubkey, TOKEN_PROGRAM);
    // The mint not held: the leg names it.
    let unheld = chain.clone().without(&MINT_B);
    assert_eq!(
        pool.leg(&request(MINT_B, 1_000_000, 990_000), &unheld, &CLOCK)
            .err(),
        Some(Decline::NotHeld(MINT_B))
    );
}

/// An exact-out leg pins the output and caps the input by the request's
/// own ceiling, and goes verbatim; a leg for another wallet pays that
/// wallet's account and takes from the trader's; a payer is no account
/// of the swap.
#[test]
fn a_leg_pins_the_output_and_pays_another_wallet() {
    let chain = PLAIN.chain();
    let pool = open(&chain);
    let pinned = LegReq {
        mode: Mode::ExactOut,
        ..request(MINT_A, 1_000_000, 990_000)
    };
    let leg = pool.leg(&pinned, &chain, &CLOCK).unwrap();
    assert_eq!(leg.swap.data[8..16], 990_000u64.to_le_bytes());
    // 1% over the quoted input.
    assert_eq!(leg.swap.data[16..24], 1_010_000u64.to_le_bytes());
    assert_eq!(leg.swap.data[40..42], [0, 1]);
    assert_eq!(leg.amount_in_at, None);
    // No slippage, and all of it: the request's own number each time.
    let exact = LegReq {
        slippage_bps: 0,
        ..request(MINT_A, 1_000_000, 990_000)
    };
    assert_eq!(
        pool.leg(&exact, &chain, &CLOCK).unwrap().swap.data[16..24],
        990_000u64.to_le_bytes()
    );
    let any = LegReq {
        slippage_bps: 10_000,
        ..exact
    };
    assert_eq!(
        pool.leg(&any, &chain, &CLOCK).unwrap().swap.data[16..24],
        [0u8; 8]
    );
    // Another wallet.
    let theirs = LegReq {
        recipient: OTHER_WALLET,
        payer: PAYER,
        ..request(MINT_A, 1_000_000, 990_000)
    };
    let leg = pool.leg(&theirs, &chain, &CLOCK).unwrap();
    let source = pda::ata(&TRADER, &TOKEN_PROGRAM, &MINT_A).unwrap();
    let destination = pda::ata(&OTHER_WALLET, &TOKEN_PROGRAM, &MINT_B).unwrap();
    assert_eq!((leg.source, leg.destination), (source, destination));
    assert_eq!(leg.swap.accounts[3].pubkey, source);
    assert_eq!(leg.swap.accounts[5].pubkey, destination);
    assert_eq!(leg.token_accounts[1].owner, OTHER_WALLET);
    assert!(leg
        .swap
        .accounts
        .iter()
        .all(|meta| meta.pubkey != PAYER && meta.pubkey != OTHER_WALLET));
    // Upward the wallet's accounts change places: token A is paid.
    let theirs = LegReq {
        recipient: OTHER_WALLET,
        ..request(MINT_B, 1_000_000, 990_000)
    };
    let leg = pool.leg(&theirs, &chain, &CLOCK).unwrap();
    assert_eq!(
        leg.swap.accounts[3].pubkey,
        pda::ata(&OTHER_WALLET, &TOKEN_PROGRAM, &MINT_A).unwrap()
    );
    assert_eq!(
        leg.swap.accounts[5].pubkey,
        pda::ata(&TRADER, &TOKEN_PROGRAM, &MINT_B).unwrap()
    );
    // Mints that are not the pool's two, or the same one twice.
    for (input, output) in [(MINT_A, MINT_A), (MINT_A, key(99)), (key(99), MINT_B)] {
        let odd = LegReq {
            input,
            output,
            ..request(MINT_A, 5, 1)
        };
        assert!(matches!(
            pool.leg(&odd, &chain, &CLOCK),
            Err(Decline::Layout(_))
        ));
    }
    // The pool keeps to its descriptor.
    for input in [MINT_A, MINT_B] {
        let quote = quoted(&*pool, &chain, input, 1_000_000).unwrap();
        let req = LegReq {
            slippage_bps: 0,
            walk_steps: quote.walk_steps,
            ..request(input, 1_000_000, quote.amount)
        };
        check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
    }
}

/// A leg names the arrays the caller holds, in the swap's order, and its
/// last one again in the places left: fewer where the caller holds
/// fewer, where the request says so, and where the pool has no more.
#[test]
fn a_leg_names_the_arrays_held_and_its_last_one_again() {
    let chain = PLAIN.chain();
    let pool = open(&chain);
    let arrays = |leg: &dad_venue::Leg| -> Vec<Address> {
        leg.swap.accounts[7..10]
            .iter()
            .map(|meta| meta.pubkey)
            .collect()
    };
    let req = request(MINT_A, 1_000, 1);
    let (first, second, third) = (array_key(0), array_key(-704), array_key(-1_408));
    assert_eq!(
        arrays(&pool.leg(&req, &chain, &CLOCK).unwrap()),
        [first, second, third]
    );
    // By the request.
    let narrow = |walk: Walk| pool.leg(&LegReq { walk, ..req }, &chain, &CLOCK);
    assert_eq!(arrays(&narrow(Walk(2)).unwrap()), [first, second, second]);
    assert_eq!(arrays(&narrow(Walk(1)).unwrap()), [first, first, first]);
    assert!(matches!(narrow(Walk(0)), Err(Decline::Layout(_))));
    // By what the caller holds: the third, the second, the first not
    // held.
    let held = chain.clone().knowing_only(&[oracle_key(), first, second]);
    assert_eq!(
        arrays(&pool.leg(&req, &held, &CLOCK).unwrap()),
        [first, second, second]
    );
    let held = chain.clone().knowing_only(&[oracle_key(), first]);
    assert_eq!(
        arrays(&pool.leg(&req, &held, &CLOCK).unwrap()),
        [first, first, first]
    );
    let held = chain.clone().knowing_only(&[oracle_key()]);
    assert_eq!(
        pool.leg(&req, &held, &CLOCK).err(),
        Some(Decline::NotHeld(first))
    );
    // By the pool: at the low end of the scale it has one array that way.
    let low = Written {
        tick_spacing: 64,
        tick_current: MIN_TICK + 10,
        ..PLAIN
    };
    let chain = low.chain();
    let lowest = array_key(-444_928);
    assert_eq!(
        arrays(&open(&chain).leg(&req, &chain, &CLOCK).unwrap()),
        [lowest, lowest, lowest]
    );
}

/// What a leg declares: the most a transaction has without the turns of
/// its quote, and with them the sum of what the swap is made of. Each
/// part moves the number by what it is: a try of the oracle's address,
/// an array that is not there or not named, a turn by the sign and the
/// bits of its tick and the layout of its array, the places passed on
/// the way, a reward, an oracle, a mint's extensions, a memo.
#[test]
fn a_leg_declares_the_sum_of_what_its_swap_is_made_of() {
    let net = 1_000i128;
    // Ticks at places 40 and 20 below the pool's place, 60 and 80 above.
    let ticks = [(20usize, net), (40, net), (60, -net), (80, -net)];
    let made = |dynamic: bool| {
        PLAIN
            .chain()
            .with(array_key(0), PROGRAM, &array(0, dynamic, &ticks))
            .with(array_key(-704), PROGRAM, &array(-704, dynamic, &[]))
            .with(array_key(-1_408), PROGRAM, &array(-1_408, dynamic, &[]))
            .with(array_key(704), PROGRAM, &array(704, dynamic, &[]))
            .with(array_key(1_408), PROGRAM, &array(1_408, dynamic, &[]))
    };
    let chain = made(false);
    let pool = open(&chain);
    let declared = |pool: &dyn Pool, chain: &Chain, req: &LegReq| {
        pool.leg(req, chain, &CLOCK).unwrap().compute_units
    };
    let turns = |input: Address, walk_steps: u16| LegReq {
        walk_steps: Some(walk_steps),
        ..request(input, 1_000_000, 1)
    };
    // Without the turns: not known.
    let unknown = LegReq {
        walk_steps: None,
        ..request(MINT_A, 1_000_000, 1)
    };
    assert_eq!(declared(&*pool, &chain, &unknown), 1_400_000);
    // The oracle's bump is the pool's address's.
    let oracle_tries = 1_500 * u32::from(255 - program::oracle(&POOL).unwrap().1);
    // One turn downward, the input pinned: token A moves the price. The
    // tick at place 40 (tick 320: two bits) is eleven places away, and
    // the tick the swap lands on is any from 320 to 400: 383 has eight
    // bits.
    let base = 19_900 + oracle_tries;
    let one_down = base + 4_800 + 5_900 + 233 * (2 + 8) + 15 * 11;
    assert_eq!(declared(&*pool, &chain, &turns(MINT_A, 1)), one_down);
    // Upward the input is token B: the tick at place 60 (tick 480: four
    // bits) is ten places away; from 400 to 480, 447 has eight bits.
    let one_up = base + 5_900 + 233 * (4 + 8) + 15 * 10;
    assert_eq!(declared(&*pool, &chain, &turns(MINT_B, 1)), one_up);
    // Pinned, the token that moves the price changes sides, and a turn
    // costs 250 less.
    let pinned = |input: Address, walk_steps: u16| LegReq {
        mode: Mode::ExactOut,
        ..turns(input, walk_steps)
    };
    assert_eq!(
        declared(&*pool, &chain, &pinned(MINT_A, 1)),
        one_down - 4_800 - 250
    );
    assert_eq!(
        declared(&*pool, &chain, &pinned(MINT_B, 1)),
        one_up + 4_800 - 250
    );
    // Two turns downward: the tick at place 20 (tick 160: two bits),
    // twenty places further; from 160 to 400, 255 has eight bits.
    let two_down = base + 4_800 + 2 * 5_900 + 233 * (2 + 2 + 8) + 15 * 31;
    assert_eq!(declared(&*pool, &chain, &turns(MINT_A, 2)), two_down);
    // Three: the next tick is the far edge of the last array, tick
    // −1,408, under zero: every place of the three arrays is passed, and
    // no tick over zero has more bits than 255.
    let three_down = base + 4_800 + 2 * 5_900 + 7_300 + 233 * (2 + 2 + 8) + 15 * (51 + 88 + 88);
    assert_eq!(declared(&*pool, &chain, &turns(MINT_A, 3)), three_down);
    // More turns than the walk has ticks: turns under zero, where the
    // walk can stop under it.
    assert_eq!(
        declared(&*pool, &chain, &turns(MINT_A, 5)),
        three_down + 2 * 7_300
    );
    // Upward nothing is under zero: the tick at place 80 is 640 (two
    // bits), the edge is the last tick of the third array, 2,111 (seven
    // bits), and from 400 to 2,111, 2,047 has eleven.
    let three_up = base + 3 * 5_900 + 233 * (4 + 2 + 7 + 11) + 15 * (37 + 88 + 88);
    assert_eq!(declared(&*pool, &chain, &turns(MINT_B, 3)), three_up);
    assert_eq!(
        declared(&*pool, &chain, &turns(MINT_B, 4)),
        three_up + 5_900
    );

    // Dynamic arrays: a place costs 38, and a tick of one 900 more.
    let dynamic = made(true);
    assert_eq!(
        declared(&*pool, &dynamic, &turns(MINT_A, 2)),
        two_down + 2 * 900 + (38 - 15) * 31
    );
    // The arrays after the first not on chain: 1,750 each at a first
    // try, and 1,500 for each try more.
    let tries = |start_tick: i32| {
        1_500 * u32::from(255 - program::tick_array(&POOL, start_tick).unwrap().1)
    };
    let alone = chain
        .clone()
        .knowing_absent(array_key(-704))
        .knowing_absent(array_key(-1_408));
    assert_eq!(
        declared(&*pool, &alone, &turns(MINT_A, 1)),
        one_down + 2 * 1_750 + tries(-704) + tries(-1_408)
    );
    // Not named: the program derives the first it misses, and no other.
    let narrow = LegReq {
        walk: Walk(1),
        ..turns(MINT_A, 1)
    };
    assert_eq!(
        declared(&*pool, &chain, &narrow),
        one_down + 1_750 + tries(-704)
    );
    let held = chain.clone().knowing_only(&[oracle_key()]);
    let unheld = held.without(&array_key(-1_408));
    assert_eq!(
        declared(&*pool, &unheld, &turns(MINT_A, 1)),
        one_down + 1_750 + tries(-1_408)
    );
    // The first array not on chain: nothing to pass, and the walk's
    // first tick is the far edge of the last array.
    let empty = chain.clone().knowing_absent(array_key(0));
    assert_eq!(
        declared(&*pool, &empty, &turns(MINT_A, 1)),
        base + 4_800 + 7_300 + 233 * 8 + 15 * (88 + 88) + 1_750 + tries(0)
    );
    // Each reward of the pool, once a swap and at each tick its turns are
    // headed for: one here, and two on a walk of three turns, whose last
    // is headed for the end of the arrays.
    let rewarded = Written {
        rewards: 2,
        ..PLAIN
    };
    let with_rewards = made(false).with(POOL, PROGRAM, &rewarded.bytes());
    assert_eq!(
        declared(&*open(&with_rewards), &with_rewards, &turns(MINT_A, 1)),
        one_down + 2 * 1_020 + 2 * 9
    );
    assert_eq!(
        declared(&*open(&with_rewards), &with_rewards, &turns(MINT_A, 3))
            - declared(&*open(&made(false)), &made(false), &turns(MINT_A, 3)),
        2 * 1_020 + 2 * 9 * 2
    );
    // An oracle: itself and each turn; its groups' edges priced twice a
    // turn (tick 400 has three bits, 392 has three), and once a swap the
    // edges of the groups it walks one by one and the size of a major
    // swap (eight ticks: one bit).
    let adaptive = chain.clone().with(oracle_key(), PROGRAM, &oracle(50, 8));
    let of_oracle = declared(&*pool, &adaptive, &turns(MINT_A, 1)) - one_down;
    assert_eq!(of_oracle % 233, (6_000 + 650) % 233);
    assert!(
        (6_000 + 650 + 233 * 7..6_000 + 650 + 233 * 40).contains(&of_oracle),
        "{of_oracle}"
    );
    // A mint under Token-2022: the other instruction, the side, and its
    // extensions; the transfer fee's much more; a memo where the account
    // paid into is not held, and none where it is known not to be made.
    let extended = chain.clone().with(
        MINT_B,
        TOKEN_2022_PROGRAM,
        &extended_mint(&[(18, &[0u8; 64]), (12, &[0u8; 32])]),
    );
    let v2 = open(&extended);
    let side = 4_000 + 3_300 + 1_500 + 550;
    assert_eq!(declared(&*v2, &extended, &turns(MINT_B, 1)), one_up + side);
    let destination = pda::ata(&TRADER, &TOKEN_2022_PROGRAM, &MINT_B).unwrap();
    let unknown = extended.clone().knowing_only(&[oracle_key()]);
    assert_eq!(
        declared(&*v2, &unknown, &turns(MINT_A, 1)),
        one_down + side + 7_300
    );
    assert_eq!(
        declared(&*v2, &extended, &turns(MINT_A, 1)),
        one_down + side
    );
    // The account there: by its own extension.
    let mut account = vec![0u8; 165];
    account.extend_from_slice(&[2, 8, 0, 1, 0, 1]);
    let asks = extended
        .clone()
        .with(destination, TOKEN_2022_PROGRAM, &account);
    assert_eq!(
        declared(&*v2, &asks, &turns(MINT_A, 1)),
        one_down + side + 7_300
    );
    account[170] = 0;
    let asks_not = extended
        .clone()
        .with(destination, TOKEN_2022_PROGRAM, &account);
    assert_eq!(
        declared(&*v2, &asks_not, &turns(MINT_A, 1)),
        one_down + side
    );
    let taxed = chain.clone().with(
        MINT_B,
        TOKEN_2022_PROGRAM,
        &extended_mint(&[(1, &fee_value(300, u64::MAX))]),
    );
    assert_eq!(
        declared(&*open(&taxed), &taxed, &turns(MINT_B, 1)),
        one_up + 4_000 + 3_300 + 1_500 + 17_000
    );
    let both = taxed.with(
        MINT_A,
        TOKEN_2022_PROGRAM,
        &extended_mint(&[(1, &fee_value(300, u64::MAX))]),
    );
    assert_eq!(
        declared(&*open(&both), &both, &turns(MINT_B, 1)),
        one_up + 4_000 + 2 * (3_300 + 1_500 + 17_000) + 4_300
    );
}

// --- a pool that is followed ------------------------------------------------------

/// Every answer of a pool on `chain`, as one string.
fn all_answers(pool: &Arc<dyn Pool>, chain: &Chain) -> String {
    let mut out = String::new();
    for input in [MINT_A, MINT_B] {
        out += &format!("{:?}", pool.reads(&input, Walk::WIDEST, chain));
        for amount in [1u64, 1_000, 1_000_000, 3_000_000_000, 400_000_000_000] {
            for mode in [Mode::ExactIn, Mode::ExactOut] {
                for walk in [Walk(1), Walk::WIDEST] {
                    out += &format!("{:?}", ask(&**pool, chain, input, amount, mode, walk));
                }
            }
            let leg = pool.leg(&request(input, amount, 1), chain, &CLOCK);
            out += &format!("{leg:?}");
        }
    }
    out
}

/// **A pool followed along a moving price answers as one opened from
/// nothing**, at every state, and derives no address once it has walked
/// its arrays: the window of kept addresses goes with it, and is laid
/// again when the price leaves it. Under another tick spacing the same
/// ticks are other arrays, and nothing is kept.
#[test]
fn a_pool_followed_along_a_moving_price_answers_as_one_opened_from_nothing() {
    let net = 200_000_000_000i128;
    let state = |tick_current: i32, tick_spacing: u16| Written {
        tick_current,
        tick_spacing,
        ..PLAIN
    };
    let chain_at = |tick_current: i32, tick_spacing: u16| {
        let span = 88 * i32::from(tick_spacing);
        let own = tick_current.div_euclid(span);
        let mut chain = state(tick_current, tick_spacing).chain();
        for index in own - 3..=own + 4 {
            chain = chain.with(
                array_key(index * span),
                PROGRAM,
                &array(index * span, index % 2 == 0, &[(10, net), (70, -net)]),
            );
        }
        chain
    };
    let first = chain_at(400, 8);
    let mut followed = open(&first);
    let _ = all_answers(&followed, &first);
    // The price moves by less than an array, by a few, and far; down and
    // up; across zero.
    for tick_current in [
        401, 399, 1_100, 2_900, 3_500, 3_400, -20, -5_000, 60_000, 59_000,
    ] {
        let chain = chain_at(tick_current, 8);
        let derived = pda::count::derived();
        let again = followed
            .reopen(&chain)
            .expect("the module opens a pool again")
            .unwrap();
        assert_eq!(
            pda::count::derived(),
            derived,
            "{tick_current}: opening again derives none"
        );
        let fresh = open(&chain);
        assert_eq!(
            all_answers(&again, &chain),
            all_answers(&fresh, &chain),
            "tick {tick_current}"
        );
        // Its arrays walked once, a quote derives no address.
        let derived = pda::count::derived();
        for input in [MINT_A, MINT_B] {
            let _ = quoted(&*again, &chain, input, 3_000_000_000);
            let _ = quoted(&*again, &chain, input, 400_000_000_000);
        }
        assert_eq!(
            pda::count::derived(),
            derived,
            "{tick_current}: a quote derives none"
        );
        followed = again;
    }
    // Another spacing: the pool is opened again all the same, and
    // answers as a new one.
    let other = chain_at(400, 64);
    let again = followed.reopen(&other).unwrap().unwrap();
    assert_eq!(
        all_answers(&again, &other),
        all_answers(&open(&other), &other)
    );
    // What refuses an opening refuses an opening again.
    let gone = first.clone().without(&MINT_A);
    assert_eq!(
        followed.reopen(&gone).unwrap().err(),
        Some(Refusal::NotHeld(MINT_A))
    );
    let not_a_pool = first.clone().with(POOL, PROGRAM, &array(0, false, &[]));
    assert!(matches!(
        followed.reopen(&not_a_pool).unwrap(),
        Err(Refusal::Degenerate(_))
    ));
}

/// The first quote of a pool just opened derives the address of the
/// array it walks, once; a pool's opening derives its oracle's.
#[test]
fn a_pool_derives_its_oracle_once_and_each_array_once() {
    let chain = PLAIN.chain();
    let before = pda::count::derived();
    let pool = open(&chain);
    assert_eq!(pda::count::derived(), before + 1, "the oracle's");
    let before = pda::count::derived();
    let _ = quoted(&*pool, &chain, MINT_A, 1_000);
    assert_eq!(pda::count::derived(), before + 3, "three arrays downward");
    let _ = quoted(&*pool, &chain, MINT_A, 1_000);
    let _ = quoted(&*pool, &chain, MINT_A, 100_000_000_000);
    assert_eq!(pda::count::derived(), before + 3);
    // Upward the first array is the same one: two more.
    let _ = quoted(&*pool, &chain, MINT_B, 1_000);
    assert_eq!(pda::count::derived(), before + 5);
    let _ = pool.reads(&MINT_B, Walk::WIDEST, &chain);
    let _ = pool
        .leg(&request(MINT_A, 1_000, 1), &chain, &CLOCK)
        .unwrap();
    assert_eq!(
        pda::count::derived(),
        before + 5 + 2,
        "the wallet's two accounts"
    );
}

// --- the price before a swap moves it ---------------------------------------------

/// **The spot answer of a pool**: the price where the next atom trades,
/// the fee of that turn taken; refused as a quote is for what the pool
/// is, never for the amount but zero; and no quote beats it.
#[test]
fn the_spot_answer_is_the_price_of_the_next_atom() {
    let net = 300_000_000_000i128;
    let chain = PLAIN.chain().with(
        array_key(0),
        PROGRAM,
        &array(0, false, &[(40, net), (60, -net)]),
    );
    let pool = Whirlpool::at(POOL, &chain).unwrap();
    let spot = |pool: &Whirlpool, chain: &Chain, input: Address, amount: u64, mode: Mode| {
        pool.at_spot(&Query {
            accounts: chain,
            clock: &CLOCK,
            input,
            amount,
            mode,
            walk: Walk::WIDEST,
        })
    };
    // Tick 400: the price of token A is 1.0001⁴⁰⁰ = 1.0408 of token B,
    // and 0.3% is the pool's.
    // 1,000,000 x 1.040808... x 0.997 = 1,037,686.27, rounded up; the
    // other way 957,908.99, rounded up; and each back, rounded down.
    assert_eq!(
        spot(&pool, &chain, MINT_A, 1_000_000, Mode::ExactIn),
        Ok(1_037_687)
    );
    assert_eq!(
        spot(&pool, &chain, MINT_B, 1_000_000, Mode::ExactIn),
        Ok(957_909)
    );
    assert_eq!(
        spot(&pool, &chain, MINT_A, 1_037_687, Mode::ExactOut),
        Ok(1_000_000)
    );
    assert_eq!(
        spot(&pool, &chain, MINT_B, 957_909, Mode::ExactOut),
        Ok(1_000_000)
    );
    // No quote beats it, at any size, and small ones reach it.
    for input in [MINT_A, MINT_B] {
        for amount in [1u64, 10, 1_000, 1_000_000, 1_000_000_000, 5_000_000_000] {
            let at = spot(&pool, &chain, input, amount, Mode::ExactIn).unwrap();
            let paid = quoted(&pool, &chain, input, amount).unwrap().amount;
            assert!(paid <= at, "{input} {amount}: {paid} beats {at}");
            if amount <= 1_000_000 {
                assert!(at - paid <= 3, "{input} {amount}: {paid} against {at}");
            }
            let cost = ask(
                &pool,
                &chain,
                input,
                paid.max(1),
                Mode::ExactOut,
                Walk::WIDEST,
            )
            .unwrap()
            .amount;
            assert!(cost >= spot(&pool, &chain, input, paid.max(1), Mode::ExactOut).unwrap());
        }
        // Past the pool's depth there is no quote, and a price all the
        // same.
        assert_eq!(
            quoted(&pool, &chain, input, u64::MAX / 2),
            Err(Refusal::NoDepth)
        );
        assert!(spot(&pool, &chain, input, u64::MAX / 2, Mode::ExactIn).is_ok());
    }
    // The refusals of a quote for what the pool is.
    assert!(matches!(
        spot(&pool, &chain, MINT_A, 0, Mode::ExactIn),
        Err(Refusal::Degenerate("zero amount"))
    ));
    assert_eq!(
        spot(&pool, &chain, key(99), 5, Mode::ExactOut),
        Err(Refusal::NotThePool)
    );
    let no_oracle = chain.clone().without(&oracle_key());
    assert_eq!(
        spot(&pool, &no_oracle, MINT_A, 5, Mode::ExactIn),
        Err(Refusal::NotHeld(oracle_key()))
    );
    // No liquidity in range: the next range with some, at its tick's
    // price; none in the walk's arrays, no price.
    let dry = Written {
        liquidity: 0,
        ..PLAIN
    };
    let dry_chain = dry.chain().with(
        array_key(0),
        PROGRAM,
        &array(0, false, &[(40, -net), (60, net)]),
    );
    let dry_pool = Whirlpool::at(POOL, &dry_chain).unwrap();
    let below = Written {
        liquidity: net as u128,
        tick_current: 320,
        ..PLAIN
    };
    let below_chain = below
        .chain()
        .with(array_key(0), PROGRAM, &array(0, false, &[]));
    let below_pool = Whirlpool::at(POOL, &below_chain).unwrap();
    assert_eq!(
        spot(&dry_pool, &dry_chain, MINT_A, 1_000_000, Mode::ExactIn),
        spot(&below_pool, &below_chain, MINT_A, 1_000_000, Mode::ExactIn)
    );
    let nothing = dry.chain();
    let nothing_pool = Whirlpool::at(POOL, &nothing).unwrap();
    for input in [MINT_A, MINT_B] {
        assert_eq!(
            spot(&nothing_pool, &nothing, input, 1_000_000, Mode::ExactIn),
            Err(Refusal::NoDepth)
        );
    }
    // The array the next liquidity may be in, not held: named.
    let unheld = dry_chain.knowing_only(&[oracle_key()]);
    let unheld = unheld.without(&array_key(0));
    assert_eq!(
        spot(&dry_pool, &unheld, MINT_A, 5, Mode::ExactIn),
        Err(Refusal::NotHeld(array_key(0)))
    );
    // A mint that withholds: taken exactly at the amount.
    let taxed = chain.clone().with(
        MINT_A,
        TOKEN_2022_PROGRAM,
        &extended_mint(&[(1, &fee_value(300, u64::MAX))]),
    );
    let taxed_pool = Whirlpool::at(POOL, &taxed).unwrap();
    assert_eq!(
        spot(&taxed_pool, &taxed, MINT_A, 1_000_000, Mode::ExactIn),
        spot(&pool, &chain, MINT_A, 970_000, Mode::ExactIn)
    );
    assert_eq!(spot(&taxed_pool, &taxed, MINT_A, 1, Mode::ExactIn), Ok(0));
    let paused = chain.clone().with(
        MINT_A,
        TOKEN_2022_PROGRAM,
        &extended_mint(&[(26, &[1u8; 33])]),
    );
    assert!(matches!(
        spot(
            &Whirlpool::at(POOL, &paused).unwrap(),
            &paused,
            MINT_B,
            5,
            Mode::ExactIn
        ),
        Err(Refusal::Inactive(_))
    ));
    // An oracle: the rate of the turn that trades the next atom, the
    // pool's and the adaptive part at the group of that turn. Upward the
    // group is the pool's own; downward from a price on the edge of its
    // group, the one under it.
    let near = chain.clone().with(oracle_key(), PROGRAM, &oracle(50, 8));
    assert_eq!(
        spot(&pool, &near, MINT_B, 1_000_000, Mode::ExactIn),
        Ok(957_909)
    );
    let under = chain.clone().with(oracle_key(), PROGRAM, &oracle(49, 8));
    assert_eq!(
        spot(&pool, &under, MINT_A, 1_000_000, Mode::ExactIn),
        Ok(1_037_687)
    );
    let one_away = spot(&pool, &near, MINT_A, 1_000_000, Mode::ExactIn).unwrap();
    let far = chain.with(oracle_key(), PROGRAM, &oracle(45, 8));
    let five_away = spot(&pool, &far, MINT_A, 1_000_000, Mode::ExactIn).unwrap();
    assert!(
        five_away < one_away && one_away < 1_037_687,
        "{five_away} {one_away}"
    );
    // And no quote under the oracle beats it.
    for (held, input) in [
        (&near, MINT_A),
        (&near, MINT_B),
        (&far, MINT_A),
        (&far, MINT_B),
    ] {
        for amount in [1u64, 1_000, 1_000_000, 3_000_000_000] {
            let at = spot(&pool, held, input, amount, Mode::ExactIn).unwrap();
            let paid = quoted(&pool, held, input, amount).unwrap().amount;
            assert!(paid <= at, "{input} {amount}: {paid} beats {at}");
        }
    }
}

/// **The spot answer is held to the contract's page** ([`check::spot`])
/// on the pool of the test above, each way, at one, two and five times
/// every power of ten: no quote pays more than its answer nor a pinned one
/// takes less, the answers are one rate rounded once, and the pool's own
/// quotes point to it.
#[test]
fn the_spot_answer_is_held_to_the_contracts_page() {
    let net = 300_000_000_000i128;
    let chain = PLAIN.chain().with(
        array_key(0),
        PROGRAM,
        &array(0, false, &[(40, net), (60, -net)]),
    );
    let pool = open(&chain);
    let held = [MINT_A, MINT_B].map(|input| {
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
    assert_eq!(held, [(58, 33, 33, 0, 8); 2]);
}

/// Every power of ten, once, twice and five times, to the most a u64
/// holds: the amounts the contract's page is held on.
fn spot_ladder() -> Vec<u64> {
    (0..=19u32)
        .flat_map(|k| [1u64, 2, 5].map(|m| 10u64.checked_pow(k).and_then(|p| p.checked_mul(m))))
        .flatten()
        .collect()
}

/// **A pool worked out answers as it reads, and reads nothing**
/// ([`check::worked_out`]): its arrays held, absent, not held, of either
/// layout and of bytes that are none; with an adaptive fee; with its mints
/// under Token-2022, taxed, paused or calling a program; and at either end
/// of the scale.
#[test]
fn a_pool_worked_out_answers_as_it_reads_and_reads_nothing() {
    let net = 300_000_000_000i128;
    let amounts = [1, 1_000_000, 700_000_000, 90_000_000_000];
    let span = i32::from(PLAIN.tick_spacing) * 88;
    let held = || {
        PLAIN
            .chain()
            .with(
                array_key(0),
                PROGRAM,
                &array(0, false, &[(40, net), (60, -net)]),
            )
            .with(array_key(span), PROGRAM, &array(span, true, &[(3, net)]))
            .with(
                array_key(-span),
                PROGRAM,
                &array(-span, false, &[(80, -net)]),
            )
    };
    let t22 = |a: &[(u16, &[u8])], b: &[(u16, &[u8])]| {
        held()
            .with(MINT_A, TOKEN_2022_PROGRAM, &extended_mint(a))
            .with(MINT_B, TOKEN_2022_PROGRAM, &extended_mint(b))
    };
    let taxed = fee_value(250, 5_000_000);
    let mut paused = [0u8; 33];
    paused[32] = 1;
    let chains = [
        PLAIN.chain(),
        held(),
        held().without(&array_key(0)),
        held().without(&array_key(span)),
        held().knowing_absent(array_key(0)),
        held().knowing_only(&[]),
        held().with(array_key(-span), PROGRAM, &[7; 99]),
        held().with(oracle_key(), PROGRAM, &oracle(0, 16)),
        held().without(&oracle_key()),
        t22(&[(1, &taxed)], &[]),
        t22(&[], &[(1, &taxed), (26, &[0; 33])]),
        t22(&[(26, &paused)], &[]),
        t22(&[(14, &[9; 64])], &[]),
        Written {
            tick_current: 443_636,
            ..PLAIN
        }
        .chain(),
        Written {
            tick_current: -443_636,
            ..PLAIN
        }
        .chain(),
    ];
    let mut priced = Vec::new();
    for (n, chain) in chains.iter().enumerate() {
        let pool = open(chain);
        let held = check::worked_out(&*pool, &amounts, chain, &CLOCK)
            .unwrap_or_else(|why| panic!("{n}: {why}"));
        priced.push(held.priced > 0);
    }
    assert!(priced.iter().filter(|p| **p).count() >= 7, "{priced:?}");
}
