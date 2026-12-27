//! The module, from the outside: a registry's view of it and the program's
//! accounts written by hand, held to the contract's checks
//! (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, Kept, LegReq, Mode, Pool,
    Query, Refusal, Role, Venue, Walk,
};
use dad_venue_m_swap::program::{
    account, pair_at, Dollar, Yield, DOLLARS, M, M_ACCOUNT, PAIRS, POOL, PROGRAM,
};
use dad_venue_m_swap::MODULE;

const fn key(n: u8) -> Address {
    Address::new_from_array([n; 32])
}

const TRADER: Address = key(50);
const OTHER_WALLET: Address = key(51);
const PAYER: Address = key(52);

const CLOCK: Clock = Clock {
    slot: 1,
    unix_timestamp: 1_700_000_000,
    epoch: 1,
};

/// What an atom of M is worth, and what one of the dollar that earns was
/// when M was worth one and a tenth.
const OF_M: f64 = 1.111;
const COUNTED: [u64; 2] = [1_100_000_000_000, 1_050_000_000_000];
/// The M that backs each dollar.
const BACKED: u64 = 1_000_000_000_000;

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
    fn with(mut self, key: Address, owner: Address, data: Vec<u8>) -> Chain {
        let account = Account {
            data: Arc::from(data),
            owner,
            lamports: 1,
        };
        self.held.insert(key, account);
        self
    }

    /// The account at `key` with `bytes` written at `at`.
    fn write(&self, key: Address, at: usize, bytes: &[u8]) -> Chain {
        let account = &self.held[&key];
        let mut data = account.data.to_vec();
        data[at..at + bytes.len()].copy_from_slice(bytes);
        self.clone().with(key, account.owner, data)
    }
}

/// The program's account, listing `dollars` after one wallet that may take M.
fn listed(dollars: &[Dollar]) -> Vec<u8> {
    let mut data = account::POOL.to_vec();
    data.extend([253]);
    data.extend(key(1).to_bytes());
    data.extend(1u32.to_le_bytes());
    data.extend(key(2).to_bytes());
    data.extend((dollars.len() as u32).to_le_bytes());
    for dollar in dollars {
        for field in [dollar.program, dollar.mint, dollar.token_program] {
            data.extend(field.to_bytes());
        }
    }
    data
}

/// The own account of `dollar`, which lets the program in and no other.
fn terms(dollar: &Dollar) -> Vec<u8> {
    let mut data = account::DOLLAR.to_vec();
    data.extend(key(1).to_bytes());
    data.push(0);
    for field in [dollar.mint, M, key(3)] {
        data.extend(field.to_bytes());
    }
    data.extend([255, 254, 253, dollar.earns as u8]);
    match dollar.earns {
        Yield::None => {}
        Yield::Scaled => {
            for word in [0, COUNTED[0], COUNTED[1]] {
                data.extend(word.to_le_bytes());
            }
        }
        Yield::PaidOut => data.extend([0; 56]),
    }
    data.extend(1u32.to_le_bytes());
    data.extend(POOL.to_bytes());
    data
}

fn mint_bytes() -> Vec<u8> {
    let mut data = vec![0u8; 82];
    data[36..44].copy_from_slice(&(2 * BACKED).to_le_bytes());
    data[44] = 6;
    data[45] = 1;
    data
}

/// M's mint, with its multiplier.
fn m_bytes() -> Vec<u8> {
    let mut data = mint_bytes();
    data.resize(165, 0);
    data.push(1);
    data.extend([25, 0, 56, 0]);
    data.extend([0; 48]);
    data.extend(OF_M.to_le_bytes());
    data
}

fn holds_m(amount: u64) -> Vec<u8> {
    let mut data = vec![0u8; 165];
    data[..32].copy_from_slice(M.as_ref());
    data[64..72].copy_from_slice(&amount.to_le_bytes());
    data[108] = 1;
    data
}

fn chain() -> Chain {
    let mut chain = Chain::default()
        .with(POOL, PROGRAM, listed(&DOLLARS))
        .with(M, TOKEN_2022_PROGRAM, m_bytes())
        .with(M_ACCOUNT, TOKEN_2022_PROGRAM, holds_m(0));
    for dollar in &DOLLARS {
        chain = chain
            .with(dollar.global, dollar.program, terms(dollar))
            .with(dollar.mint, dollar.token_program, mint_bytes())
            .with(dollar.vault, TOKEN_2022_PROGRAM, holds_m(BACKED));
    }
    chain
}

