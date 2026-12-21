//! **The Deriverse module against Deriverse's program**, on the SOL/USDC
//! instrument recorded at slot 484,311,960.
//!
//! A sell of 1 SOL and a buy of 10 USDC pay what the module quoted, to the
//! atom, and the same swap asked for one atom more is refused by the program.

use std::sync::Arc;

use dad_conformance::proof::{holds, one_atom_short, quote, recorded, request, swap};
use dad_conformance::Bench;
use dad_venue::{Address, Candidate, Mode, Pool, Venue, Walk};
use dad_venue_deriverse::MODULE;

/// The program refuses a minimum above what it pays with this code.
const SLIPPAGE: u32 = 320;

const MARKET: &str = "8Wk2L1yDovBJifCN1o86X7g7pDcqLau39m6tEsJ9Sheh";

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
    let mut cases = recorded("deriverse-");
    assert_eq!(cases.len(), 1);
    let (_name, case, fresh) = cases.pop().unwrap();
    let pool = open(&fresh);
    let pair = pool.pair();
    for (input, amount, out) in [
        (pair.base.mint, 1_000_000_000u64, 57_251_419u64),
        (pair.quote.mint, 10_000_000, 174_613_475),
    ] {
        let what = format!("{amount} of {input}");
        let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        assert_eq!(quoted.amount, out, "{what}");
        let mut bench = fresh.clone();
        let mut req = request(&bench, &*pool, &input, amount, quoted.amount, Mode::ExactIn);
        req.walk_steps = quoted.walk_steps;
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
            "{what}: burnt {burnt}"
        );
        assert!(
            u64::from(ran.leg.compute_units) <= burnt.saturating_mul(3),
            "{what}: declared {} is more than three times the {burnt} burnt",
            ran.leg.compute_units
        );
        one_atom_short(&fresh, &*pool, &req, SLIPPAGE)
            .unwrap_or_else(|why| panic!("{what}: an atom more: {why}"));
    }
    // The ends of the ladder the other proofs swap: the smallest and the
    // largest amount each way that the module prices, paid to the atom.
    for input in [pair.base.mint, pair.quote.mint] {
        let mut priced = Vec::new();
        for amount in [
            1_000u64,
            1_000_000,
            10_000_000,
            1_000_000_000,
            50_000_000_000,
            500_000_000_000,
        ] {
            match quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST) {
                Ok(quoted) if quoted.amount > 0 => {
                    priced.push((amount, quoted.amount, quoted.walk_steps))
                }
                Ok(_) => println!("{amount} of {input}: quoted 0"),
                Err(why) => println!("{amount} of {input}: {why}"),
            }
        }
        let mut ends = Vec::new();
        if let Some(first) = priced.first() {
            ends.push(*first);
        }
        if let Some(last) = priced.last() {
            ends.push(*last);
        }
        ends.dedup();
        for (amount, out, steps) in ends {
            let what = format!("ladder {amount} of {input}");
            let mut bench = fresh.clone();
            let mut req = request(&bench, &*pool, &input, amount, out, Mode::ExactIn);
            req.walk_steps = steps;
            let ran = swap(&mut bench, &*pool, &req)
                .unwrap_or_else(|decline| panic!("{what}: {decline}"))
                .ran()
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            let received = ran.outcome.token_delta(&ran.leg.destination);
            let burnt = ran.leg_units();
            println!("{what}: quoted {out}, paid {received}, burnt {burnt}");
            assert_eq!(received, i128::from(out), "{what}");
            holds(&bench, &case, &*pool, &req, &ran, (amount, out))
                .unwrap_or_else(|why| panic!("{what}: {why}"));
            assert!(
                burnt <= u64::from(ran.leg.compute_units),
                "{what}: burnt {burnt}"
            );
            assert!(
                u64::from(ran.leg.compute_units) <= burnt.saturating_mul(3),
                "{what}: declared {} is more than three times the {burnt} burnt",
                ran.leg.compute_units
            );
            one_atom_short(&fresh, &*pool, &req, SLIPPAGE)
                .unwrap_or_else(|why| panic!("{what}: an atom more: {why}"));
        }
    }
}
