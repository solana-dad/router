//! The module, from the outside: a registry's view of it and a pool
//! written by hand, held to the contract's checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, LegReq, Mode, Pool, Query, Refusal,
    Registry, Role, Venue, Walk,
};
use dad_venue_sanctum_infinity::accounts::{List, State, Token};
use dad_venue_sanctum_infinity::pools::stake_pool_of;
use dad_venue_sanctum_infinity::program::{
    CALCULATORS, INF, LIST, PRICING, PROGRAM, SLAB, SOL_CALCULATOR, SOL_RESERVE, STATE,
};
use dad_venue_sanctum_infinity::MODULE;
use dad_venue_stake_pool::accounts::{StakePool, POOL_TYPE};

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

/// A token of the pool, of Sanctum's deploy for stake pools of several
/// validators.
const JUP: Address = Address::from_str_const("jupSoLaHXQiZZTSfEWMTRRgpnyFm8f6sZdosWBjx93v");
/// One that is no stake pool's.
const OTHER: Address = key(9);
/// The places of the pairs: INF's, then the list's first three.
const OF_INF: u16 = 0;
const OF_OTHER: u16 = 1;
const OF_SOL: u16 = 2;
const OF_JUP: u16 = 3;
const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);
const PAYER: Address = key(52);
const SOL: u64 = 1_000_000_000;

const CLOCK: Clock = Clock {
    slot: 1_000,
    unix_timestamp: 1_700_000_000,
    epoch: 7,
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
    fn put(&mut self, key: Address, owner: Address, data: Vec<u8>) {
        let account = Account {
            data: Arc::from(data),
            owner,
            lamports: 1,
        };
        self.held.insert(key, account);
    }

    /// The byte at `at` of the account at `key`, turned.
    fn turned(&self, key: &Address, at: usize) -> Chain {
        let mut chain = self.clone();
        let account = chain.held.get_mut(key).unwrap();
        let mut data = account.data.to_vec();
        data[at] ^= 1;
        account.data = Arc::from(data);
        chain
    }
}

/// Wrapped SOL and jupSOL, between two tokens the module does not value.
fn list_bytes() -> Vec<u8> {
    let tokens = [
        (254u8, 0u64, OTHER, key(10)),
        (255, 40_000 * SOL, WRAPPED_SOL_MINT, SOL_CALCULATOR),
        (253, 12_000 * SOL, JUP, CALCULATORS[2].program),
        (255, 0, key(11), key(10)),
    ];
    let mut d = Vec::new();
    for (bump, counted, mint, calculator) in tokens {
        d.extend([0, bump, 0, 0, 0, 0, 0, 0]);
        d.extend(counted.to_le_bytes());
        d.extend(mint.to_bytes());
        d.extend(calculator.to_bytes());
    }
    d
}

fn state_bytes() -> Vec<u8> {
    let mut d = vec![0u8; State::LEN];
    let mut put = |at: usize, bytes: &[u8]| d[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, &(52_000 * SOL).to_le_bytes());
    put(8, &50_000_000u32.to_le_bytes());
    put(12, &[2]);
    put(112, PRICING.as_ref());
    put(144, INF.as_ref());
    put(208, &(1u64 << 50).to_le_bytes());
    put(216, &(3 * SOL).to_le_bytes());
    put(224, &SOL.to_le_bytes());
    put(232, &900u64.to_le_bytes());
    d
}

/// The fees of the pool's tokens but [`OTHER`]'s, by the mints' bytes.
fn slab_bytes() -> Vec<u8> {
    let mut fees = [
        (WRAPPED_SOL_MINT, 600_000i32, 500_000i32),
        (INF, 2_000_000, 0),
        (JUP, 100_000, 1_000_001),
    ];
    fees.sort_by_key(|(mint, ..)| mint.to_bytes());
    let mut d = vec![1u8; 32];
    for (mint, input, output) in fees {
        d.extend(mint.to_bytes());
        d.extend(input.to_le_bytes());
        d.extend(output.to_le_bytes());
    }
    d
}

