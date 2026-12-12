//! The module, from the outside: a registry's view of it, three pools of
//! mainnet opened from their accounts (`data/README.md`), and states
//! written over them where a test needs one the recorded ones do not
//! have.
//!
//! What a swap pays is held to what the venue's own program paid on these
//! same accounts on the conformance bench ([`PAID`]). The other questions
//! are the module's own: what it refuses and why, which accounts it
//! reads, which instruction it builds for whom, what an amount is worth
//! before a swap, and that it derives nothing but a wallet's token
//! accounts.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{
    ASSOCIATED_TOKEN_PROGRAM, INSTRUCTIONS_SYSVAR, SYSTEM_PROGRAM, TOKEN_2022_PROGRAM,
    TOKEN_PROGRAM, WRAPPED_SOL_MINT,
};
use dad_token::pda;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, Image, Inverse, Kind,
    LegReq, Mode, PinsOutput, Pool, Query, Refusal, Registry, Role, SignerBound, Venue, VenueId,
    Walk,
};
use dad_venue_heaven::accounts::PoolState;
use dad_venue_heaven::program::{self, instruction, FEED_PROGRAM, PROGRAM, SOL_USD_FEED};
use dad_venue_heaven::{trade, HeavenPool, MODULE};

const fn at(s: &str) -> Address {
    Address::from_str_const(s)
}

/// A recorded pool: its name, its address, its config's, its coin's and
/// its two vaults', the token program of its coin, and the clock of its
/// slot.
struct Recorded {
    name: &'static str,
    pool: Address,
    config: Address,
    mint: Address,
    base_vault: Address,
    quote_vault: Address,
    coin_program: Address,
    clock: Clock,
}

const fn clock(slot: u64, unix_timestamp: i64) -> Clock {
    Clock {
        slot,
        unix_timestamp,
        epoch: 1_089,
    }
}

const POOLS: [Recorded; 3] = [
    Recorded {
        name: "sol",
        pool: at("G4geKjk9D17ZT14LH6sgRFm1BbUwQnxmfc5RcHjaqH25"),
        config: at("42mepa9xLCtuerAEnnDY43KLRN5dgkrkKvoCT6nDZsyj"),
        mint: at("9MffuqEbKTGY5ceDFjnwUNMnYhiCh8aWDP6xwTXED777"),
        base_vault: at("2a9GCVC4bMEmumRGDg6t8J91aG1mgWbrFGryCNvjQLpz"),
        quote_vault: at("B3GPPWAh2SJk74H6vnn1U83HfTPHtCK69jzponadrT21"),
        coin_program: TOKEN_2022_PROGRAM,
        clock: clock(470_658_978, 1_794_945_424),
    },
    Recorded {
        name: "deep",
        pool: at("EkU9zGSkUnVVK6nhmPSqnxqcKPzt1PicrCjdxSbWo9uA"),
        config: at("KpXrCt3pjJYFind2kgk7nQ3dS6bqjC2Ze3zzE5MQ78v"),
        mint: at("LiGHtkg3uTa9836RaNkKLLriqTNRcMdRAhqjGWNv777"),
        base_vault: at("FjCZrwymiMvdufnrPZLP6NvgZDY8j9KGnLakRic3vQi7"),
        quote_vault: at("HBw4rhjiJ1cXDNQz7395QJ51DskLknwHRAjxYzgBsYnK"),
        coin_program: TOKEN_2022_PROGRAM,
        clock: clock(470_658_573, 1_794_945_337),
    },
    Recorded {
        name: "pro",
        pool: at("2ax7ZmXKd7kpfL2xMuRvaGzSjDZuVX4ZkSyw2NfRkZ3t"),
        config: at("HtYH4a2q1PXPErgNxVPTmoTKbE2Y7cpSQVDAEbQqgKCm"),
        mint: at("EmrXKvj2BCsroWxzna4rUKw4Af9tSqV8proigCi8wNYB"),
        base_vault: at("2YRC9Vus8myJV4GDQ2YrdhE6kMaV61y2uGtTwWr9hjJc"),
        quote_vault: at("HJquQC1AXEZh7XMJbHZ5Hh61EFQret6DMSQNBqLTzbja"),
        coin_program: TOKEN_2022_PROGRAM,
        clock: clock(470_659_381, 1_794_945_512),
    },
];

/// The bytes of the accounts of a recorded pool: the pool, the config,
/// the coin's mint, the feed and the two vaults.
fn bytes(name: &str) -> [&'static [u8]; 6] {
    match name {
        "sol" => [
            include_bytes!("data/sol-pool.bin"),
            include_bytes!("data/sol-config.bin"),
            include_bytes!("data/sol-mint.bin"),
            include_bytes!("data/sol-feed.bin"),
            include_bytes!("data/sol-vault-base.bin"),
            include_bytes!("data/sol-vault-quote.bin"),
        ],
        "deep" => [
            include_bytes!("data/deep-pool.bin"),
            include_bytes!("data/deep-config.bin"),
            include_bytes!("data/deep-mint.bin"),
            include_bytes!("data/deep-feed.bin"),
            include_bytes!("data/deep-vault-base.bin"),
            include_bytes!("data/deep-vault-quote.bin"),
        ],
        _ => [
            include_bytes!("data/pro-pool.bin"),
            include_bytes!("data/pro-config.bin"),
            include_bytes!("data/pro-mint.bin"),
            include_bytes!("data/pro-feed.bin"),
            include_bytes!("data/pro-vault-base.bin"),
            include_bytes!("data/pro-vault-quote.bin"),
        ],
    }
}

