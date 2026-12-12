//! **The Manifest module against Manifest's program**, on the SOL/USDC
//! market recorded at slot 478,808,628, and a market of a Token-2022 coin
//! and SOL recorded at slot 479,453,406.
//!
//! A sell of 1 SOL and a buy of 10 USDC pay what the module quoted, to the
//! atom, and the same swap asked for one atom more is refused by the program.
//! On the Token-2022 market the swap names the coin's mint, as the program
//! requires (without it, `IncorrectAccount`), and each way pays its quote.
//! An amount past what a book holds is not quoted: the program would take
//! only what it matched, and a leg spends its input to the atom.

use std::sync::Arc;

use dad_conformance::proof::{holds, one_atom_short, quote, recorded, request, swap};
use dad_conformance::Bench;
use dad_venue::{Address, Candidate, Mode, Pool, Venue, Walk};
use dad_venue_manifest::MODULE;

/// The program refuses a minimum it cannot pay (`custom 8`).
const SLIPPAGE: u32 = 8;

const MARKET: &str = "5Kyv6NgCLcU9oesuZe8xfci8q88qVr5eMEaiwGY7ktcx";

fn market() -> Address {
    MARKET.parse().unwrap()
}

fn open(bench: &Bench) -> Arc<dyn Pool> {
    MODULE
        .open(&Candidate::account(market()), &bench.chain())
        .unwrap_or_else(|why| panic!("open: {why}"))
}

#[test]
fn a_swap_pays_what_the_module_quoted_to_the_atom() {
    let (_name, case, fresh) = recorded("manifest-sol-usdc")
        .into_iter()
        .find(|(name, _, _)| name == "manifest-sol-usdc")
        .expect("the SOL/USDC case");
    let pool = open(&fresh);
    let pair = pool.pair();
    for (input, amount, out) in [
        (pair.base.mint, 1_000_000_000u64, 59_135_334u64),
        (pair.base.mint, 3_000_000_000, 177_400_507),
        (pair.quote.mint, 10_000_000, 168_905_194),
    ] {
        let what = format!("{amount} of {input}");
        let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        assert_eq!(quoted.amount, out, "{what}");
        let mut bench = fresh.clone();
        let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
        one_atom_short(&bench, &*pool, &req, SLIPPAGE)
            .unwrap_or_else(|why| panic!("{what}: an atom more: {why}"));
        let ran = swap(&mut bench, &*pool, &req)
            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
            .ran()
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        let received = ran.outcome.token_delta(&ran.leg.destination);
        assert_eq!(received, i128::from(quoted.amount), "{what}");
        let burnt = ran.leg_units();
        println!(
            "{what}: paid {}, burnt {burnt}, declared {}",
            quoted.amount, ran.leg.compute_units
        );
        assert!(
            burnt <= u64::from(ran.leg.compute_units),
            "{what}: burnt {burnt}, declared {}",
            ran.leg.compute_units
        );
        assert!(
            u64::from(ran.leg.compute_units) <= burnt.saturating_mul(3),
            "{what}: declared {} is more than three times the {burnt} burnt",
            ran.leg.compute_units
        );
        let _ = one_atom_short;
    }
}

/// The Token-2022 coin's market.
const T22_MARKET: &str = "5Ueegzqoz5B9ZpcQUy49ZoGWfgtna3Erh4op98XsgD4o";

/// The program's `IncorrectAccount`: a Token-2022 mint it is not given.
const INCORRECT_ACCOUNT: u32 = 17;

/// **A market of a Token-2022 coin** pays its quote each way, the swap
/// naming the coin's mint; the same swap without the mint is refused by
/// the program (`IncorrectAccount`, 17, as mainnet answers).
#[test]
fn a_market_of_a_token_2022_coin_pays_its_quote_each_way() {
    let (name, case, fresh) = recorded("manifest-t22-sol")
        .into_iter()
        .next()
        .expect("the Token-2022 case");
    let key: Address = T22_MARKET.parse().unwrap();
    let pool = MODULE
        .open(&Candidate::account(key), &fresh.chain())
        .unwrap_or_else(|why| panic!("{name}: {why}"));
    let pair = pool.pair();
    let coin = pair.base.mint;
    assert_eq!(
        pair.base.token_program,
        dad_token::address::TOKEN_2022_PROGRAM
    );
    let mut ran_each = 0;
    for input in [pair.quote.mint, pair.base.mint] {
        // The first amount of a ladder the book takes whole.
        let Some((amount, quoted)) =
            [1_000_000u64, 100_000, 10_000, 1_000]
                .into_iter()
                .find_map(|amount| {
                    quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
                        .ok()
                        .map(|q| (amount, q))
                })
        else {
            continue;
        };
        let what = format!("{name}: {amount} of {input}");
        let mut bench = fresh.clone();
        let req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
        // Without the mint, the program refuses.
        {
            let mut bare = bench.clone();
            let side = pair.side(&input).unwrap();
            let trader = bare.trader;
            bare.fund(&trader, &side.mint, &side.token_program, amount)
                .unwrap_or_else(|why| panic!("{what}: funding: {why}"));
            let first = pool
                .leg(&req, &bare.chain(), &bare.clock())
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            bare.create_token_accounts(&first)
                .unwrap_or_else(|why| panic!("{what}: creating: {why}"));
            let leg = pool
                .leg(&req, &bare.chain(), &bare.clock())
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert!(leg.swap.accounts.iter().any(|m| m.pubkey == coin), "{what}");
            let mut ix = leg.swap.clone();
            ix.accounts.retain(|m| m.pubkey != coin);
            let why = bare
                .send(&[ix])
                .err()
                .unwrap_or_else(|| panic!("{what}: the program swapped without the mint"));
            assert!(
                dad_conformance::proof::is_the_venues(
                    &why,
                    &MODULE.info().program,
                    INCORRECT_ACCOUNT
                ),
                "{what}: {why}"
            );
        }
        one_atom_short(&bench, &*pool, &req, SLIPPAGE)
            .unwrap_or_else(|why| panic!("{what}: an atom more: {why}"));
        let ran = swap(&mut bench, &*pool, &req)
            .unwrap_or_else(|decline| panic!("{what}: {decline}"))
            .ran()
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        holds(&bench, &case, &*pool, &req, &ran, (amount, quoted.amount))
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        assert_eq!(
            ran.outcome.token_delta(&ran.leg.destination),
            i128::from(quoted.amount),
            "{what}"
        );
        println!("{what}: paid {}, burnt {}", quoted.amount, ran.leg_units());
        ran_each += 1;
    }
    assert!(ran_each >= 1, "{name}: no way of the market was quoted");
    // Past the book, either way: not quoted.
    for input in [pair.quote.mint, pair.base.mint] {
        assert_eq!(
            quote(&fresh, &*pool, &input, 1 << 50, Mode::ExactIn, Walk::WIDEST).map(|q| q.amount),
            Err(dad_venue::Refusal::NoDepth),
        );
    }
}