/// jupSOL's stake pool: 1.25 SOL a token, a thousandth on a withdrawal of
/// stake.
fn stake_pool_bytes() -> Vec<u8> {
    let mut d = vec![0u8; StakePool::LEN];
    d[0] = POOL_TYPE;
    d[StakePool::MINT_AT..StakePool::MINT_AT + 32].copy_from_slice(JUP.as_ref());
    let words = [1_250_000 * SOL, 1_000_000 * SOL, 7];
    for (at, word) in words.iter().enumerate() {
        d[258 + 8 * at..266 + 8 * at].copy_from_slice(&word.to_le_bytes());
    }
    // Past the lockup, the fee on rewards and three options not there: the
    // two fees on stake, the denominator first.
    let at = 258 + 24 + 48 + 16 + 3 + 16;
    d[at..at + 8].copy_from_slice(&1_000u64.to_le_bytes());
    d[at + 8..at + 16].copy_from_slice(&1u64.to_le_bytes());
    d
}

fn token_account(mint: Address, amount: u64) -> Vec<u8> {
    let mut d = vec![0u8; 165];
    d[..32].copy_from_slice(mint.as_ref());
    d[32..64].copy_from_slice(STATE.as_ref());
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[108] = 1;
    d
}

/// Where the pool holds its jupSOL.
fn jup_reserve() -> Address {
    let list = list_bytes();
    let token: Token = List::decode(&list).unwrap().token(2).unwrap();
    token.reserve().unwrap()
}

fn chain() -> Chain {
    let mut chain = Chain::default();
    chain.put(LIST, PROGRAM, list_bytes());
    chain.put(STATE, PROGRAM, state_bytes());
    chain.put(SLAB, PRICING, slab_bytes());
    let pool = *stake_pool_of(&JUP).unwrap();
    chain.put(pool, CALCULATORS[2].pools, stake_pool_bytes());
    let mut inf = vec![0u8; 82];
    inf[36..44].copy_from_slice(&(30_000 * SOL).to_le_bytes());
    inf[44] = 9;
    inf[45] = 1;
    chain.put(INF, TOKEN_PROGRAM, inf);
    for (at, mint, amount) in [
        (SOL_RESERVE, WRAPPED_SOL_MINT, 40_000 * SOL),
        (jup_reserve(), JUP, 9_600 * SOL),
    ] {
        chain.put(at, TOKEN_PROGRAM, token_account(mint, amount));
    }
    chain
}

fn pair(pair: u16) -> Candidate {
    Candidate {
        pair,
        ..Candidate::account(LIST)
    }
}

