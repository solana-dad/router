//! The module on accounts written here: a pair of two mints of the token
//! program, its arrays and its bitmap extension, and what it answers.
//! What the venue's program does with them is the bench's
//! (`conformance/tests/meteora_dlmm.rs`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, LegReq, Mode, Named, Pool, Query,
    Quoted, Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_meteora_dlmm::program::{
    self, account, instruction, EVENT_AUTHORITY, MEMO_PROGRAM, PROGRAM,
};
use dad_venue_meteora_dlmm::{Dlmm, MODULE};

const PAIR: Address = Address::new_from_array([7; 32]);
const MINT_X: Address = Address::new_from_array([1; 32]);
const MINT_Y: Address = Address::new_from_array([2; 32]);
const RESERVE_X: Address = Address::new_from_array([3; 32]);
const RESERVE_Y: Address = Address::new_from_array([4; 32]);
const ORACLE: Address = Address::new_from_array([5; 32]);
const TRADER: Address = Address::new_from_array([9; 32]);
const NOW: i64 = 1_790_000_000;
const CLOCK: Clock = Clock {
    slot: 470_000_000,
    unix_timestamp: NOW,
    epoch: 1_088,
};
const Q64: u128 = 1 << 64;

/// What a written chain holds: accounts by address, and the addresses
/// proven absent.
#[derive(Clone, Default)]
struct Chain {
    accounts: HashMap<Address, Account>,
    absent: Vec<Address>,
}

impl Accounts for Chain {
    fn get(&self, key: &Address) -> dad_venue::Held {
        if self.absent.contains(key) {
            return dad_venue::Held::Absent;
        }
        Accounts::get(&self.accounts, key)
    }
}

impl Chain {
    fn with(mut self, key: Address, owner: Address, data: &[u8]) -> Chain {
        self.absent.retain(|absent| *absent != key);
        self.accounts.insert(
            key,
            Account {
                data: Arc::from(data),
                owner,
                lamports: 1,
            },
        );
        self
    }

    fn without(mut self, key: Address) -> Chain {
        self.accounts.remove(&key);
        self.absent.push(key);
        self
    }
}

/// A pair at bin `active`, a step of 10 and a base fee of 0.1 % (factor
/// 10,000), no variable fee, its bins as far as a step of 10 goes each
/// way, the arrays of `set` in its bitmap.
fn pair(active: i32, set: &[i32]) -> Vec<u8> {
    let mut d = vec![0u8; 904];
    d[..8].copy_from_slice(&account::LB_PAIR);
    d[24..28].copy_from_slice(&(-43_690i32).to_le_bytes());
    d[28..32].copy_from_slice(&43_690i32.to_le_bytes());
    d[8..10].copy_from_slice(&10_000u16.to_le_bytes());
    d[10..12].copy_from_slice(&30u16.to_le_bytes());
    d[12..14].copy_from_slice(&600u16.to_le_bytes());
    d[14..16].copy_from_slice(&5_000u16.to_le_bytes());
    d[20..24].copy_from_slice(&350_000u32.to_le_bytes());
    d[32..34].copy_from_slice(&1_000u16.to_le_bytes());
    d[56..64].copy_from_slice(&(NOW - 1_000).to_le_bytes());
    d[76..80].copy_from_slice(&active.to_le_bytes());
    d[80..82].copy_from_slice(&10u16.to_le_bytes());
    d[88..120].copy_from_slice(MINT_X.as_ref());
    d[120..152].copy_from_slice(MINT_Y.as_ref());
    d[152..184].copy_from_slice(RESERVE_X.as_ref());
    d[184..216].copy_from_slice(RESERVE_Y.as_ref());
    d[552..584].copy_from_slice(ORACLE.as_ref());
    for &i in set {
        let place = (i + 512) as usize;
        d[584 + place / 64 * 8 + place % 64 / 8] |= 1 << (place % 8);
    }
    d[882] = 1;
    d
}

fn array_key(index: i32) -> Address {
    program::bin_array(&PAIR, i64::from(index)).unwrap().0
}

fn extension_key() -> Address {
    program::bitmap_extension(&PAIR).unwrap().0
}

