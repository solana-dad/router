//! The module, from the outside: curves recorded from mainnet
//! (`data/README.md`), each trade held to what the program paid on the same
//! accounts in the conformance bench (`data/swaps.in`), and the contract's
//! checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Moved, Pool,
    Query, Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_trends::accounts::CurveState;
use dad_venue_trends::price::{fee_bps, FEES, LAST_FEE_BPS, TARGET};
use dad_venue_trends::program::PROGRAM;
use dad_venue_trends::{TrendsPool, MODULE};

/// Each recorded curve, by its name in `data/README.md`.
const CURVES: [(&str, &str, &[u8]); 4] = [
    (
        "deep",
        "24QRmeKvDYwEe8oWvPUxxyb7cM4fQjL6AsZuw6ZuFfkU",
        include_bytes!("data/deep-curve.bin"),
    ),
    (
        "older",
        "B81LXN2hTLALPhnq5tDWPMS8xeXVWfkXvXvi88DWCVX6",
        include_bytes!("data/older-curve.bin"),
    ),
    (
        "fresh",
        "yNaUu2CxYkwJacC8qdzZBEkf6Dujq9QsrV8ufCnpLwc",
        include_bytes!("data/fresh-curve.bin"),
    ),
    (
        "migrated",
        "7bNqUGytvA4NsnHuVDbDJniy2KHTrvem9GCeUAKRbGT2",
        include_bytes!("data/migrated-curve.bin"),
    ),
];