/// **What the program paid** on these accounts, on the conformance bench:
/// the pool, whether it was a buy, the amount, what the trader received
/// and the fee the program logged.
const PAID: [(&str, bool, u64, u64, u64); 23] = [
    ("sol", true, 1000, 25173920894, 11),
    ("sol", true, 10009999, 251923722515178, 110108),
    ("sol", true, 1000000000, 24519949602291287, 11000000),
    ("sol", true, 500000000000, 878026845276156313, 5500000000),
    ("sol", false, 1000000000, 39, 0),
    ("sol", false, 1000000000007, 38855, 431),
    ("sol", false, 1000000000000000, 38813412, 431696),
    ("sol", false, 100000000000000000, 3513236547, 39075430),
    ("deep", true, 1000, 117400665, 15),
    ("deep", true, 10009999, 1175170838689, 150148),
    ("deep", true, 1000000000, 117301559221700, 15000000),
    ("deep", true, 500000000000, 41267328142715859, 7500000000),
    ("deep", false, 1000000000, 8266, 124),
    ("deep", false, 1000000000007, 8264161, 125850),
    ("deep", false, 1000000000000000, 8205171578, 124951851),
    ("deep", false, 100000000000000000, 480573884389, 7318384026),
    ("pro", true, 1000, 36025717052282, 3),
    ("pro", true, 10009999, 996339425644015, 30029),
    ("pro", true, 1000000000, 998973296595880, 3000000),
    ("pro", true, 500000000000, 998999945935557, 1500000000),
    ("pro", false, 1000000000007, 26, 0),
    ("pro", false, 100000000000000, 2417, 7),
    ("pro", false, 1000000000000000, 13292, 39),
];

const TRADER: Address = Address::new_from_array([50; 32]);
const OTHER_WALLET: Address = Address::new_from_array([51; 32]);
const PAYER: Address = Address::new_from_array([52; 32]);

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
    fn put(&mut self, key: Address, owner: Address, data: &[u8]) {
        self.held.insert(
            key,
            Account {
                data: Arc::from(data),
                owner,
                lamports: 1,
            },
        );
    }

    /// Writes `value` into the held account `key` at `at`.
    fn write(&mut self, key: &Address, at: usize, value: &[u8]) {
        let account = self.held.get_mut(key).unwrap();
        let mut data = account.data.to_vec();
        data[at..at + value.len()].copy_from_slice(value);
        account.data = Arc::from(data);
    }

    fn without(&self, key: &Address) -> Chain {
        let mut chain = self.clone();
        chain.held.remove(key);
        chain
    }

    fn asked(&self) -> Vec<Address> {
        self.asked.borrow().clone()
    }
}

/// The chain of a recorded pool.
fn chain(r: &Recorded) -> Chain {
    let [pool, config, mint, feed, base_vault, quote_vault] = bytes(r.name);
    let mut c = Chain::default();
    c.put(r.pool, PROGRAM, pool);
    c.put(r.config, PROGRAM, config);
    c.put(r.mint, r.coin_program, mint);
    c.put(SOL_USD_FEED, FEED_PROGRAM, feed);
    c.put(r.base_vault, r.coin_program, base_vault);
    c.put(r.quote_vault, TOKEN_PROGRAM, quote_vault);
    c
}

fn recorded(name: &str) -> &'static Recorded {
    POOLS.iter().find(|r| r.name == name).unwrap()
}

fn open(r: &Recorded, chain: &Chain) -> Result<Arc<dyn Pool>, Refusal> {
    MODULE.open(&Candidate::account(r.pool), chain)
}

fn query<'a>(chain: &'a Chain, clock: &'a Clock, input: Address, amount: u64) -> Query<'a> {
    Query {
        accounts: chain,
        clock,
        input,
        amount,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    }
}

fn request(r: &Recorded, buy: bool, amount_in: u64, amount_out: u64) -> LegReq {
    let (input, output) = if buy {
        (WRAPPED_SOL_MINT, r.mint)
    } else {
        (r.mint, WRAPPED_SOL_MINT)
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
        mode: Mode::ExactIn,
        walk_steps: None,
        walk: Walk::WIDEST,
    }
}

