//! **The Archer module against Archer's program**, on the SOL/USDC market
//! recorded at slot 478,786,216.
//!
//! A sell of 1 SOL and a buy of 10 USDC pay what the module quoted, to the
//! atom, and the same swap asked for one atom more is refused by the
//! program.

use std::sync::Arc;

use dad_conformance::proof::{holds, one_atom_short, quote, recorded, request, swap};
use dad_conformance::Bench;
use dad_venue::{Address, Candidate, Mode, Pool, Venue, Walk};
use dad_venue_archer::program::PROGRAM;
use dad_venue_archer::MODULE;

const MARKET: &str = "u8tnfCb1JSSghuNFquQ2beStYgAN1kmd1f1Lhxbaec4";
/// `SlippageToleranceExceeded`.
const SLIPPAGE: u32 = 703;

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
    let mut cases = recorded("archer-");
    assert_eq!(cases.len(), 1);
    let (_name, case, fresh) = cases.pop().unwrap();
    let pool = open(&fresh);
    let pair = pool.pair();
    for (input, amount, out) in [
        (pair.base.mint, 1_000_000_000u64, 59_176_280u64),
        (pair.quote.mint, 10_000_000, 168_000_000),
    ] {
        let what = format!("{amount} of {input}");
        let quoted = quote(&fresh, &*pool, &input, amount, Mode::ExactIn, Walk::WIDEST)
            .unwrap_or_else(|why| panic!("{what}: {why}"));
        assert_eq!(quoted.amount, out, "{what}");
        assert_eq!(quoted.fee_mint, pair.quote.mint, "{what}");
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
        println!("{what}: paid {out}, burnt {burnt}");
        let _ = PROGRAM;
    }
}