fn opened(chain: &Chain, pair: u16) -> Result<Arc<dyn Pool>, Refusal> {
    let at = Candidate {
        pair,
        ..Candidate::account(POOL)
    };
    MODULE.open(&at, chain)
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

fn request(input: Address, output: Address, amounts: [u64; 2], mode: Mode) -> LegReq {
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: PAYER,
        input,
        output,
        amount_in: amounts[0],
        amount_out: amounts[1],
        slippage_bps: 0,
        mode,
        walk_steps: None,
        walk: Walk::WIDEST,
    }
}

/// What the account says before a pair is opened, held to the pair opened
/// from it, and the descriptor's facts held to the legs it builds: on every
/// pair, both ways.
#[test]
fn the_descriptor_and_the_bytes_hold() {
    const AMOUNT: u64 = 100_000_007;
    let chain = chain();
    let data = chain.held[&POOL].data.clone();
    assert_eq!(MODULE.pairs(&data), PAIRS);
    for place in 0..PAIRS {
        let pool = opened(&chain, place).unwrap();
        let mints = pair_at(place).unwrap().map(|dollar| dollar.mint);
        let named = MODULE.names_pair(Role::Pool, &data, place).unwrap();
        assert_eq!(named.mints, mints);
        let [base, quote] = mints;
        for (input, output) in [(base, quote), (quote, base)] {
            let quoted = pool.quote(&query(&chain, input, AMOUNT, Mode::ExactIn));
            let amounts = [AMOUNT, quoted.unwrap().amount];
            let req = request(input, output, amounts, Mode::ExactIn);
            check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK).unwrap();
            assert_eq!(MODULE.known(&input), [POOL]);
        }
        check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
    }
    assert!(opened(&chain, PAIRS).is_err());
    assert_eq!(MODULE.names_pair(Role::Pool, &data, PAIRS), None);
    assert!(MODULE.known(&M).is_empty());
}

/// No quote beats the spot answer by more than the bound, over a ladder of
/// amounts, both ways; and a pair worked out answers as one that reads.
#[test]
fn the_spot_answer_and_the_worked_out_pair_hold() {
    let chain = chain();
    let ladder = [1, 2, 19, 1_000, 100_000_007, BACKED, u64::MAX];
    for place in 0..PAIRS {
        let pool = opened(&chain, place).unwrap();
        for dollar in pair_at(place).unwrap() {
            check::spot(&*pool, &dollar.mint, &ladder, Walk::WIDEST, &chain, &CLOCK).unwrap();
        }
    }
    for place in [0, PAIRS - 1] {
        let pool = opened(&chain, place).unwrap();
        check::worked_out(&*pool, &ladder, &chain, &CLOCK).unwrap();
    }
}