/// **What the module says of its venue**: its number on chain, a
/// constant product in its pool's account, no pinned output, any
/// wallet paid, the feed program loaded beside it, and a row the `swap`
/// program takes.
#[test]
fn the_descriptor_says_what_the_program_does() {
    let info = MODULE.info();
    assert_eq!(info.id, VenueId(11));
    assert_eq!((info.name, info.label), ("Heaven", "Heaven"));
    assert_eq!(info.program, PROGRAM);
    assert_eq!(info.image, Image::Upgradeable(1_633_594));
    assert_eq!(
        info.also_loads,
        &[(FEED_PROGRAM, Image::Upgradeable(1_500_045))]
    );
    assert_eq!(info.kind, Kind::Curve);
    assert_eq!(info.inverse, Inverse::Numeric);
    assert_eq!(
        info.pins_output,
        PinsOutput {
            buy: false,
            sell: false
        }
    );
    assert_eq!(info.signer_bound_output, SignerBound::NEITHER);
    let row = MODULE.row().of(info).unwrap();
    assert_eq!((row.venue_id, row.max_impact_bps, row.n_rules), (11, 0, 3));
    let named: Vec<[u8; 8]> = row.active_rules().iter().map(|rule| rule.disc).collect();
    assert_eq!(
        named,
        [instruction::BUY, instruction::SELL, instruction::PRO_BUY]
    );
    assert!(row
        .active_rules()
        .iter()
        .all(|rule| rule.min_off == trade::MIN_OUT_AT
            && usize::from(rule.data_len) == trade::DATA_LEN));
    let registry = Registry::new([&MODULE as &'static dyn Venue]).unwrap();
    let [pool, config, ..] = bytes("sol");
    let roles = |data: &[u8]| -> Vec<(Address, Role)> {
        registry
            .roles(&PROGRAM, data)
            .map(|(venue, role)| (venue.info().program, role))
            .collect()
    };
    assert_eq!(roles(pool), [(PROGRAM, Role::Pool)]);
    assert_eq!(roles(config), [(PROGRAM, Role::Config)]);
    for r in &POOLS {
        let chain = chain(r);
        let pool = open(r, &chain).unwrap();
        for buy in [true, false] {
            let req = request(
                r,
                buy,
                if buy {
                    1_000_000_000
                } else {
                    1_000_000_000_000_000
                },
                1,
            );
            check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &r.clock)
                .unwrap_or_else(|why| panic!("{}: {why}", r.name));
        }
    }
}

/// **What a pool's account says from its bytes alone** ([`check::bytes`]):
/// the coin and SOL, each with its vault (SOL's the config's, shared
/// among its pools); the byte that enables swaps stops a
/// pool where it is zero, and the time it opens at does not; and a scan
/// of either mint finds the pool, the Pro one which no coin derives.
#[test]
fn the_pools_bytes_say_its_pair_whether_it_trades_and_how_it_is_found() {
    for r in &POOLS {
        let chain = chain(r);
        let pool = open(r, &chain).unwrap();
        check::bytes(&MODULE, &*pool, &chain, &r.clock)
            .unwrap_or_else(|why| panic!("{}: {why}", r.name));
        let named = MODULE.names(Role::Pool, bytes(r.name)[0]).unwrap();
        assert_eq!(named.mints, [r.mint, WRAPPED_SOL_MINT]);
        assert_eq!(named.vaults, [Some(r.base_vault), Some(r.quote_vault)]);
        assert_eq!(MODULE.trading(Role::Pool, bytes(r.name)[0]), Some(true));
        assert_eq!(MODULE.names(Role::Config, bytes(r.name)[0]), None);
        assert_eq!(MODULE.trading(Role::Pool, bytes(r.name)[1]), None);
        let scans = MODULE.scan(&r.mint);
        assert!(scans
            .iter()
            .any(|scan| scan.matches(&PROGRAM, bytes(r.name)[0])));
        assert!(MODULE
            .scan(&WRAPPED_SOL_MINT)
            .iter()
            .any(|scan| scan.matches(&PROGRAM, bytes(r.name)[0])));
        // Stopped by its bytes, and not by the time it opens at.
        let mut disabled = chain.clone();
        disabled.write(&r.pool, 922, &[0]);
        let data = disabled.held[&r.pool].data.clone();
        assert_eq!(MODULE.trading(Role::Pool, &data), Some(false));
        let stopped = open(r, &disabled).unwrap();
        check::bytes(&MODULE, &*stopped, &disabled, &r.clock).unwrap();
        let mut later = chain.clone();
        later.write(
            &r.pool,
            72,
            &(r.clock.unix_timestamp as u64 + 1).to_le_bytes(),
        );
        let data = later.held[&r.pool].data.clone();
        assert_eq!(MODULE.trading(Role::Pool, &data), Some(true));
        let waiting = open(r, &later).unwrap();
        check::bytes(&MODULE, &*waiting, &later, &r.clock).unwrap();
    }
}

/// **A quote is what the program paid**, to the atom, with the fee it
/// logged, on the three recorded pools each way.
#[test]
fn a_quote_is_what_the_program_paid() {
    for (name, buy, amount, received, fee) in PAID {
        let r = recorded(name);
        let chain = chain(r);
        let pool = open(r, &chain).unwrap();
        let input = if buy { WRAPPED_SOL_MINT } else { r.mint };
        let quoted = pool.quote(&query(&chain, &r.clock, input, amount)).unwrap();
        assert_eq!(
            (quoted.amount, quoted.fee_amount, quoted.fee_mint),
            (received, fee, WRAPPED_SOL_MINT),
            "{name} {buy} {amount}"
        );
        assert_eq!(quoted.walk_steps, None);
    }
}

/// **A quote reads the config, the coin's mint, the feed and the vault it
/// pays out of**, in that order, and the list it gives is what it reads;
/// each of them not held is the refusal with its address, and nothing
/// derives an address.
#[test]
fn a_quote_reads_what_it_lists_and_derives_nothing() {
    for r in &POOLS {
        let full = chain(r);
        let pool = open(r, &full).unwrap();
        assert_eq!(
            full.asked(),
            [r.pool],
            "{}: open reads the pool alone",
            r.name
        );
        for (input, paying, amount) in [
            (WRAPPED_SOL_MINT, r.base_vault, 1_000_000_000),
            (r.mint, r.quote_vault, 1_000_000_000_000_000),
        ] {
            let reads = pool.reads(&input, Walk::WIDEST, &full);
            assert_eq!(
                reads,
                [r.config, r.mint, SOL_USD_FEED, paying],
                "{}",
                r.name
            );
            let fresh = chain(r);
            let derived = pda::count::derived();
            pool.quote(&query(&fresh, &r.clock, input, amount)).unwrap();
            pool.at_spot(&query(&fresh, &r.clock, input, amount))
                .unwrap();
            assert_eq!(
                pda::count::derived(),
                derived,
                "{}: a quote derives nothing",
                r.name
            );
            let asked = fresh.asked();
            assert_eq!(&asked[..4], &reads[..], "{}", r.name);
            for key in &reads {
                let less = full.without(key);
                assert_eq!(
                    pool.quote(&query(&less, &r.clock, input, amount)),
                    Err(Refusal::NotHeld(*key)),
                    "{}: {key}",
                    r.name
                );
                assert_eq!(
                    pool.at_spot(&query(&less, &r.clock, input, amount)),
                    Err(Refusal::NotHeld(*key))
                );
            }
        }
    }
}

/// **What the module refuses, and why**, on states written over the
/// recorded pools.
#[test]
fn the_module_refuses_what_the_program_refuses() {
    let r = recorded("sol");
    let base = chain(r);
    let open_on = |chain: &Chain| open(r, chain);
    let quote_on = |chain: &Chain, clock: &Clock, input: Address| {
        open_on(chain).and_then(|pool| pool.quote(&query(chain, clock, input, 1_000_000_000)))
    };
    let label = |answer: Result<dad_venue::Quoted, Refusal>| answer.map_err(|r| r.label());
    let written = |at: usize, value: &[u8], key: Address| {
        let mut c = base.clone();
        c.write(&key, at, value);
        c
    };
    let buy = WRAPPED_SOL_MINT;
    let clock = r.clock;
    // The pool's own bytes.
    assert_eq!(
        label(quote_on(&written(922, &[0], r.pool), &clock, buy)),
        Err("inactive")
    );
    let later = (clock.unix_timestamp as u64 + 1).to_le_bytes();
    assert_eq!(
        label(quote_on(&written(72, &later, r.pool), &clock, buy)),
        Err("inactive")
    );
    let now = (clock.unix_timestamp as u64).to_le_bytes();
    assert!(quote_on(&written(72, &now, r.pool), &clock, buy).is_ok());
    let created_now = written(632, &clock.slot.to_le_bytes(), r.pool);
    assert_eq!(label(quote_on(&created_now, &clock, buy)), Err("inactive"));
    let next_slot = Clock {
        slot: clock.slot + 1,
        ..clock
    };
    assert!(quote_on(&created_now, &next_slot, buy).is_ok());
    for (at, value, label_is) in [
        (90usize, vec![0u8], "degenerate"),
        (90, vec![3], "degenerate"),
        (88, vec![4], "unsupported"),
        (88, vec![0], "unsupported"),
        (824, vec![20], "degenerate"),
        (889, vec![20], "degenerate"),
        (520, vec![0; 8], "degenerate"),
        (857, vec![7; 32], "degenerate"),
        (0, vec![0], "degenerate"),
    ] {
        assert_eq!(
            open_on(&written(at, &value, r.pool))
                .map(|_| ())
                .map_err(|r| r.label()),
            Err(label_is),
            "{at}"
        );
    }
    assert!(open_on(&written(824, &[19], r.pool)).is_ok());
    // The config.
    let capped = written(72, &(u64::MAX - 1).to_le_bytes(), r.config);
    assert_eq!(label(quote_on(&capped, &clock, buy)), Err("unsupported"));
    assert!(
        quote_on(&capped, &clock, r.mint).is_ok(),
        "a sale is not capped"
    );
    let all_in = {
        let mut c = base.clone();
        c.write(&r.config, 96, &9_990u32.to_le_bytes());
        c.write(&r.config, 248, &10u32.to_le_bytes());
        c
    };
    assert_eq!(label(quote_on(&all_in, &clock, buy)), Err("degenerate"));
    let past_the_tiers = {
        let mut c = base.clone();
        c.write(&r.config, 88, &1u64.to_le_bytes());
        c.write(&r.config, 104, &2u64.to_le_bytes());
        c.write(&r.config, 152, &5u64.to_le_bytes());
        c
    };
    assert_eq!(
        label(quote_on(&past_the_tiers, &clock, buy)),
        Err("degenerate")
    );
    // A sale may take all the SOL the config's pools have not lent out,
    // and not a lamport more: what its curve gives, before its fee.
    let pool = open_on(&base).unwrap();
    let sale = query(&base, &clock, r.mint, 1_000_000_000_000_000);
    let gross = dad_venue_heaven::HeavenPool::at(r.pool, &base)
        .unwrap()
        .swap(&sale)
        .unwrap()
        .sol_on_curve;
    let at_gross = written(32, &gross.to_le_bytes(), r.config);
    assert!(pool
        .quote(&query(&at_gross, &clock, r.mint, 1_000_000_000_000_000))
        .is_ok());
    let under = written(32, &(gross - 1).to_le_bytes(), r.config);
    assert_eq!(
        pool.quote(&query(&under, &clock, r.mint, 1_000_000_000_000_000)),
        Err(Refusal::NoDepth)
    );
    let unlent = written(32, &0u64.to_le_bytes(), r.config);
    assert_eq!(label(quote_on(&unlent, &clock, r.mint)), Err("no_depth"));
    assert!(
        quote_on(&unlent, &clock, buy).is_ok(),
        "a buy brings SOL in"
    );
    // The feed.
    for answer in [0i128, -1] {
        let priceless = written(216, &answer.to_le_bytes(), SOL_USD_FEED);
        assert_eq!(label(quote_on(&priceless, &clock, buy)), Err("inactive"));
    }
    assert_eq!(
        label(quote_on(&written(8, &[1], SOL_USD_FEED), &clock, buy)),
        Err("degenerate")
    );
    // The vaults and the coin.
    let empty = written(64, &0u64.to_le_bytes(), r.base_vault);
    assert_eq!(label(quote_on(&empty, &clock, buy)), Err("no_depth"));
    assert!(quote_on(&empty, &clock, r.mint).is_ok());
    let frozen = written(108, &[2], r.base_vault);
    assert_eq!(label(quote_on(&frozen, &clock, buy)), Err("inactive"));
    let mut other_authority = base.clone();
    other_authority.write(&r.mint, 170 + 32, WRAPPED_SOL_MINT.as_ref());
    assert_eq!(
        label(quote_on(&other_authority, &clock, buy)),
        Err("unsupported")
    );
    assert_eq!(
        label(quote_on(&other_authority, &clock, r.mint)),
        Err("unsupported")
    );
    // The query.
    let pool = open_on(&base).unwrap();
    assert_eq!(
        pool.quote(&query(&base, &clock, buy, 0))
            .map_err(|r| r.label()),
        Err("degenerate")
    );
    assert_eq!(
        pool.quote(&query(&base, &clock, r.config, 1)),
        Err(Refusal::NotThePool)
    );
    let pinned = Query {
        mode: Mode::ExactOut,
        ..query(&base, &clock, buy, 1_000)
    };
    assert_eq!(
        pool.quote(&pinned).map_err(|r| r.label()),
        Err("unsupported")
    );
    assert!(!pool.quotes_exact_out(&buy) && !pool.quotes_exact_out(&r.mint));
    assert_eq!(
        pool.quote(&query(&base, &clock, r.mint, 1)),
        Err(Refusal::NoDepth),
        "a sale that pays nothing"
    );
}

/// **A Pro pool is priced on its own fees**, and trades in its first
/// slot: the config's fees move nothing of its quote.
#[test]
fn a_pro_pool_is_priced_on_its_own_fees() {
    let r = recorded("pro");
    let base = chain(r);
    let quoted = |chain: &Chain, clock: &Clock| {
        open(r, chain)
            .unwrap()
            .quote(&query(chain, clock, WRAPPED_SOL_MINT, 1_000_000_000))
            .unwrap()
    };
    let at_rest = quoted(&base, &r.clock);
    let mut config_fees = base.clone();
    config_fees.write(&r.config, 96, &900u32.to_le_bytes());
    assert_eq!(quoted(&config_fees, &r.clock), at_rest);
    let mut own_fees = base.clone();
    own_fees.write(&r.pool, 104, &900u32.to_le_bytes());
    assert_eq!(quoted(&own_fees, &r.clock).fee_amount, 90_000_000);
    let mut created_now = base.clone();
    created_now.write(&r.pool, 632, &r.clock.slot.to_le_bytes());
    assert_eq!(quoted(&created_now, &r.clock), at_rest);
    let mut capped = base.clone();
    capped.write(&r.config, 72, &5u64.to_le_bytes());
    assert_eq!(
        quoted(&capped, &r.clock),
        at_rest,
        "a Pro pool reads no cap"
    );
}

/// **A pool's fees are taken on the side and from the groups its bytes
/// say**, whatever its kind: byte 937 at 1 takes them in the coin, byte
/// 941 at 1 charges the pool's own groups and at 0 its config's. With
/// the fees in the coin, what the program paid on the bench: a buy of a
/// SOL 24,512,866,903,772,215 atoms on the standard pool and
/// 995,976,456,571,880 on the Pro pool, a sale of 10¹⁴ 3,885,046 and
/// 2,418 lamports; on the deep pool, whose market cap is past its
/// config's first cap, at that first tier, 2 % (116,804,622,506 for a
/// buy of 10⁶, 8,222 for a sale of 10⁹). Every other value of either
/// byte is declined.
#[test]
fn a_pools_fees_are_taken_on_the_side_and_from_the_groups_its_bytes_say() {
    for (name, buy, sale, paid) in [
        (
            "sol",
            1_000_000_000,
            100_000_000_000_000,
            (24_512_866_903_772_215, 3_885_046),
        ),
        (
            "pro",
            1_000_000_000,
            100_000_000_000_000,
            (995_976_456_571_880, 2_418),
        ),
        ("deep", 1_000_000, 1_000_000_000, (116_804_622_506, 8_222)),
    ] {
        let r = recorded(name);
        let mut c = chain(r);
        c.write(&r.pool, 937, &[1]);
        let pool = open(r, &c).unwrap();
        let bought = pool
            .quote(&query(&c, &r.clock, WRAPPED_SOL_MINT, buy))
            .unwrap();
        let sold = pool.quote(&query(&c, &r.clock, r.mint, sale)).unwrap();
        assert_eq!((bought.amount, sold.amount), paid, "{name}");
        assert_eq!((bought.fee_mint, sold.fee_mint), (r.mint, r.mint), "{name}");
    }
    // Whose groups: a rate of 900 bps written for a buy in the first tier
    // of group 0 of the config, or of the pool's own. The standard pool's
    // other groups charge it 10 more, the Pro pool's nothing.
    for (name, charged, other) in [
        ("sol", 91_000_000, 11_000_000),
        ("pro", 90_000_000, 3_000_000),
    ] {
        let r = recorded(name);
        let fee = |groups: u8, written: &Address, at: usize| {
            let mut c = chain(r);
            c.write(&r.pool, 941, &[groups]);
            c.write(written, at, &900u32.to_le_bytes());
            let pool = open(r, &c).unwrap();
            pool.quote(&query(&c, &r.clock, WRAPPED_SOL_MINT, 1_000_000_000))
                .unwrap()
                .fee_amount
        };
        let (config, own) = ((r.config, 96), (r.pool, 104));
        assert_eq!(
            [fee(0, &config.0, config.1), fee(0, &own.0, own.1)],
            [charged, other],
            "{name}: its config's"
        );
        assert_eq!(
            [fee(1, &own.0, own.1), fee(1, &config.0, config.1)],
            [charged, other],
            "{name}: its own"
        );
    }
    let r = recorded("sol");
    for (at, value) in [(937usize, 0u8), (937, 3), (937, 255), (941, 2), (941, 255)] {
        let mut c = chain(r);
        c.write(&r.pool, at, &[value]);
        assert_eq!(
            open(r, &c).map(|_| ()).map_err(|r| r.label()),
            Err("unsupported"),
            "{at} at {value}"
        );
    }
}

/// A coin's mint with `extensions` after its first 82 bytes, as type,
/// length and value.
fn mint_with(mint: &[u8], extensions: &[(u16, &[u8])]) -> Vec<u8> {
    let mut d = mint[..82].to_vec();
    d.resize(165, 0);
    d.push(1);
    for (kind, value) in extensions {
        d.extend_from_slice(&kind.to_le_bytes());
        d.extend_from_slice(&u16::try_from(value.len()).unwrap().to_le_bytes());
        d.extend_from_slice(value);
    }
    d
}

/// The value of a `TransferFeeConfig` of `bps` from epoch 0 and no
/// maximum, both its authorities `authority`.
fn three_percent(authority: &Address) -> Vec<u8> {
    let mut value = Vec::new();
    value.extend_from_slice(authority.as_ref());
    value.extend_from_slice(authority.as_ref());
    value.extend_from_slice(&0u64.to_le_bytes());
    for _ in 0..2 {
        value.extend_from_slice(&0u64.to_le_bytes());
        value.extend_from_slice(&u64::MAX.to_le_bytes());
        value.extend_from_slice(&300u16.to_le_bytes());
    }
    value
}

/// **A Pro pool's coin that withholds is priced through what it
/// withholds**, whoever may take it back: the recorded Pro pool, its coin
/// written with 3 % from epoch 0 and no maximum, quotes what the program
/// paid on the bench, a buy of a SOL 969,004,097,698,003 atoms of the
/// 998,973,296,595,880 its vault sends, a sale of 10¹⁴ 2,351 lamports for
/// the 97 % of it that reaches the vault. An extension the program's own
/// reader of the mint does not know, written before the fee, hides it
/// from the program: declined on either kind of pool, and priced where it
/// comes after the fee.
#[test]
fn a_pro_pools_coin_that_withholds_is_priced_through_what_it_withholds() {
    let r = recorded("pro");
    let mint = bytes("pro")[2];
    for authority in [r.config, WRAPPED_SOL_MINT] {
        let fee = three_percent(&authority);
        let mut c = chain(r);
        c.put(r.mint, r.coin_program, &mint_with(mint, &[(1, &fee)]));
        let pool = open(r, &c).unwrap();
        let buy = pool
            .quote(&query(&c, &r.clock, WRAPPED_SOL_MINT, 1_000_000_000))
            .unwrap();
        assert_eq!(
            (buy.amount, buy.fee_amount, buy.fee_mint),
            (969_004_097_698_003, 3_000_000, WRAPPED_SOL_MINT)
        );
        let sale = pool
            .quote(&query(&c, &r.clock, r.mint, 100_000_000_000_000))
            .unwrap();
        assert_eq!((sale.amount, sale.fee_amount), (2_351, 7));
    }
    let pausable = [[3u8; 32].as_slice(), &[0]].concat();
    for r in [recorded("pro"), recorded("sol")] {
        let fee = three_percent(&r.config);
        for (extensions, priced) in [
            ([(26u16, pausable.as_slice()), (1, &fee)], false),
            ([(1, &fee), (26, &pausable)], true),
        ] {
            let mut c = chain(r);
            c.put(
                r.mint,
                r.coin_program,
                &mint_with(bytes(r.name)[2], &extensions),
            );
            let pool = open(r, &c).unwrap();
            for input in [WRAPPED_SOL_MINT, r.mint] {
                let quoted = pool.quote(&query(&c, &r.clock, input, 100_000_000_000_000));
                assert_eq!(
                    quoted.map(|_| ()).map_err(|r| r.label()),
                    if priced { Ok(()) } else { Err("unsupported") },
                    "{} {input}",
                    r.name
                );
            }
        }
    }
}

/// **The leg is the program's instruction**: sixteen accounts, the
/// pool's kind's discriminator, the request's amount and minimum where
/// the program reads them, the wallets' two token accounts, nothing
/// before it and no rent, and the compute of its kind and way.
#[test]
fn a_leg_is_the_programs_instruction_for_whoever_receives() {
    for r in &POOLS {
        let chain = chain(r);
        let pool = open(r, &chain).unwrap();
        for buy in [true, false] {
            let req = LegReq {
                recipient: OTHER_WALLET,
                payer: PAYER,
                slippage_bps: 100,
                ..request(r, buy, 1_000_000, 10_000)
            };
            let leg = pool.leg(&req, &chain, &r.clock).unwrap();
            let pro = r.name == "pro";
            let discriminator = match (pro, buy) {
                (false, true) => instruction::BUY,
                (false, false) => instruction::SELL,
                (true, true) => instruction::PRO_BUY,
                (true, false) => instruction::PRO_SELL,
            };
            assert_eq!(&leg.swap.data[..8], &discriminator);
            assert_eq!(leg.swap.data.len(), trade::DATA_LEN);
            assert_eq!(&leg.swap.data[8..16], &1_000_000u64.to_le_bytes());
            assert_eq!(&leg.swap.data[16..24], &9_900u64.to_le_bytes());
            assert_eq!(leg.amount_in_at, Some(trade::AMOUNT_AT));
            let coin_of = |owner: &Address| pda::ata(owner, &r.coin_program, &r.mint).unwrap();
            let sol_of =
                |owner: &Address| pda::ata(owner, &TOKEN_PROGRAM, &WRAPPED_SOL_MINT).unwrap();
            let (source, destination) = if buy {
                (sol_of(&TRADER), coin_of(&OTHER_WALLET))
            } else {
                (coin_of(&TRADER), sol_of(&OTHER_WALLET))
            };
            assert_eq!((leg.source, leg.destination), (source, destination));
            let keys: Vec<Address> = leg.swap.accounts.iter().map(|m| m.pubkey).collect();
            let (base_account, quote_account) = if buy {
                (destination, source)
            } else {
                (source, destination)
            };
            assert_eq!(
                keys,
                [
                    r.coin_program,
                    TOKEN_PROGRAM,
                    ASSOCIATED_TOKEN_PROGRAM,
                    SYSTEM_PROGRAM,
                    r.pool,
                    TRADER,
                    r.mint,
                    WRAPPED_SOL_MINT,
                    base_account,
                    quote_account,
                    r.base_vault,
                    r.quote_vault,
                    r.config,
                    INSTRUCTIONS_SYSVAR,
                    FEED_PROGRAM,
                    SOL_USD_FEED,
                ]
            );
            assert!(leg.before.is_empty());
            assert_eq!(leg.payer_rent, 0);
            assert_eq!(leg.token_accounts.len(), 2);
            assert_eq!(leg.token_accounts[1].owner, OTHER_WALLET);
            // The swap, by kind and way; a standard coin's one extension, a
            // transfer fee, and its 278 bytes; the trader's account of the
            // coin not held: every extension it could carry past the ones
            // it is made with (seven for the standard coins, eight for the
            // Pro pool's coin of none).
            let expected = match (pro, buy) {
                (true, true) => 43_603 + 8 * 140,
                (true, false) => 43_070 + 8 * 140,
                (false, true) => 48_901 + 1_087 + 526 + 7_791 + 2 + 7 * 140,
                (false, false) => 43_102 + 1_087 + 526 + 7_791 + 2 + 7 * 140,
            };
            assert_eq!(leg.compute_units, expected, "{} {buy}", r.name);
            // The account absent: made with what it carries, none more; and
            // there, with two more than that.
            let coin_account = if buy { destination } else { source };
            let mut absent = chain.clone();
            absent.absent.push(coin_account);
            let made = pool.leg(&req, &absent, &r.clock).unwrap();
            let more = if pro { 8 } else { 7 };
            assert_eq!(made.compute_units, expected - more * 140);
            let mut account = vec![0u8; 165];
            account.push(2);
            let extensions: &[(u16, &[u8])] = if pro {
                &[(7, &[]), (8, &[0]), (11, &[0])]
            } else {
                &[(7, &[]), (2, &[0; 8]), (8, &[0]), (11, &[0])]
            };
            for (kind, value) in extensions {
                account.extend_from_slice(&kind.to_le_bytes());
                account.extend_from_slice(&(value.len() as u16).to_le_bytes());
                account.extend_from_slice(value);
            }
            let mut there = chain.clone();
            there.put(coin_account, r.coin_program, &account);
            let leg_there = pool.leg(&req, &there, &r.clock).unwrap();
            assert_eq!(leg_there.compute_units, expected - (more - 2) * 140);
            let pinned = LegReq {
                mode: Mode::ExactOut,
                ..req
            };
            assert!(matches!(
                pool.leg(&pinned, &chain, &r.clock),
                Err(Decline::ExactOutShape(_))
            ));
        }
        let wrong = LegReq {
            output: r.config,
            ..request(r, true, 1, 1)
        };
        assert!(matches!(
            pool.leg(&wrong, &chain, &r.clock),
            Err(Decline::Layout(_))
        ));
        let mut disabled = chain.clone();
        disabled.write(&r.pool, 922, &[0]);
        let pool = open(r, &disabled).unwrap();
        assert_eq!(
            pool.leg(&request(r, true, 1, 1), &disabled, &r.clock),
            Err(Decline::Layout("the pool's swaps are disabled"))
        );
    }
}

/// **A coin's standard pool is derived from the coin**, a Pro pool is
/// not, and a pool opened again is the pool opened.
#[test]
fn a_coins_pool_is_derived_and_opened_again() {
    for r in &POOLS {
        let candidates = MODULE.derive(&r.mint);
        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].pool == r.pool, r.name != "pro", "{}", r.name);
        assert_eq!(program::pool(&r.mint), Some(candidates[0].pool));
        let chain = chain(r);
        let pool = open(r, &chain).unwrap();
        let again = pool.reopen(&chain).unwrap().unwrap();
        for input in [WRAPPED_SOL_MINT, r.mint] {
            assert_eq!(
                again.quote(&query(&chain, &r.clock, input, 1_000_000_000)),
                pool.quote(&query(&chain, &r.clock, input, 1_000_000_000))
            );
        }
        let typed = HeavenPool::at(r.pool, &chain).unwrap();
        assert_eq!(typed.state(), &PoolState::decode(bytes(r.name)[0]).unwrap());
    }
}

