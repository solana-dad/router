//! The module, from the outside: a registry's view of it and pools written
//! by hand, held to the contract's checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, LegReq, Mode, Pool, Query, Refusal,
    Registry, Role, Venue, Walk,
};
use dad_venue_hylo_exchange::accounts::{Hylo, Pair, Price, Staked, Usdc};
use dad_venue_hylo_exchange::program::{
    usdc, Backing, HYLO, HYUSD, PAIRS, PRICES, PROGRAM, STAKED, USDC_PAIR, XSOL,
};
use dad_venue_hylo_exchange::MODULE;

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const BTC: &Backing = &PAIRS[0];
const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);
const PAYER: Address = key(52);
/// The accounts of the prices of BTC and SOL.
const BTC_PRICE: Address = key(60);
const SOL_PRICE: Address = key(61);
const FEED: [u8; 32] = [7; 32];
/// A whole token of nine decimals, and a dollar.
const SOL: u64 = 1_000_000_000;
const DOLLAR: u64 = 1_000_000;

const NOW: i64 = 1_700_000_000;
const CLOCK: Clock = Clock {
    slot: 1_000,
    unix_timestamp: NOW,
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

/// An account written field by field: a number is its units and the power
/// of ten they are of.
struct Bytes(Vec<u8>);

impl Bytes {
    fn of(kind: &[u8], len: usize) -> Bytes {
        let mut bytes = Bytes(vec![0; len]);
        bytes.put(0, kind);
        bytes
    }

    fn put(&mut self, at: usize, bytes: &[u8]) {
        self.0[at..at + bytes.len()].copy_from_slice(bytes);
    }

    fn word(&mut self, at: usize, word: u64) {
        self.put(at, &word.to_le_bytes());
    }

    fn number(&mut self, at: usize, units: u64, power: i8) {
        self.word(at, units);
        self.put(at + 8, &power.to_le_bytes());
    }

    /// The fees of a leveraged token and the limits of an epoch.
    fn terms(&mut self, fees: usize, volumes: usize) {
        for (i, fee) in [30, 50, 30, 100, 100, 400].into_iter().enumerate() {
            self.number(fees + 9 * i, fee, -4);
        }
        for (i, dollars) in [90_000, 10_000, 80_000, 0].into_iter().enumerate() {
            self.number(volumes + 9 * i, dollars * DOLLAR, -6);
        }
        self.word(volumes + 54, CLOCK.epoch);
    }
}

/// BTC's pair: 60,000 hyUSD on it.
fn pair_bytes() -> Vec<u8> {
    let mut d = Bytes::of(&Pair::KIND, Pair::LEN);
    d.put(8, BTC.mint.as_ref());
    d.put(44, BTC_PRICE.as_ref());
    d.put(76, &FEED);
    d.word(108, 60);
    d.number(116, 5_000_000, -9);
    d.number(125, 1_500_000_000, -9);
    d.number(134, 60_000 * DOLLAR, -6);
    d.word(161, CLOCK.epoch);
    d.number(287, 100_000 * SOL, -9);
    d.number(296, 0, -6);
    d.number(305, DOLLAR / 10, -6);
    d.terms(187, 314);
    d.0
}

/// The staked SOL: 1,000 SOL, and 80,000 hyUSD on them.
fn hylo_bytes() -> Vec<u8> {
    let mut d = Bytes::of(&Hylo::KIND, Hylo::LEN);
    d.word(206, 60);
    d.word(304, CLOCK.epoch);
    d.number(312, 1_000 * SOL, -9);
    d.word(321, CLOCK.epoch);
    d.number(365, 1_500_000_000, -9);
    d.number(383, 5_000_000, -9);
    d.put(392, SOL_PRICE.as_ref());
    d.number(424, 8, -4);
    d.number(433, 80_000 * DOLLAR, -6);
    d.number(489, 0, -6);
    d.terms(250, 499);
    d.0
}

fn usdc_bytes() -> Vec<u8> {
    let mut d = Bytes::of(&Usdc::KIND, Usdc::LEN);
    d.number(10, 5, -4);
    d.word(19, 60);
    d.number(27, 5_000_000, -9);
    d.number(36, 9_000 * DOLLAR, -6);
    d.number(46, 1_000_000, -9);
    d.number(55, 20, -4);
    d.number(82, 1_000 * DOLLAR, -6);
    d.0
}

fn staked_bytes(worth: u64) -> Vec<u8> {
    let mut d = Bytes::of(&Staked::KIND, Staked::LEN);
    d.put(8, STAKED.mint.as_ref());
    d.number(122, worth, -9);
    d.word(131, CLOCK.epoch);
    d.0
}

/// `cents` a token, two hundredths of a dollar either side, ten seconds ago.
fn price_bytes(feed: [u8; 32], cents: u64) -> Vec<u8> {
    let mut d = Bytes::of(&Price::KIND, 134);
    d.put(40, &[1]);
    d.put(41, &feed);
    d.word(73, cents * 1_000_000);
    d.word(81, 2_000_000);
    d.put(89, &(-8i32).to_le_bytes());
    d.word(93, NOW as u64 - 10);
    d.word(125, CLOCK.slot - 25);
    d.0
}

fn mint_bytes(supply: u64) -> Vec<u8> {
    let mut d = vec![0u8; 82];
    d[36..44].copy_from_slice(&supply.to_le_bytes());
    d[44] = 6;
    d[45] = 1;
    d
}

fn token_account(mint: Address, owner: Address, amount: u64) -> Vec<u8> {
    let mut d = vec![0u8; 165];
    d[..32].copy_from_slice(mint.as_ref());
    d[32..64].copy_from_slice(owner.as_ref());
    d[64..72].copy_from_slice(&amount.to_le_bytes());
    d[108] = 1;
    d
}

/// One BTC and a half at 64,000 dollars, a thousand SOL at 130.
fn chain() -> Chain {
    let mut chain = Chain::default();
    chain.put(BTC.account, PROGRAM, pair_bytes());
    chain.put(HYLO, PROGRAM, hylo_bytes());
    chain.put(USDC_PAIR, PROGRAM, usdc_bytes());
    chain.put(STAKED.account, PROGRAM, staked_bytes(1_250_000_000));
    chain.put(BTC_PRICE, PRICES, price_bytes(FEED, 6_400_000));
    chain.put(SOL_PRICE, PRICES, price_bytes([8; 32], 13_000));
    chain.put(usdc::ORACLE, PRICES, {
        let mut d = Bytes(price_bytes([9; 32], 100));
        d.word(81, 10_000);
        d.0
    });
    for (mint, supply) in [(BTC.lever, 30_000), (XSOL, 1_000_000)] {
        chain.put(mint, TOKEN_PROGRAM, mint_bytes(supply * DOLLAR));
    }
    for (of, held) in [(BTC, 150_000_000), (&STAKED, 800 * SOL)] {
        let vault = token_account(of.mint, of.vault_auth, held);
        chain.put(of.vault, TOKEN_PROGRAM, vault);
    }
    let vault = token_account(usdc::MINT, usdc::VAULT_AUTH, 5_000 * DOLLAR);
    chain.put(usdc::VAULT, TOKEN_PROGRAM, vault);
    chain
}

/// Every pair of the three accounts.
fn opened(chain: &Chain) -> Vec<Arc<dyn Pool>> {
    let mut all = Vec::new();
    for account in [BTC.account, HYLO, USDC_PAIR] {
        for pair in 0..MODULE.pairs(&chain.held[&account].data) {
            let at = Candidate {
                pair,
                ..Candidate::account(account)
            };
            all.push(MODULE.open(&at, chain).unwrap());
        }
    }
    all
}

/// The one of `base` against `quote`.
fn pool(chain: &Chain, base: Address, quote: Address) -> Arc<dyn Pool> {
    let is = |pool: &Arc<dyn Pool>| {
        let pair = pool.pair();
        (pair.base.mint, pair.quote.mint) == (base, quote)
    };
    opened(chain).into_iter().find(is).unwrap()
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

/// **Each account names its pairs**, and each mint of theirs is known to be
/// of it; a pair of a token
/// the module does not list is none.
#[test]
fn an_account_names_each_of_its_pairs() {
    let chain = chain();
    let pairs = |key: &Address| MODULE.pairs(&chain.held[key].data);
    assert_eq!([&BTC.account, &HYLO, &USDC_PAIR].map(pairs), [2, 2, 1]);
    for pool in opened(&chain) {
        let pair = pool.pair();
        for mint in [pair.base.mint, pair.quote.mint] {
            assert!(MODULE.known(&mint).contains(&pool.key()));
        }
    }
    assert!(MODULE.known(&key(9)).is_empty());

    let mut other = pair_bytes();
    other[8] ^= 1;
    assert!(MODULE.names(Role::Pool, &other).is_none());
    let header = &chain.held[&STAKED.account].data;
    assert!(MODULE.names(Role::Pool, header).is_none());
}

/// What the account says before the pool is opened, held to the pool opened
/// from it, and the descriptor's facts held to the legs it builds.
#[test]
fn the_descriptor_and_the_bytes_hold() {
    let chain = chain();
    let mut legs = 0;
    for pool in opened(&chain) {
        let pair = pool.pair();
        for (input, output) in [
            (pair.base.mint, pair.quote.mint),
            (pair.quote.mint, pair.base.mint),
        ] {
            let quoted = pool.quote(&query(&chain, input, DOLLAR, Mode::ExactIn));
            println!("{input} for {output}: {quoted:?}");
            let Ok(quoted) = quoted else {
                continue;
            };
            let req = request(input, output, DOLLAR, quoted.amount);
            check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
            legs += 1;
        }
        check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
    }
    // All but the two ways hyUSD is redeemed for what backs it: the ratio
    // is over 1.5.
    assert_eq!(legs, 10 - 2);
}

/// No quote beats the spot answer, both ways, over a ladder of amounts; and
/// a pool worked out, or opened again, answers as one that reads.
#[test]
fn the_spot_answer_and_the_worked_out_pool_hold() {
    let chain = chain();
    let ladder = [1, 2, 3, 10, 1_000, 10_049, DOLLAR, SOL + 1, u64::MAX];
    for pool in opened(&chain) {
        let pair = pool.pair();
        for input in [pair.base.mint, pair.quote.mint] {
            check::spot(&*pool, &input, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
            let q = query(&chain, input, SOL, Mode::ExactIn);
            let again = pool.reopen(&chain).unwrap().unwrap();
            assert_eq!(again.quote(&q), pool.quote(&q));
        }
        check::worked_out(&*pool, &ladder, &chain, &CLOCK).unwrap();
    }
}

/// What the program cannot do or does not do now: zero, another mint, an
/// output pinned, more than there is room for, a pair stopped, a yield not
/// taken, a price too old or too wide or of another token, an account not
/// held.
#[test]
fn each_refusal_says_why() {
    let chain = chain();
    let ask = |chain: &Chain, base, quote, input, amount, mode| {
        pool(chain, base, quote)
            .quote(&query(chain, input, amount, mode))
            .map(|quoted| quoted.amount)
    };
    let mints = |chain: &Chain| ask(chain, BTC.mint, HYUSD, BTC.mint, 100_000, Mode::ExactIn);
    let redeems = |chain: &Chain| {
        let out = Mode::ExactIn;
        ask(chain, BTC.lever, BTC.mint, BTC.lever, 1_000 * DOLLAR, out)
    };
    assert_eq!(mints(&chain), Ok(63_576_940));
    assert_eq!(redeems(&chain), Ok(1_865_622));
    for pool in opened(&chain) {
        let pair = pool.pair();
        let ask = |input, amount, mode| pool.quote(&query(&chain, input, amount, mode));
        for input in [pair.base.mint, pair.quote.mint] {
            let none = ask(input, 0, Mode::ExactIn);
            assert!(matches!(none, Err(Refusal::Degenerate(_))));
            let all = ask(input, u64::MAX, Mode::ExactIn);
            // Minted for USDC, hyUSD has no other bound than a u64.
            assert!(input == usdc::MINT || all == Err(Refusal::NoDepth));
            let pinned = ask(input, DOLLAR, Mode::ExactOut);
            let known = matches!(pinned, Err(Refusal::Unsupported(_) | Refusal::Inactive(_)));
            assert!(known, "{pinned:?}");
        }
        let other = ask(key(9), 1, Mode::ExactIn);
        assert_eq!(other.unwrap_err(), Refusal::NotThePool);
        for read in pool.reads(&pair.base.mint, Walk::WIDEST, &chain) {
            let mut unread = chain.clone();
            unread.held.remove(&read);
            let q = query(&unread, pair.base.mint, DOLLAR, Mode::ExactIn);
            assert_eq!(pool.quote(&q).unwrap_err(), Refusal::NotHeld(read));
        }
    }

    // The program paused, the pair paused, its yield not taken; the price of
    // another token.
    let stopped = |answer| matches!(answer, Err(Refusal::Inactive(_)));
    for (key, at) in [
        (HYLO, 478),
        (BTC.account, 286),
        (BTC.account, 161),
        (BTC_PRICE, 41),
    ] {
        let chain = chain.turned(&key, at);
        assert!(stopped(mints(&chain)) && stopped(redeems(&chain)), "{at}");
    }
    // hyUSD owed to its stakers.
    assert!(stopped(redeems(&chain.turned(&BTC.account, 296))));

    // hyUSD is minted on a price of fifteen seconds, the leveraged token on
    // one of sixty, each a second under for the swap to land; both on one as
    // wide as half a hundredth.
    let later = |seconds| Clock {
        unix_timestamp: NOW + seconds,
        ..CLOCK
    };
    for (seconds, minted, redeemed) in [
        (4, true, true),
        (5, false, true),
        (49, false, true),
        (50, false, false),
    ] {
        let runs = |base, quote, input| {
            let clock = later(seconds);
            let q = Query {
                clock: &clock,
                ..query(&chain, input, DOLLAR, Mode::ExactIn)
            };
            pool(&chain, base, quote).quote(&q).is_ok()
        };
        assert_eq!(runs(BTC.mint, HYUSD, BTC.mint), minted, "{seconds}");
        assert_eq!(runs(BTC.lever, BTC.mint, BTC.lever), redeemed, "{seconds}");
    }
    let mut wide = Bytes(price_bytes(FEED, 6_400_000));
    wide.word(81, 32_100_000_000);
    let mut chain = chain.clone();
    chain.put(BTC_PRICE, PRICES, wide.0);
    assert!(stopped(mints(&chain)) && stopped(redeems(&chain)));
}