/// One for one, but for the dollar that earns, worth 1.0605 here; the leg is
/// of the dollars, wherever they are.
#[test]
fn a_swap_is_of_dollars() {
    let chain = chain();
    let pool = opened(&chain, 0).unwrap();
    let [earns, flat] = pair_at(0).unwrap().map(|dollar| dollar.mint);
    let ask = |input, amount, mode| {
        pool.quote(&query(&chain, input, amount, mode))
            .map(|quoted| quoted.amount)
    };
    const IN: Mode = Mode::ExactIn;
    const OUT: Mode = Mode::ExactOut;
    for (input, output, mode, given, other, dollars, at) in [
        (earns, flat, IN, 1_000_000, 1_060_501, 1_060_501, Some(17)),
        (earns, flat, OUT, 1_060_500, 1_000_000, 1_060_500, None),
        (flat, earns, IN, 1_060_499, 999_999, 1_060_499, Some(8)),
        (flat, earns, OUT, 1_000_000, 1_060_500, 1_060_500, None),
    ] {
        assert_eq!(ask(input, given, mode), Ok(other));
        let amounts = match mode {
            Mode::ExactIn => [given, other],
            Mode::ExactOut => [other, given],
        };
        let req = request(input, output, amounts, mode);
        let leg = pool.leg(&req, &chain, &CLOCK).unwrap();
        assert_eq!(leg.swap.data[8..16], u64::to_le_bytes(dollars));
        assert_eq!(leg.amount_in_at, at);
        if let Some(at) = at.map(usize::from) {
            assert_eq!(leg.swap.data[at..at + 8], given.to_le_bytes());
        }
        let kept = pool.keeps_input(&query(&chain, input, given, mode));
        assert_eq!(kept == Kept::Dust, input == earns);
        assert_eq!(kept == Kept::Nothing, input != earns);
    }
    assert!(pool.requires_swap_program(&earns, IN));

    // Less than an atom of M, and more than there is.
    assert_eq!(ask(flat, 1, IN), Err(Refusal::NoDepth));
    assert_eq!(ask(flat, 2 * BACKED, IN), Err(Refusal::NoDepth));
    assert_eq!(ask(key(99), 1, IN), Err(Refusal::NotThePool));
    assert!(matches!(ask(flat, 0, IN), Err(Refusal::Degenerate(_))));
    let stranger = request(key(99), flat, [1_000, 1_000], IN);
    let same = request(flat, flat, [1_000, 1_000], IN);
    for req in [stranger, same] {
        let leg = pool.leg(&req, &chain, &CLOCK);
        assert!(matches!(leg, Err(Decline::Layout(_))));
    }
}

/// What stops a dollar stops its pairs and no other; an account that is not
/// what it should be is said so; one not held is named.
#[test]
fn what_stops_a_dollar_stops_its_pairs() {
    let chain = chain();
    let ask = |chain: &Chain, place| {
        let pool = opened(chain, place)?;
        let input = pool.pair().quote.mint;
        let quoted = pool.quote(&query(chain, input, 1_000_000, Mode::ExactIn));
        quoted.map(|quoted| quoted.amount)
    };
    let [earns, wrapped] = pair_at(0).unwrap();
    // The two that follow neither.
    let others = PAIRS - 1;
    assert_eq!(wrapped.token_program, TOKEN_2022_PROGRAM);
    assert!(DOLLARS.iter().any(|of| of.token_program == TOKEN_PROGRAM));

    let let_in = chain.held[&wrapped.global].data.len() - 32;
    let unlisted = chain.clone().with(POOL, PROGRAM, listed(&DOLLARS[2..]));
    let stopped = [
        unlisted.clone(),
        chain.write(wrapped.global, let_in, &[9; 32]),
        chain.write(wrapped.vault, 108, &[2]),
        // M worth less than when the dollar that earns was counted.
        chain.write(
            earns.global,
            140 + 1 + 8,
            &1_112_000_000_000u64.to_le_bytes(),
        ),
    ];
    for chain in &stopped {
        assert!(matches!(ask(chain, 0), Err(Refusal::Inactive(_))));
        assert_eq!(ask(chain, others), Ok(1_000_000));
    }
    let data = &unlisted.held[&POOL].data;
    assert_eq!(MODULE.names_pair(Role::Pool, data, 0), None);
    assert!(MODULE.names_pair(Role::Pool, data, others).is_some());

    // The issuer keeps a part of what M earned since.
    let shared = chain.write(earns.global, 140 + 1, &1u64.to_le_bytes());
    assert!(matches!(ask(&shared, 0), Err(Refusal::Unsupported(_))));

    for chain in [
        chain.write(wrapped.global, 41, &[9; 32]),
        chain.write(wrapped.vault, 0, &[9; 32]),
        chain.write(M, 166, &[24]),
        chain.write(M, 166 + 4 + 48, &f64::NAN.to_le_bytes()),
        chain.write(POOL, 0, &[0]),
        chain.clone().with(POOL, key(9), listed(&DOLLARS)),
    ] {
        assert!(matches!(ask(&chain, 0), Err(Refusal::Degenerate(_))));
    }
    let pool = opened(&chain, 0).unwrap();
    for read in pool.reads(&wrapped.mint, Walk::WIDEST, &chain) {
        let mut less = chain.clone();
        less.held.remove(&read);
        assert_eq!(ask(&less, 0), Err(Refusal::NotHeld(read)));
    }
}