/// The amounts the contract's page is held on: 1, 2 and 5 times every
/// power of ten from an atom to past every balance.
fn spot_ladder() -> Vec<u64> {
    let mut amounts = Vec::new();
    let mut ten = Some(1u64);
    while let Some(t) = ten {
        amounts.extend([1u64, 2, 5].iter().filter_map(|d| t.checked_mul(*d)));
        ten = t.checked_mul(10);
    }
    amounts
}

/// **The spot answer is held to the contract's page** ([`check::spot`]),
/// each way, on the whole ladder and with the bound the pool declares
/// (`Pool::small_trade_bound`); and on every amount to two thousand and a
/// ladder of 9,973 steps past it, **a swap is paid over the answer by no
/// more than the pool declares, and that by less than the bound the
/// crate's page states** with every group charging (`k = 4`): with the
/// fees in SOL, what `k` lamports buy at the pool's price before its fee
/// on a buy, `k` lamports on a sale; with the fees in the coin (each pool
/// written so), `k` atoms of the coin on a buy, what `k` atoms pay on a
/// sale. Where it declares nothing, no swap is paid over the answer.
#[test]
fn the_spot_answer_is_held_to_the_contracts_page_and_its_exception_to_its_bound() {
    let (mut told, mut beaten, mut over, mut declared) = (0, 0, 0, 0);
    // On each side (the fees in SOL or in the coin, a buy or a sale), how
    // near a quote comes to the bound declared for it: the least atoms
    // between them where a bound is declared. A bound looser than the
    // floors leave reads farther.
    let mut nearest = [u64::MAX; 4];
    for (r, in_coin) in POOLS.iter().flat_map(|r| [(r, false), (r, true)]) {
        let mut chain = chain(r);
        if in_coin {
            chain.write(&r.pool, 937, &[1]);
        }
        let pool = open(r, &chain).unwrap();
        let state = PoolState::decode(bytes(r.name)[0]).unwrap();
        for input in [WRAPPED_SOL_MINT, r.mint] {
            let held = check::spot(
                &*pool,
                &input,
                &spot_ladder(),
                Walk::WIDEST,
                &chain,
                &r.clock,
            )
            .unwrap_or_else(|why| panic!("{} {input}: {why}", r.name));
            told += held.pointed;
            beaten += held.beaten;
            let buy = input == WRAPPED_SOL_MINT;
            // Every group charging: the page's bound at its largest.
            let k = 4u128;
            let (b, q) = (
                u128::from(state.base_reserve),
                u128::from(state.quote_reserve),
            );
            let bound = match (in_coin, buy) {
                (false, true) => (k * b).div_ceil(q),
                (false, false) | (true, true) => k,
                (true, false) => (k * q).div_ceil(b),
            };
            for amount in (1..2_000u64)
                .chain((1..200).map(|n| n * 9_973))
                .chain(spot_ladder())
            {
                let ask = query(&chain, &r.clock, input, amount);
                let answer = pool.at_spot(&ask).unwrap();
                let beats = pool.small_trade_bound(&ask);
                assert!(
                    u128::from(beats) < bound,
                    "{} {input} {amount}, in the coin {in_coin}: declares {beats}",
                    r.name
                );
                declared += u32::from(beats != 0);
                if let Ok(quoted) = pool.quote(&ask) {
                    assert!(
                        quoted.amount <= answer + beats,
                        "{} {input} {amount}, in the coin {in_coin}: {} against {answer} and {beats}",
                        r.name,
                        quoted.amount
                    );
                    over += u32::from(quoted.amount > answer);
                    if beats != 0 {
                        let side = 2 * usize::from(in_coin) + usize::from(!buy);
                        nearest[side] = nearest[side].min(answer + beats - quoted.amount);
                    }
                }
            }
        }
    }
    assert!(told > 0);
    // The quotes of the ladder that beat their answer, those of the fine
    // amounts, and the fine amounts the pool declares a bound for; and how
    // near a quote comes to its bound on each side: a buy and a sale with
    // the fees in SOL, and in the coin. A buy with the fees in SOL comes
    // an atom short of it at the nearest, the atom the curve's floor
    // takes; a sale with them in the coin is declared none at any amount
    // here, the atoms its floors leave worth under a lamport.
    assert_eq!(
        (beaten, over, declared, nearest),
        (33, 4_602, 10_752, [1, 0, 0, u64::MAX])
    );
}