/// An array of the pair at `index`, its bins `(id, x, y)` at a price of
/// one.
fn array(index: i32, bins: &[(i32, u64, u64)]) -> Vec<u8> {
    let mut d = vec![0u8; 10_136];
    d[..8].copy_from_slice(&account::BIN_ARRAY);
    d[8..16].copy_from_slice(&i64::from(index).to_le_bytes());
    d[16] = 2;
    d[24..56].copy_from_slice(PAIR.as_ref());
    for &(id, x, y) in bins {
        let at = 56 + (id - index * 70) as usize * 144;
        d[at..at + 8].copy_from_slice(&x.to_le_bytes());
        d[at + 8..at + 16].copy_from_slice(&y.to_le_bytes());
        d[at + 16..at + 32].copy_from_slice(&Q64.to_le_bytes());
    }
    d
}

/// A market at bin 35 of array 0: a million X in each bin from 35 up to
/// 69 and a million Y in each from 35 down to 0.
fn market() -> Chain {
    let bins: Vec<(i32, u64, u64)> = (0..70)
        .map(|id| {
            (
                id,
                if id >= 35 { 1_000_000 } else { 0 },
                if id <= 35 { 1_000_000 } else { 0 },
            )
        })
        .collect();
    Chain::default()
        .with(PAIR, PROGRAM, &pair(35, &[0]))
        .with(array_key(0), PROGRAM, &array(0, &bins))
        .without(extension_key())
}

fn open(chain: &Chain) -> Arc<dyn Pool> {
    MODULE
        .open(&Candidate::account(PAIR), chain)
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

fn request(input: Address, q: &Quoted, amount: u64, mode: Mode) -> LegReq {
    let output = if input == MINT_X { MINT_Y } else { MINT_X };
    let (amount_in, amount_out) = match mode {
        Mode::ExactIn => (amount, q.amount),
        Mode::ExactOut => (q.amount, amount),
    };
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        input,
        output,
        amount_in,
        amount_out,
        slippage_bps: 0,
        mode,
        walk_steps: q.walk_steps,
        walk: Walk::WIDEST,
    }
}

#[test]
fn the_declared_row_is_one_the_swap_program_takes() {
    MODULE.row().of(MODULE.info()).unwrap();
}