/// A trade the program ran: the curve, whether it is a buy, the amount
/// given, what it paid and its fees.
type Row = (&'static str, bool, u64, u64, u64);

const SWAPS: &[Row] = &include!("data/swaps.in");

const TRADER: Address = Address::new_from_array([50; 32]);
const OTHER_WALLET: Address = Address::new_from_array([51; 32]);

const CLOCK: Clock = Clock {
    slot: 1,
    unix_timestamp: 1_700_000_000,
    epoch: 1,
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

/// `data` at `key`, the program's, and nothing else.
fn holding(key: Address, data: &[u8]) -> Chain {
    let account = Account {
        data: Arc::from(data),
        owner: PROGRAM,
        lamports: 1,
    };
    Chain {
        held: HashMap::from([(key, account)]),
    }
}

fn curve(name: &str) -> &'static [u8] {
    CURVES.iter().find(|(n, _, _)| *n == name).unwrap().2
}

/// The curve's address: the one the program derives from its coin.
fn key(name: &str) -> Address {
    let at = CURVES.iter().find(|(n, _, _)| *n == name).unwrap().1;
    at.parse().unwrap()
}

fn coin(name: &str) -> Address {
    CurveState::decode(curve(name)).unwrap().base_mint
}

fn chain(name: &str) -> Chain {
    holding(key(name), curve(name))
}

fn opened(name: &str) -> Arc<dyn Pool> {
    MODULE
        .open(&Candidate::account(key(name)), &chain(name))
        .unwrap()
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

fn input(name: &str, buy: bool) -> Address {
    if buy {
        WRAPPED_SOL_MINT
    } else {
        coin(name)
    }
}

fn request(name: &str, buy: bool, amount_in: u64, amount_out: u64, mode: Mode) -> LegReq {
    LegReq {
        trader: TRADER,
        recipient: TRADER,
        payer: TRADER,
        input: input(name, buy),
        output: input(name, !buy),
        amount_in,
        amount_out,
        slippage_bps: 0,
        mode,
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

/// **Every trade the program ran is priced to the atom**: what it paid and
/// its fees.
#[test]
fn every_trade_the_program_ran_is_priced_to_the_atom() {
    for &(name, buy, amount, paid, fee) in SWAPS {
        let chain = chain(name);
        let quoted = opened(name)
            .quote(&query(&chain, input(name, buy), amount, Mode::ExactIn))
            .unwrap_or_else(|refusal| panic!("{name}: {amount}, buy {buy}: {refusal}"));
        assert_eq!(
            (quoted.amount, quoted.fee_amount, quoted.fee_mint),
            (paid, fee, WRAPPED_SOL_MINT),
            "{name}: {amount}, buy {buy}"
        );
    }
    assert_eq!(SWAPS.len(), 28);
}

/// What a curve's account says before it is opened, held to the curve
/// opened from it, the descriptor's facts to the legs it builds, and what
/// it works out to what it reads.
#[test]
fn the_descriptor_and_the_bytes_hold() {
    for (name, _, _) in CURVES.into_iter().filter(|(n, _, _)| *n != "migrated") {
        let (chain, pool) = (chain(name), opened(name));
        for buy in [true, false] {
            let amount = if buy { 1_000_000 } else { 10_000_000_000 };
            let quoted = match pool.quote(&query(&chain, input(name, buy), amount, Mode::ExactIn)) {
                // A curve that has sold nothing has nothing to pay a sale.
                Err(Refusal::NoDepth) if name == "fresh" && !buy => continue,
                quoted => quoted.unwrap(),
            };
            let req = request(name, buy, amount, quoted.amount, Mode::ExactIn);
            check::descriptor(&MODULE, &*pool, &req, &OTHER_WALLET, &chain, &CLOCK)
                .unwrap_or_else(|why| panic!("{name}, buy {buy}: {why}"));
        }
        check::bytes(&MODULE, &*pool, &chain, &CLOCK).unwrap();
        check::worked_out(&*pool, &[1, 1_000_003, 100_000_000], &chain, &CLOCK).unwrap();
        assert_eq!(MODULE.trading(Role::Pool, curve(name)), Some(true));
        assert_eq!(MODULE.derive(&coin(name))[0].pool, key(name));
    }
}

/// `curve`'s account with other reserves, virtual ones a constant product
/// of the curve's opening.
fn written(name: &str, raised: u64) -> Vec<u8> {
    let mut data = curve(name).to_vec();
    let state = CurveState::decode(&data).unwrap();
    let opened = state.virtual_quote - state.quote_reserve;
    let over = state.virtual_base - state.base_reserve;
    let k = u128::from(opened) * u128::from(1_000_000_000_000_000 + over);
    let quote = opened + raised;
    let base = u64::try_from(k.div_ceil(u128::from(quote))).unwrap();
    for (at, value) in [
        (CurveState::QUOTE_RESERVE_AT, raised),
        (CurveState::VIRTUAL_QUOTE_AT, quote),
        (CurveState::VIRTUAL_BASE_AT, base),
        (CurveState::BASE_RESERVE_AT, base - over),
    ] {
        data[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }
    data
}

/// **No quote beats the spot answer and the bound the curve declares**,
/// both ways, over a ladder of amounts and of lamports raised; and trades
/// come near to the bound, so that a looser one fails.
#[test]
fn the_spot_answer_holds() {
    let mut nearest = [0; 2];
    for name in ["deep", "older"] {
        for raised in [
            1,
            1_000_000,
            4_884_313_879,
            40_000_000_000,
            TARGET - 1_000_000_000,
        ] {
            let data = written(name, raised);
            let chain = holding(key(name), &data);
            let pool = MODULE.open(&Candidate::account(key(name)), &chain).unwrap();
            for buy in [true, false] {
                for amount in (0..60).map(|i| 1u64 << i).chain([
                    99,
                    199,
                    1_099,
                    5_099,
                    1_000_003,
                    333_333_333_333,
                ]) {
                    let q = query(&chain, input(name, buy), amount, Mode::ExactIn);
                    let Ok(quoted) = pool.quote(&q) else {
                        continue;
                    };
                    let (spot, bound) = (pool.at_spot(&q).unwrap(), pool.small_trade_bound(&q));
                    let over = quoted.amount.saturating_sub(spot);
                    assert!(
                        over <= bound,
                        "{name}, {raised} raised, buy {buy}, {amount}: {} over {spot} by more \
                         than {bound}",
                        quoted.amount
                    );
                    if bound > 0 {
                        let per_mille = u128::from(over) * 1_000 / u128::from(bound);
                        nearest[usize::from(buy)] = nearest[usize::from(buy)].max(per_mille);
                    }
                }
            }
        }
    }
    assert_eq!(
        nearest,
        [1_000, 999],
        "a sale and a buy, in thousandths of their bound"
    );
}

/// **A buy past the target takes what fills the curve**: its quote is
/// refused, and the trade takes no more than brings the lamports raised to
/// the target, however much is asked.
#[test]
fn a_buy_past_the_target_is_priced_and_not_quoted() {
    for name in ["deep", "older", "fresh"] {
        let chain = chain(name);
        let pool = TrendsPool::at(key(name), &chain).unwrap();
        let mut took = Vec::new();
        for amount in [90_000_000_000, 1 << 50, u64::MAX] {
            let q = query(&chain, WRAPPED_SOL_MINT, amount, Mode::ExactIn);
            assert_eq!(pool.quote(&q), Err(Refusal::NoDepth), "{name}");
            took.push(pool.traded(&q).unwrap());
        }
        let raised = pool.state().quote_reserve;
        // The least that fills it, but for the two floors of its fees.
        let past = took[0].takes - took[0].fee - (TARGET - raised);
        assert!(past <= 1, "{name}: {past} past the target");
        assert!(took.iter().all(|t| *t == took[0]), "{name}");
        // To the atom, the last buy quoted whole.
        let q = query(&chain, WRAPPED_SOL_MINT, took[0].takes, Mode::ExactIn);
        assert_eq!(pool.quote(&q).unwrap().amount, took[0].amount, "{name}");
        let leg = |amount| {
            pool.leg(
                &request(name, true, amount, 0, Mode::ExactIn),
                &chain,
                &CLOCK,
            )
            .unwrap()
            .amount_in_at
        };
        assert_eq!(
            (leg(took[0].takes), leg(took[0].takes + 1)),
            (Some(8), None)
        );
    }
}

/// A complete curve and one that moved to its pool are inactive, for a
/// quote, a leg and the account's bytes; each says whether it moved.
#[test]
fn a_complete_curve_is_inactive() {
    let landed = Moved::Landed { raised: TARGET };
    for (name, data, moved) in [
        ("migrated", curve("migrated").to_vec(), landed),
        ("deep", written("deep", TARGET), Moved::Waits),
    ] {
        let chain = holding(key(name), &data);
        let pool = MODULE.open(&Candidate::account(key(name)), &chain).unwrap();
        assert_eq!(MODULE.trading(Role::Pool, &data), Some(false), "{name}");
        assert_eq!(pool.moved(), moved, "{name}");
        for buy in [true, false] {
            assert!(matches!(
                pool.quote(&query(&chain, input(name, buy), 1_000, Mode::ExactIn)),
                Err(Refusal::Inactive(_))
            ));
            let req = request(name, buy, 1_000, 1, Mode::ExactIn);
            assert!(matches!(
                pool.leg(&req, &chain, &CLOCK),
                Err(Decline::Layout(_))
            ));
        }
    }
}

/// **The fees by a curve's market value**, each step's last lamport and the
/// first past it.
#[test]
fn the_fees_step_down_with_the_market_value() {
    let mut last = 101;
    for (i, (up_to, bps)) in FEES.into_iter().enumerate() {
        assert_eq!(fee_bps(up_to), bps);
        let next = FEES.get(i + 1).map_or(LAST_FEE_BPS, |(_, bps)| *bps);
        assert_eq!(fee_bps(up_to + 1), next);
        assert!(bps < last);
        last = bps;
    }
}

/// The program pins no output: an exact-out quote is unsupported and an
/// exact-out leg is declined for its shape.
#[test]
fn an_exact_output_is_neither_quoted_nor_built() {
    let (chain, pool) = (chain("deep"), opened("deep"));
    for buy in [true, false] {
        assert!(matches!(
            pool.quote(&query(&chain, input("deep", buy), 1_000, Mode::ExactOut)),
            Err(Refusal::Unsupported(_))
        ));
        let req = request("deep", buy, 1_000, 1_000, Mode::ExactOut);
        assert!(matches!(
            pool.leg(&req, &chain, &CLOCK),
            Err(Decline::ExactOutShape(_))
        ));
    }
}

/// The leg names the program's fifteen accounts, the trader the one signer, and
/// the two token programs of the pair.
#[test]
fn the_leg_is_the_programs_swap() {
    let (chain, pool) = (chain("deep"), opened("deep"));
    for buy in [true, false] {
        let leg = pool
            .leg(&request("deep", buy, 7, 3, Mode::ExactIn), &chain, &CLOCK)
            .unwrap();
        assert_eq!(leg.swap.accounts.len(), 15);
        let signers: Vec<_> = leg.swap.accounts.iter().filter(|a| a.is_signer).collect();
        assert_eq!((signers.len(), signers[0].pubkey), (1, TRADER));
        assert_eq!(
            leg.swap.data[8..],
            [7, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0]
        );
        let programs = [TOKEN_PROGRAM, TOKEN_2022_PROGRAM];
        assert_eq!(leg.input_token_program, programs[usize::from(!buy)]);
        assert_eq!(leg.output_token_program, programs[usize::from(buy)]);
    }
}