/// A generator of bytes, the same on every run.
struct Xorshift(u64);

impl Xorshift {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
}

/// **No bytes make the module panic**: the recorded accounts with bytes
/// written at random over them, and cut short, opened, quoted both ways,
/// valued and built on.
#[test]
fn no_bytes_make_the_module_panic() {
    let mut rng = Xorshift(0x9E37_79B9_7F4A_7C15);
    for r in &POOLS {
        let keys = [
            r.pool,
            r.config,
            r.mint,
            SOL_USD_FEED,
            r.base_vault,
            r.quote_vault,
        ];
        for _ in 0..3_000 {
            let mut c = chain(r);
            let key = keys[(rng.next() % 6) as usize];
            let len = c.held[&key].data.len();
            for _ in 0..1 + rng.next() % 8 {
                let at = (rng.next() % len as u64) as usize;
                let value = rng.next().to_le_bytes();
                let n = (1 + rng.next() % 8).min((len - at) as u64) as usize;
                c.write(&key, at, &value[..n]);
            }
            if rng.next().is_multiple_of(8) {
                let account = c.held.get_mut(&key).unwrap();
                let cut = (rng.next() % len as u64) as usize;
                account.data = Arc::from(&account.data[..cut]);
            }
            let Ok(pool) = open(r, &c) else { continue };
            for input in [WRAPPED_SOL_MINT, r.mint] {
                let amount = rng.next() >> (rng.next() % 64);
                let _ = pool.quote(&query(&c, &r.clock, input, amount));
                let _ = pool.at_spot(&query(&c, &r.clock, input, amount));
                let _ = pool.at_spot(&Query {
                    mode: Mode::ExactOut,
                    ..query(&c, &r.clock, input, amount)
                });
                let _ = pool.leg(
                    &request(r, input == WRAPPED_SOL_MINT, amount, 1),
                    &c,
                    &r.clock,
                );
                let _ = pool.reopen(&c);
            }
        }
    }
}