/// The module registers, answers to its names, and says which accounts
/// are its own.
#[test]
fn the_module_registers_and_is_found_by_what_it_declares() {
    let registry = Registry::new(vec![&MODULE as &'static dyn Venue]).unwrap();
    for name in [
        "MeteoraDlmm",
        "Meteora DLMM",
        "dlmm",
        "lb_clmm",
        "meteora-dlmm",
    ] {
        assert!(registry.by_name(name).is_some(), "{name}");
    }
    let info = MODULE.info();
    assert_eq!(info.id.0, 8);
    assert_eq!(info.role(&PROGRAM, &pair(0, &[])), Some(Role::Pool));
    assert_eq!(info.role(&PROGRAM, &array(0, &[])), Some(Role::Array));
    assert_eq!(info.role(&TOKEN_PROGRAM, &pair(0, &[])), None);
    let mut extension = vec![0u8; 1_576];
    extension[..8].copy_from_slice(&account::BITMAP_EXTENSION);
    extension[8..40].copy_from_slice(PAIR.as_ref());
    assert_eq!(info.role(&PROGRAM, &extension), Some(Role::Array));
    // An array and the extension name their pair; a pair does not.
    assert_eq!(MODULE.pool_of(Role::Array, &array(3, &[])), Some(PAIR));
    assert_eq!(MODULE.pool_of(Role::Array, &extension), Some(PAIR));
    assert_eq!(MODULE.pool_of(Role::Pool, &pair(0, &[])), None);
    // No pair is derived from a coin.
    assert!(MODULE.derive(&MINT_X).is_empty());
}

/// A token account of `mint` under the token program, holding `amount`.
fn token_account(mint: &Address, amount: u64) -> Vec<u8> {
    let mut d = vec![0u8; 165];
    d[..32].copy_from_slice(mint.as_ref());
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[108] = 1;
    d
}

/// **A pair's account says its pair, whether it trades and how it is
/// found**, held to the pair it opens (`check::bytes`): token X then token
/// Y and their reserves; stopped by a status that is not 0, and by a kind
/// of opening point the program does not know on every kind of pair, not
/// by the point itself; found from either mint where the
/// account keeps it, and from no other. Nothing for an account that is not
/// a pair's.
#[test]
fn a_pairs_account_says_its_pair_whether_it_trades_and_how_it_is_found() {
    let chain = market()
        .with(RESERVE_X, TOKEN_PROGRAM, &token_account(&MINT_X, 1_000_000))
        .with(RESERVE_Y, TOKEN_PROGRAM, &token_account(&MINT_Y, 1_000_000));
    check::bytes(&MODULE, &*open(&chain), &chain, &CLOCK).unwrap();
    let data = pair(35, &[0]);
    assert_eq!(
        MODULE.names(Role::Pool, &data),
        Some(Named {
            mints: [MINT_X, MINT_Y],
            vaults: [Some(RESERVE_X), Some(RESERVE_Y)],
        })
    );
    for (role, bytes) in [(Role::Array, &data[..]), (Role::Pool, &data[..903])] {
        assert_eq!(MODULE.names(role, bytes), None);
        assert_eq!(MODULE.trading(role, bytes), None);
    }
    for (status, kind, activation, point, trades) in [
        (0u8, 0u8, 0u8, 0u64, true),
        (1, 0, 0, 0, false),
        (255, 0, 0, 0, false),
        (0, 1, 2, 0, false),
        (0, 2, 2, 0, false),
        (0, 0, 2, 0, false),
        (0, 3, 2, 0, false),
        (0, 1, 0, u64::MAX, true),
        (0, 2, 1, u64::MAX, true),
    ] {
        let what = format!("status {status}, kind {kind}, a point of kind {activation} at {point}");
        let mut d = pair(35, &[0]);
        d[82] = status;
        d[75] = kind;
        d[86] = activation;
        d[816..824].copy_from_slice(&point.to_le_bytes());
        assert_eq!(MODULE.trading(Role::Pool, &d), Some(trades), "{what}");
        let written = chain.clone().with(PAIR, PROGRAM, &d);
        check::bytes(&MODULE, &*open(&written), &written, &CLOCK)
            .unwrap_or_else(|why| panic!("{what}: {why}"));
    }
    for mint in [MINT_X, MINT_Y] {
        let scans = MODULE.scan(&mint);
        let finds = |owner: &Address| scans.iter().filter(|s| s.matches(owner, &data)).count();
        assert_eq!((finds(&PROGRAM), finds(&TOKEN_PROGRAM)), (1, 0), "{mint}");
        assert_eq!(
            scans
                .iter()
                .filter(|s| s.matches(&PROGRAM, &data[..903]))
                .count(),
            0
        );
    }
    assert!(!MODULE
        .scan(&ORACLE)
        .iter()
        .any(|s| s.matches(&PROGRAM, &data)));
}

/// The descriptor and what the pair's quotes and legs do are one story.
#[test]
fn the_descriptor_says_what_the_venue_is() {
    let chain = market();
    let pool = open(&chain);
    for input in [MINT_X, MINT_Y] {
        let q = quoted(&*pool, &chain, input, 10_000).unwrap();
        check::descriptor(
            &MODULE,
            &*pool,
            &request(input, &q, 10_000, Mode::ExactIn),
            &Address::new_from_array([8; 32]),
            &chain,
            &CLOCK,
        )
        .unwrap();
        assert!(pool.quotes_exact_out(&input));
    }
}

/// A pair opens only from an account of the program that reads as one.
#[test]
fn a_pair_opens_only_from_its_own_account() {
    let chain = market();
    assert!(Dlmm::at(PAIR, &chain).is_ok());
    let other = chain.clone().with(PAIR, TOKEN_PROGRAM, &pair(35, &[0]));
    assert!(matches!(
        MODULE.open(&Candidate::account(PAIR), &other),
        Err(Refusal::Degenerate(_))
    ));
    let short = chain.clone().with(PAIR, PROGRAM, &pair(35, &[0])[..900]);
    assert!(matches!(
        MODULE.open(&Candidate::account(PAIR), &short),
        Err(Refusal::Degenerate(_))
    ));
    assert_eq!(
        MODULE.open(&Candidate::account(PAIR), &()).err(),
        Some(Refusal::NotHeld(PAIR))
    );
    // Token X under Token-2022, by the pair's own flag.
    let mut d = pair(35, &[0]);
    d[880] = 1;
    let t22 = chain.with(PAIR, PROGRAM, &d);
    assert_eq!(open(&t22).pair().base.token_program, TOKEN_2022_PROGRAM);
}

/// A swap reads the extension, each mint under Token-2022, and the arrays
/// its way: here the one array, each way.
#[test]
fn a_swap_reads_the_extension_and_the_arrays_its_way() {
    let chain = market();
    let pool = open(&chain);
    for input in [MINT_X, MINT_Y] {
        assert_eq!(
            pool.reads(&input, Walk::WIDEST, &chain),
            [extension_key(), array_key(0)]
        );
        assert_eq!(pool.reads(&input, Walk(0), &chain), [extension_key()]);
    }
    assert_eq!(
        pool.reads(&Address::new_from_array([66; 32]), Walk::WIDEST, &chain),
        [extension_key()]
    );
}

/// What a quote refuses, and why: an amount of zero, a mint not the
/// pair's, an array not held or not on chain, a pair that does not
/// trade, a swap the arrays cannot fill, one that buys nothing.
#[test]
fn a_quote_names_what_it_does_not_hold_and_refuses_what_it_cannot_price() {
    let chain = market();
    let pool = open(&chain);
    assert!(matches!(
        quoted(&*pool, &chain, MINT_X, 0),
        Err(Refusal::Degenerate(_))
    ));
    assert_eq!(
        quoted(&*pool, &chain, Address::new_from_array([66; 32]), 10),
        Err(Refusal::NotThePool)
    );
    let mut held = chain.clone();
    held.accounts.remove(&array_key(0));
    assert_eq!(
        quoted(&*pool, &held, MINT_X, 1_000),
        Err(Refusal::NotHeld(array_key(0)))
    );
    let gone = chain.clone().without(array_key(0));
    assert_eq!(
        quoted(&*pool, &gone, MINT_X, 1_000),
        Err(Refusal::Absent(array_key(0)))
    );
    // More than the bins hold: no depth; an atom: nothing bought.
    assert_eq!(
        quoted(&*pool, &chain, MINT_X, 100_000_000),
        Err(Refusal::NoDepth)
    );
    assert_eq!(quoted(&*pool, &chain, MINT_X, 1), Err(Refusal::NoDepth));
    // Disabled; and of a kind that opens at a point, before it.
    let mut d = pair(35, &[0]);
    d[82] = 1;
    let off = chain.clone().with(PAIR, PROGRAM, &d);
    assert!(matches!(
        quoted(&*open(&off), &off, MINT_X, 1_000),
        Err(Refusal::Inactive(_))
    ));
    let mut d = pair(35, &[0]);
    d[75] = 1;
    d[86] = 1;
    d[816..824].copy_from_slice(&(NOW as u64 + 1).to_le_bytes());
    let later = chain.clone().with(PAIR, PROGRAM, &d);
    assert!(matches!(
        quoted(&*open(&later), &later, MINT_X, 1_000),
        Err(Refusal::Inactive(_))
    ));
    d[816..824].copy_from_slice(&(NOW as u64).to_le_bytes());
    let now = chain.clone().with(PAIR, PROGRAM, &d);
    assert!(quoted(&*open(&now), &now, MINT_X, 1_000).is_ok());
    // A permissionless pair opens whatever its point says.
    let mut d = pair(35, &[0]);
    d[816..824].copy_from_slice(&u64::MAX.to_le_bytes());
    let any = chain.with(PAIR, PROGRAM, &d);
    assert!(quoted(&*open(&any), &any, MINT_X, 1_000).is_ok());
}

/// A walk across bins, each at its rate, and to the next array with
/// liquidity however far: the bins between are not crossed.
#[test]
fn a_walk_jumps_to_the_next_array_with_liquidity() {
    let up = |far: i32| {
        Chain::default()
            .with(PAIR, PROGRAM, &pair(69, &[0, far]))
            .with(array_key(0), PROGRAM, &array(0, &[(69, 1_000_000, 0)]))
            .with(
                array_key(far),
                PROGRAM,
                &array(far, &[(far * 70, 1_000_000, 0)]),
            )
            .without(extension_key())
    };
    let near = up(1);
    let far = up(200);
    let (a, b) = (
        quoted(&*open(&near), &near, MINT_Y, 1_500_000).unwrap(),
        quoted(&*open(&far), &far, MINT_Y, 1_500_000).unwrap(),
    );
    // Two turns each, and the same bins at the same rate: the same answer.
    assert_eq!((a.walk_steps, b.walk_steps), (Some(2), Some(2)));
    assert_eq!(a, b);
    // The far array's address is read, not the ones between.
    assert_eq!(
        open(&far).reads(&MINT_Y, Walk::WIDEST, &far),
        [extension_key(), array_key(0), array_key(200)]
    );
    // Past the pair's bitmap the extension is needed: not held, named.
    let mut held = far.clone();
    held.absent.clear();
    let pool = open(&held);
    assert_eq!(
        quoted(&*pool, &held, MINT_Y, 1_000),
        quoted(&*pool, &far, MINT_Y, 1_000)
    );
    let edge = Chain::default()
        .with(PAIR, PROGRAM, &pair(511 * 70, &[511]))
        .with(
            array_key(511),
            PROGRAM,
            &array(511, &[(511 * 70, 1_000_000, 0)]),
        );
    let pool = open(&edge);
    assert_eq!(
        quoted(&*pool, &edge, MINT_Y, 2_000_000),
        Err(Refusal::NotHeld(extension_key()))
    );
    let none = edge.without(extension_key());
    assert_eq!(
        quoted(&*pool, &none, MINT_Y, 2_000_000),
        Err(Refusal::NoDepth)
    );
}

/// **The leg is the program's instruction**: the first form for two mints
/// of the token program, the second for a mint under Token-2022; the
/// arrays named in the swap's order; the extension where the caller holds
/// the pair's, the program in its place where not; the limit the
/// request's; another wallet paid; no rent.
#[test]
fn a_leg_is_the_instruction_with_the_arrays_of_its_way() {
    let chain = market();
    let pool = open(&chain);
    for (input, mode) in [
        (MINT_X, Mode::ExactIn),
        (MINT_Y, Mode::ExactIn),
        (MINT_X, Mode::ExactOut),
    ] {
        let amount = 10_000;
        let q = ask(&*pool, &chain, input, amount, mode, Walk::WIDEST).unwrap();
        let req = request(input, &q, amount, mode);
        let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
        let keys: Vec<Address> = leg.swap.accounts.iter().map(|m| m.pubkey).collect();
        assert_eq!(keys.len(), 16, "{input} {mode:?}");
        assert_eq!(keys[0], PAIR);
        assert_eq!(
            (keys[1], leg.swap.accounts[1].is_writable),
            (PROGRAM, false)
        );
        assert_eq!(&keys[2..4], &[RESERVE_X, RESERVE_Y]);
        assert_eq!((keys[4], keys[5]), (leg.source, leg.destination));
        assert_eq!(keys[8], ORACLE);
        assert_eq!(keys[10], TRADER);
        assert!(leg.swap.accounts[10].is_signer && !leg.swap.accounts[10].is_writable);
        assert_eq!(&keys[13..], &[EVENT_AUTHORITY, PROGRAM, array_key(0)]);
        let (disc, at) = match mode {
            Mode::ExactIn => (instruction::SWAP, Some(8)),
            Mode::ExactOut => (instruction::SWAP_EXACT_OUT, None),
        };
        assert_eq!(leg.swap.data[..8], disc);
        assert_eq!(leg.amount_in_at, at);
        let second = u64::from_le_bytes(leg.swap.data[16..24].try_into().unwrap());
        assert_eq!(
            second,
            match mode {
                Mode::ExactIn => req.min_out(),
                Mode::ExactOut => req.amount_out,
            }
        );
        assert_eq!((leg.payer_rent, leg.before.len()), (0, 0));
        assert!(leg.compute_units < 1_400_000);
    }
    // The extension held: named writable. Another wallet: its account.
    let mut extension = vec![0u8; 1_576];
    extension[..8].copy_from_slice(&account::BITMAP_EXTENSION);
    extension[8..40].copy_from_slice(PAIR.as_ref());
    let with = chain.clone().with(extension_key(), PROGRAM, &extension);
    let q = quoted(&*pool, &with, MINT_X, 10_000).unwrap();
    let mut req = request(MINT_X, &q, 10_000, Mode::ExactIn);
    req.recipient = Address::new_from_array([8; 32]);
    let leg = pool.leg(&req, &with, &CLOCK).unwrap();
    assert_eq!(
        (
            leg.swap.accounts[1].pubkey,
            leg.swap.accounts[1].is_writable
        ),
        (extension_key(), true)
    );
    assert_eq!(leg.token_accounts[1].owner, req.recipient);
    // Built without its quote's turns: the most a transaction has.
    let leg = pool
        .leg(
            &LegReq {
                walk_steps: None,
                ..req
            },
            &with,
            &CLOCK,
        )
        .unwrap();
    assert_eq!(leg.compute_units, 1_400_000);
    // A mint under Token-2022: the second form, with the memo program.
    let mut d = pair(35, &[0]);
    d[881] = 1;
    let mut mint = vec![0u8; 82];
    mint[45] = 1;
    let t22 = chain
        .clone()
        .with(PAIR, PROGRAM, &d)
        .with(MINT_Y, TOKEN_2022_PROGRAM, &mint);
    let pool = open(&t22);
    let q = quoted(&*pool, &t22, MINT_X, 10_000).unwrap();
    let leg = pool
        .leg(&request(MINT_X, &q, 10_000, Mode::ExactIn), &t22, &CLOCK)
        .unwrap();
    assert_eq!(leg.swap.data[..8], instruction::SWAP2);
    assert_eq!(leg.swap.data.len(), 28);
    assert_eq!(leg.swap.accounts[13].pubkey, MEMO_PROGRAM);
    assert_eq!(leg.swap.accounts[12].pubkey, TOKEN_2022_PROGRAM);
    // Not the pair's mints, and no array to name.
    let pool = open(&chain);
    let mut wrong = request(MINT_X, &q, 10_000, Mode::ExactIn);
    wrong.output = MINT_X;
    assert!(matches!(
        pool.leg(&wrong, &chain, &CLOCK),
        Err(Decline::Layout(_))
    ));
    let none = LegReq {
        walk: Walk(0),
        ..request(MINT_X, &q, 10_000, Mode::ExactIn)
    };
    assert!(matches!(
        pool.leg(&none, &chain, &CLOCK),
        Err(Decline::Layout(_))
    ));
}

/// **A pair followed answers as one opened from nothing**, and derives
/// each array's address once: the quotes after the first derive none.
#[test]
fn a_pair_followed_derives_each_array_once() {
    let chain = market();
    let pool = open(&chain);
    let before = dad_token::pda::count::derived();
    let first = quoted(&*pool, &chain, MINT_X, 1_500_000).unwrap();
    let derived = dad_token::pda::count::derived() - before;
    assert_eq!(derived, 1);
    let before = dad_token::pda::count::derived();
    for _ in 0..10 {
        assert_eq!(quoted(&*pool, &chain, MINT_X, 1_500_000).unwrap(), first);
    }
    // The pair moves: the next state, opened from the one before, keeps
    // the addresses.
    let mut d = pair(36, &[0]);
    d[56..64].copy_from_slice(&(NOW - 500).to_le_bytes());
    let moved = chain.clone().with(PAIR, PROGRAM, &d);
    let again = pool.reopen(&moved).unwrap().unwrap();
    let fresh = open(&moved);
    assert_eq!(
        quoted(&*again, &moved, MINT_X, 1_500_000),
        quoted(&*fresh, &moved, MINT_X, 1_500_000)
    );
    let _ = quoted(&*again, &moved, MINT_X, 1_500_000);
    assert_eq!(
        dad_token::pda::count::derived() - before,
        2,
        "the extension and the array of the fresh open"
    );
}

/// **The spot answer is held to the contract's page** ([`check::spot`]) on
/// the market, each way, at one, two and five times every power of ten.
#[test]
fn the_spot_answer_is_held_to_the_contracts_page() {
    let chain = market();
    let pool = open(&chain);
    let ladder: Vec<u64> = (0..=19u32)
        .flat_map(|k| [1u64, 2, 5].map(|m| 10u64.checked_pow(k).and_then(|p| p.checked_mul(m))))
        .flatten()
        .collect();
    let held = [MINT_X, MINT_Y].map(|input| {
        let held = check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK)
            .unwrap_or_else(|why| panic!("{input}: {why}"));
        (
            held.answered,
            held.quoted,
            held.pinned,
            held.refused,
            held.pointed,
        )
    });
    assert_eq!(held, [(58, 22, 23, 0, 1); 2]);
    // At a bin's price, its rate taken: a thousand Y is worth 999 X.
    let worth = pool
        .at_spot(&Query {
            accounts: &chain,
            clock: &CLOCK,
            input: MINT_Y,
            amount: 1_000,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        })
        .unwrap();
    assert_eq!(worth, 999);
}

/// A mint of Token-2022 that withholds `bps` until epoch 1,088 and `then`
/// from it.
fn taxed(bps: u16, then: u16) -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[44] = 6;
    d[45] = 1;
    d.resize(165, 0);
    d.push(1);
    d.extend_from_slice(&1u16.to_le_bytes());
    d.extend_from_slice(&108u16.to_le_bytes());
    let mut value = vec![0u8; 108];
    for (at, epoch, rate) in [(72, 0u64, bps), (90, 1_088, then)] {
        value[at..at + 8].copy_from_slice(&epoch.to_le_bytes());
        value[at + 8..at + 16].copy_from_slice(&u64::MAX.to_le_bytes());
        value[at + 16..at + 18].copy_from_slice(&rate.to_le_bytes());
    }
    d.extend_from_slice(&value);
    d
}

