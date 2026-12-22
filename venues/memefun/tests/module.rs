//! The module, from the outside: curves recorded from mainnet
//! (`data/README.md`), each trade held to what the program paid on the same
//! accounts in the conformance bench (`data/swaps.in`), and the contract's
//! checks (`dad_venue::check`).

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Decline, Held, LegReq, Mode, Pool, Query,
    Refusal, Registry, Role, Venue, Walk,
};
use dad_venue_memefun::accounts::CurveState;
use dad_venue_memefun::price::{Curve, DRAIN_CAP_BPS};
use dad_venue_memefun::program::PROGRAM;
use dad_venue_memefun::MODULE;

/// Each recorded curve, by its name in `data/README.md`.
const CURVES: [(&str, &str, &[u8]); 4] = [
    (
        "tapered",
        "2PWyMpiEjv6EBN3gKkpjZhczpG3KGZLFhNzMcPwsXNEo",
        include_bytes!("data/tapered-curve.bin"),
    ),
    (
        "linear",
        "ChGu45jJBhB8qfTWmn7NbnVRGNNsuHJSB2xFU75tz2K7",
        include_bytes!("data/linear-curve.bin"),
    ),
    (
        "early",
        "BxLariZcxmEVx2VzWH1bkVK3a8APiCW4i5GndLKf6v7A",
        include_bytes!("data/early-curve.bin"),
    ),
    (
        "fresh",
        "3npC1V1eCpSGrqga2hMwCxVzXGu2UkqTmgETBNypDnBc",
        include_bytes!("data/fresh-curve.bin"),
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
    CurveState::decode(curve(name)).unwrap().mint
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
    assert_eq!(SWAPS.len(), 47);
}

/// What a curve's account says before it is opened, held to the curve
/// opened from it, the descriptor's facts to the legs it builds, and what
/// it works out to what it reads.
#[test]
fn the_descriptor_and_the_bytes_hold() {
    for (name, _, _) in CURVES {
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

/// `curve`'s account with other lamports raised and coins held, its virtual
/// lamports those the program would have written.
fn written(name: &str, raised: u64, coins: u64, change: impl FnOnce(&mut [u8])) -> Vec<u8> {
    let mut data = curve(name).to_vec();
    let mut put = |at: usize, value: u64| data[at..at + 8].copy_from_slice(&value.to_le_bytes());
    put(CurveState::REAL_SOL_AT, raised);
    put(CurveState::REAL_TOKEN_AT, coins);
    put(CurveState::VIRTUAL_TOKEN_AT, coins);
    change(&mut data);
    let state = CurveState::decode(&data).unwrap();
    let x = Curve::new(&state).map_or(1, |c| c.virtual_sol(u128::from(raised)).unwrap() as u64);
    data[CurveState::VIRTUAL_SOL_AT..][..8].copy_from_slice(&x.to_le_bytes());
    data
}

/// **No quote beats the spot answer and the bound the curve declares**,
/// both ways, over a ladder of amounts, as recorded and at lamports raised
/// around every point where a rate changes: where the drain stops on either
/// shape, and the fees' threshold. On the linear shape a trade across the
/// point where the drain stops beats the answer, by the bound or a little
/// under it.
#[test]
fn the_spot_answer_holds() {
    // The nearest a buy, a sale and a trade across the drain's end come to
    // their bound, in thousandths of it.
    let mut nearest = [0; 3];
    for (name, _, bytes) in CURVES {
        let mut states = vec![bytes.to_vec()];
        for raised in [
            1,
            83_372_142_856,
            83_372_142_857,
            83_372_142_858,
            90_000_000_000,
            166_744_285_714,
            166_744_285_715,
            349_999_999_999,
            350_000_000_000,
            9_000_000_000_000,
        ] {
            states.push(written(name, raised, 300_000_000_000_000, |_| ()));
        }
        for data in states {
            let chain = holding(key(name), &data);
            let pool = MODULE.open(&Candidate::account(key(name)), &chain).unwrap();
            for buy in [true, false] {
                let from = input(name, buy);
                for amount in (0..60)
                    .map(|i| 1u64 << i)
                    .chain([1_000_003, 333_333_333_333])
                {
                    let q = query(&chain, from, amount, Mode::ExactIn);
                    let Ok(quoted) = pool.quote(&q) else {
                        continue;
                    };
                    let spot = pool.at_spot(&q).unwrap();
                    let bound = pool.small_trade_bound(&q);
                    let over = quoted.amount.saturating_sub(spot);
                    assert!(
                        over <= bound,
                        "{name}, buy {buy}, {amount}: {} over {spot} by more than {bound}",
                        quoted.amount
                    );
                    let kind = if bound > 1_000_000 {
                        2
                    } else {
                        usize::from(!buy)
                    };
                    let per_mille = u128::from(over) * 1_000 / u128::from(bound);
                    nearest[kind] = nearest[kind].max(per_mille);
                }
            }
        }
    }
    println!("{nearest:?}");
    assert_eq!(nearest, [986, 990, 990]);
}

/// **What a sale leaves is what the program finds**: the closed form of the
/// lamports left is the most whose virtual lamports are not above the
/// sale's, at every drain and at any size of the numbers.
#[test]
fn the_lamports_left_are_the_most_that_fit() {
    let mut seed = 7u64;
    let mut random = |under: u64| {
        seed = seed
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (seed >> 1) % under + 1
    };
    let mut held = 0;
    for name in ["tapered", "linear"] {
        for _ in 0..20_000 {
            let drain = random(u64::from(DRAIN_CAP_BPS)) as u16;
            let scale = random(48);
            let opening = random(1 << scale);
            let mut state = CurveState::decode(curve(name)).unwrap();
            (state.drain_bps, state.initial_virtual_sol) = (drain, opening);
            let c = Curve::new(&state).unwrap();
            let scale = random(48);
            let x = u128::from(opening) + u128::from(random(1 << scale));
            let left = c.raised_at(x).unwrap();
            assert!(c.virtual_sol(left).unwrap() <= x, "{c:?} {x} {left}");
            if name == "tapered" {
                assert!(c.virtual_sol(left + 1).unwrap() > x, "{c:?} {x} {left}");
            }
            held += 1;
        }
    }
    assert_eq!(held, 40_000);
}

/// The program pins no output: an exact-out quote is unsupported and an
/// exact-out leg is declined for its shape.
#[test]
fn an_exact_output_is_neither_quoted_nor_built() {
    let (chain, pool) = (chain("tapered"), opened("tapered"));
    for buy in [true, false] {
        assert!(matches!(
            pool.quote(&query(&chain, input("tapered", buy), 1_000, Mode::ExactOut)),
            Err(Refusal::Unsupported(_))
        ));
        let req = request("tapered", buy, 1_000, 1_000, Mode::ExactOut);
        assert!(matches!(
            pool.leg(&req, &chain, &CLOCK),
            Err(Decline::ExactOutShape(_))
        ));
    }
}

/// A curve of a shape, a drain, fees or reserves this module does not price
/// is not opened, nor one that is not at its coin's address.
#[test]
fn a_curve_the_module_does_not_price_is_not_opened() {
    let open = |data: &[u8], at: Address| {
        MODULE
            .open(&Candidate::account(at), &holding(at, data))
            .map(|_| ())
    };
    let put = |at: usize, bytes: &[u8]| {
        written("tapered", 5, 5, |d| {
            d[at..at + bytes.len()].copy_from_slice(bytes)
        })
    };
    let at = key("tapered");
    for (data, unsupported) in [
        (put(CurveState::SHAPE_AT, &[2]), true),
        (put(CurveState::DRAIN_AT, &[0, 0]), true),
        (
            put(CurveState::DRAIN_AT, &(DRAIN_CAP_BPS + 1).to_le_bytes()),
            true,
        ),
        (put(CurveState::RATES_AT, &10_000u16.to_le_bytes()), false),
        (put(CurveState::INITIAL_VIRTUAL_SOL_AT, &[0; 8]), false),
    ] {
        match open(&data, at) {
            Err(Refusal::Unsupported(_)) => assert!(unsupported),
            Err(Refusal::Degenerate(_)) => assert!(!unsupported),
            other => panic!("{other:?}"),
        }
    }
    assert!(open(curve("tapered"), at).is_ok());
    assert!(matches!(
        open(curve("tapered"), key("linear")),
        Err(Refusal::Degenerate(_))
    ));
}

/// The leg names the program's ten accounts, the trader the one signer, and
/// the two token programs of the pair.
#[test]
fn the_leg_is_the_programs_swap() {
    let (chain, pool) = (chain("linear"), opened("linear"));
    for buy in [true, false] {
        let leg = pool
            .leg(&request("linear", buy, 7, 3, Mode::ExactIn), &chain, &CLOCK)
            .unwrap();
        assert_eq!(leg.swap.accounts.len(), 10);
        let signers: Vec<_> = leg.swap.accounts.iter().filter(|a| a.is_signer).collect();
        assert_eq!((signers.len(), signers[0].pubkey), (1, TRADER));
        assert_eq!(
            leg.swap.data[8..],
            [
                &[7, 0, 0, 0, 0, 0, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0][..],
                &[u8::from(buy)]
            ]
            .concat()
        );
        let programs = [TOKEN_PROGRAM, TOKEN_2022_PROGRAM];
        assert_eq!(leg.input_token_program, programs[usize::from(!buy)]);
        assert_eq!(leg.output_token_program, programs[usize::from(buy)]);
    }
}