/// **A pool worked out answers as it reads, and reads nothing**
/// ([`check::worked_out`]): every recorded pool, its fees in SOL and in the
/// coin, and with its coin's supply another one, which picks other tiers.
#[test]
fn a_pool_worked_out_answers_as_it_reads_and_reads_nothing() {
    let amounts = [1, 1_000_000, 5_000_000_000, 900_000_000_000];
    let mut priced = 0;
    for (r, in_coin) in POOLS.iter().flat_map(|r| [(r, false), (r, true)]) {
        let mut chain = chain(r);
        if in_coin {
            chain.write(&r.pool, 937, &[1]);
        }
        let pool = open(r, &chain).unwrap();
        let held = check::worked_out(&*pool, &amounts, &chain, &r.clock)
            .unwrap_or_else(|why| panic!("{}: {why}", r.name));
        priced += u32::from(held.priced > 0);
    }
    // A Pro pool's coin that withholds.
    let r = recorded("pro");
    let mut taxed = chain(r);
    let mint = mint_with(bytes("pro")[2], &[(1, &three_percent(&r.config))]);
    taxed.put(r.mint, r.coin_program, &mint);
    let pool = open(r, &taxed).unwrap();
    let held = check::worked_out(&*pool, &amounts, &taxed, &r.clock).unwrap();
    priced += u32::from(held.priced > 0);
    assert!(priced > 3, "{priced}");
}