/// A draw: the same numbers for the same seed.
fn draw(seed: &mut u64) -> u64 {
    *seed ^= *seed << 13;
    *seed ^= *seed >> 7;
    *seed ^= *seed << 17;
    *seed
}

/// A pair drawn: its active bin, its last bins each way near or far, up
/// to nine arrays of few bins or many, orders in some, an array missing,
/// one another pair's, a hole in its bitmap.
fn drawn(seed: &mut u64) -> Chain {
    let mut below = |n: u64| draw(seed) % n;
    let lowest = -4 + below(3) as i32;
    let arrays: Vec<i32> = (lowest..lowest + 2 + below(8) as i32)
        .filter(|_| below(8) > 0)
        .collect();
    let middle = arrays.get(arrays.len() / 2).copied().unwrap_or(0);
    let active = middle * 70 + below(70) as i32;
    let mut d = pair(active, &arrays);
    if below(3) == 0 {
        d[24..28].copy_from_slice(&(active - below(200) as i32).to_le_bytes());
        d[28..32].copy_from_slice(&(active + below(200) as i32).to_le_bytes());
    }
    let mut chain = Chain::default().with(PAIR, PROGRAM, &d);
    if below(2) == 0 {
        chain = chain.without(extension_key());
    }
    for index in arrays {
        let dense = below(2) == 0;
        let mut bytes = array(index, &[]);
        for id in index * 70..(index + 1) * 70 {
            if !dense && below(6) > 0 {
                continue;
            }
            let at = 56 + (id - index * 70) as usize * 144;
            let mut put = |off: usize, n: u64| {
                bytes[at + off..at + off + 8].copy_from_slice(&n.to_le_bytes());
            };
            if id >= active {
                put(0, below(2_000_000));
            }
            if id <= active {
                put(8, below(2_000_000));
            }
            put(16, (1 << 63) + below(1 << 20));
            put(24, below(2));
            if below(5) == 0 {
                put(112, below(1_000_000));
                put(128, below(1_000_000));
                bytes[at + 140] = below(2) as u8;
            }
        }
        match below(12) {
            0 => {}
            1 => chain = chain.without(array_key(index)),
            2 => {
                bytes[24..56].copy_from_slice(&[7; 32]);
                chain = chain.with(array_key(index), PROGRAM, &bytes);
            }
            _ => chain = chain.with(array_key(index), PROGRAM, &bytes),
        }
    }
    chain
}