fn opened(chain: &Chain, at: u16) -> Arc<dyn Pool> {
    MODULE.open(&pair(at), chain).unwrap()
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

fn request(input: Address, output: Address, amount_in: u64, amount_out: u64) -> LegReq {
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: PAYER,
        input,
        output,
        amount_in,
        amount_out,
        slippage_bps: 0,
        mode: Mode::ExactIn,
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

/// **The list is a pair for INF and one for each token the module
/// values**, and none for the others nor for wrapped SOL itself; each mint
/// of theirs is known to be of the one pool.
#[test]
fn the_list_names_each_pair() {
    let list = list_bytes();
    assert_eq!(MODULE.pairs(&list), 5);
    let mints = |at| {
        let named = MODULE.names_pair(Role::Pool, &list, at)?;
        Some(named.mints)
    };
    assert_eq!(mints(OF_INF), Some([INF, WRAPPED_SOL_MINT]));
    assert_eq!(mints(OF_JUP), Some([JUP, WRAPPED_SOL_MINT]));
    assert_eq!([mints(OF_OTHER), mints(OF_SOL), mints(5)], [None; 3]);
    for mint in [INF, WRAPPED_SOL_MINT, JUP] {
        assert_eq!(MODULE.known(&mint), [LIST]);
    }
    assert!(MODULE.known(&OTHER).is_empty());

    let chain = chain();
    let refused = |at| MODULE.open(&pair(at), &chain).map(|_| ()).unwrap_err();
    assert!(matches!(refused(OF_OTHER), Refusal::Unsupported(_)));
    assert!(matches!(refused(OF_SOL), Refusal::Unsupported(_)));
    assert_eq!(refused(5), Refusal::NotThePool);
    let state = MODULE.open(&Candidate::account(STATE), &chain);
    assert!(matches!(state.map(|_| ()), Err(Refusal::Degenerate(_))));
}

/// What the account says before the pool is opened, held to the pool
/// opened from it, and the descriptor's facts held to the legs it builds.
#[test]
fn the_descriptor_and_the_bytes_hold() {
    let chain = chain();
    for (at, mint) in [(OF_INF, INF), (OF_JUP, JUP)] {
        let pool = opened(&chain, at);
        for (input, output) in [(mint, WRAPPED_SOL_MINT), (WRAPPED_SOL_MINT, mint)] {
            let quoted = pool
                .quote(&query(&chain, input, SOL, Mode::ExactIn))
                .unwrap();
            let req = request(input, output, SOL, quoted.amount);
            check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
        }
        check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
    }
}

/// No quote beats the spot answer by more than the bound the pool
/// declares, both ways, over a ladder of amounts; and a pool worked out,
/// or opened again, answers as one that reads.
#[test]
fn the_spot_answer_and_the_worked_out_pool_hold() {
    let chain = chain();
    let ladder = [1, 2, 3, 10, 1_000, 10_049, SOL, 900 * SOL + 1, u64::MAX];
    for (at, mint) in [(OF_INF, INF), (OF_JUP, JUP)] {
        let pool = opened(&chain, at);
        for input in [mint, WRAPPED_SOL_MINT] {
            check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
            let q = query(&chain, input, SOL, Mode::ExactIn);
            let again = pool.reopen(&chain).unwrap().unwrap();
            assert_eq!(again.quote(&q), pool.quote(&q));
        }
        check::worked_out(&*pool, &ladder, &chain, &CLOCK).unwrap();
    }
}

/// What the program cannot do or does not do now: zero, another mint, more
/// than a reserve holds, a pool or a token stopped, a stake pool not
/// counted this epoch, an account not held.
#[test]
fn each_refusal_says_why() {
    let chain = chain();
    let ask = |chain: &Chain, at, input, amount, mode| {
        opened(chain, at)
            .quote(&query(chain, input, amount, mode))
            .map(|quoted| quoted.amount)
    };
    let sells = |chain: &Chain| ask(chain, OF_JUP, JUP, SOL, Mode::ExactIn);
    let buys = |chain: &Chain| ask(chain, OF_JUP, WRAPPED_SOL_MINT, SOL, Mode::ExactIn);
    // A token less a thousandth, at 1.25, less six hundredths of a
    // hundredth; the way back costs both fees too.
    assert_eq!(sells(&chain), Ok(1_248_000_750));
    assert_eq!(buys(&chain), Ok(799_519_518));
    for mode in [Mode::ExactIn, Mode::ExactOut] {
        for (at, mint) in [(OF_INF, INF), (OF_JUP, JUP)] {
            let none = ask(&chain, at, mint, 0, mode);
            assert!(matches!(none, Err(Refusal::Degenerate(_))));
            assert_eq!(ask(&chain, at, OTHER, 1, mode), Err(Refusal::NotThePool));
            let all = ask(&chain, at, mint, 40_001 * SOL, mode);
            assert_eq!(all, Err(Refusal::NoDepth));
        }
    }

    // The pool disabled, then rebalancing; wrapped SOL taken no more, then
    // jupSOL; jupSOL's stake counted in the epoch before.
    let stopped = |answer| matches!(answer, Err(Refusal::Inactive(_)));
    for at in [13, 14] {
        let chain = chain.turned(&STATE, at);
        assert!(stopped(sells(&chain)) && stopped(buys(&chain)));
    }
    let closed = chain.turned(&LIST, Token::LEN);
    assert!(stopped(buys(&closed)) && sells(&closed) == sells(&chain));
    let closed = chain.turned(&LIST, 2 * Token::LEN);
    assert!(stopped(sells(&closed)) && buys(&closed) == buys(&chain));
    let stale = chain.turned(stake_pool_of(&JUP).unwrap(), 274);
    assert!(stopped(sells(&stale)) && stopped(buys(&stale)));
    // Another layout of the state.
    let other = sells(&chain.turned(&STATE, 12));
    assert!(matches!(other, Err(Refusal::Unsupported(_))));

    let pool = opened(&chain, OF_JUP);
    for read in pool.reads(&JUP, Walk::WIDEST, &chain) {
        let mut unread = chain.clone();
        unread.held.remove(&read);
        assert_eq!(sells(&unread), Err(Refusal::NotHeld(read)));
    }
}