/// **A pair worked out answers as it reads, and reads nothing**
/// ([`check::worked_out`]): on the market, across mints that withhold, to
/// an array far in the extension, at the extension held, absent and not
/// held, and on pairs drawn with orders, arrays missing and wrong ones,
/// and their last bins near.
#[test]
fn a_pair_worked_out_answers_as_it_reads_and_reads_nothing() {
    let amounts = [1, 999, 40_000, 1_500_000, 9_000_000, 70_000_000, u64::MAX];
    let mut t22 = pair(35, &[0]);
    t22[880] = 1;
    t22[881] = 1;
    let far = |held: &dyn Fn(Chain) -> Chain| {
        held(
            Chain::default()
                .with(PAIR, PROGRAM, &pair(511 * 70 + 3, &[510, 511]))
                .with(
                    array_key(511),
                    PROGRAM,
                    &array(
                        511,
                        &[(511 * 70 + 1, 0, 9_000), (511 * 70 + 9, 1_000_000, 0)],
                    ),
                )
                .with(
                    array_key(510),
                    PROGRAM,
                    &array(510, &[(510 * 70, 0, 1_000_000)]),
                )
                .with(
                    array_key(600),
                    PROGRAM,
                    &array(600, &[(600 * 70 + 2, 1_000_000, 0)]),
                ),
        )
    };
    // The array 600 in the extension: group 0 over the pair, bit 88.
    let mut extension = vec![0u8; 8 + 32 + 24 * 64];
    extension[..8].copy_from_slice(&account::BITMAP_EXTENSION);
    extension[8..40].copy_from_slice(PAIR.as_ref());
    extension[40 + 11] = 1;
    // The fee on the output of a sale of X.
    let mut only_y = pair(35, &[0]);
    only_y[36] = 1;
    let chains = [
        market(),
        market()
            .with(PAIR, PROGRAM, &t22)
            .with(MINT_X, TOKEN_2022_PROGRAM, &taxed(300, 100))
            .with(MINT_Y, TOKEN_2022_PROGRAM, &taxed(0, 20)),
        market().with(PAIR, PROGRAM, &t22),
        far(&|chain| chain),
        far(&|chain| chain.without(extension_key())),
        far(&|chain| chain.with(extension_key(), PROGRAM, &extension)),
        market().with(PAIR, PROGRAM, &only_y),
    ];
    let mut priced = Vec::new();
    for chain in &chains {
        let pool = open(chain);
        // What its reads derive is derived: the check is of the reads.
        let held = check::worked_out(&*pool, &amounts, chain, &CLOCK)
            .unwrap_or_else(|why| panic!("{why}"));
        priced.push(held.priced);
    }
    assert!(priced[..2].iter().all(|n| *n > 0), "{priced:?}");
    assert!(priced[3..].iter().all(|n| *n > 0), "{priced:?}");
    assert!(priced[5] > priced[4], "the extension's array: {priced:?}");

    let mut seed = 0x9E37_79B9_7F4A_7C15;
    let mut drawn_priced = 0;
    for n in 0..14 {
        let chain = drawn(&mut seed);
        let pool = open(&chain);
        let held = check::worked_out(&*pool, &amounts[1..6], &chain, &CLOCK)
            .unwrap_or_else(|why| panic!("pair {n}: {why}"));
        drawn_priced += held.priced;
    }
    assert!(drawn_priced > 500, "{drawn_priced}");
}

/// **What a pair works out is counted, and carried to its next state**:
/// the arrays whose account is the same one are the ones before, and an
/// array written is worked out again; the next state answers on its own.
#[test]
fn a_pair_followed_carries_the_arrays_that_stand() {
    struct At<'a>(&'a Chain, u64);
    impl Accounts for At<'_> {
        fn get(&self, key: &Address) -> dad_venue::Held {
            self.0.get(key)
        }
        fn moment(&self) -> u64 {
            self.1
        }
    }
    let chain = market();
    let follow = |pool: &dyn Pool, at: &At<'_>| {
        let mut again = pool.reopen(at.0).unwrap().unwrap();
        Arc::get_mut(&mut again).unwrap().work_out(at);
        again
    };
    let first = follow(&*open(&chain), &At(&chain, 1));
    assert_eq!(open(&chain).prepared_bytes(), 0);
    // Seventy bins of 40 bytes, and what holds them; and each way the half
    // of them laid, fifteen lines of 64 bytes, with one for their counts.
    let bytes = first.prepared_bytes() - 31 * 64;
    assert!((2_800..3_400).contains(&bytes), "{bytes}");
    // The array written with twice as much in a bin: the next state's own.
    let moved = chain.clone().with(
        array_key(0),
        PROGRAM,
        &array(0, &[(35, 9_000_000, 9_000_000)]),
    );
    let second = follow(&*first, &At(&moved, 2));
    assert!(second.prepared_bytes() - 7 * 64 < 700, "one bin");
    let asked = |pool: &dyn Pool, at: &At<'_>| {
        pool.quote(&Query {
            accounts: at,
            clock: &CLOCK,
            input: MINT_X,
            amount: 5_000_000,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        })
    };
    assert_eq!(
        asked(&*second, &At(&moved, 2)),
        asked(&*open(&moved), &At(&moved, 0))
    );
    assert_eq!(
        asked(&*first, &At(&chain, 1)),
        asked(&*open(&chain), &At(&chain, 0))
    );
    assert_ne!(
        asked(&*second, &At(&moved, 2)),
        asked(&*first, &At(&chain, 1))
    );
    // The pool before, asked on the accounts after, reads them.
    assert_eq!(
        asked(&*first, &At(&moved, 2)),
        asked(&*second, &At(&moved, 2))
    );
}
