//! The recorded SOL/USDC market, held to the program's own payment.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, Mode, Query, Venue, Walk,
};
use dad_venue_archer::program::{instruction, LAST_RESTART, PROGRAM};
use dad_venue_archer::MODULE;

const MARKET: &str = "u8tnfCb1JSSghuNFquQ2beStYgAN1kmd1f1Lhxbaec4";
const WSOL: &str = "So11111111111111111111111111111111111111112";
const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";

fn address(text: &str) -> Address {
    text.parse().unwrap()
}

#[derive(Clone)]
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

fn recorded() -> (Address, Chain, Clock) {
    let mut held = HashMap::new();
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    for name in std::fs::read_dir(&dir).unwrap() {
        let name = name.unwrap().path();
        let text = name.file_stem().unwrap().to_str().unwrap();
        let key = address(text);
        let owner = if text == MARKET || text.starts_with("3ayG") || text.starts_with("C25D") {
            PROGRAM
        } else {
            TOKEN_PROGRAM
        };
        held.insert(
            key,
            Account {
                data: Arc::from(std::fs::read(&name).unwrap()),
                owner,
                lamports: 1,
            },
        );
    }
    held.insert(
        LAST_RESTART,
        Account {
            data: Arc::from(246_464_040u64.to_le_bytes().to_vec()),
            owner: LAST_RESTART,
            lamports: 1,
        },
    );
    (
        address(MARKET),
        Chain { held },
        Clock {
            slot: 478_786_216,
            unix_timestamp: 1_796_689_018,
            epoch: 0,
        },
    )
}

#[test]
fn a_sell_of_one_sol_and_a_buy_of_ten_usdc_pay_the_book() {
    let (market, chain, clock) = recorded();
    let pool = MODULE.open(&Candidate::account(market), &chain).unwrap();
    let wsol = address(WSOL);
    let usdc = address(USDC);
    let ask = |input: Address, amount: u64| Query {
        accounts: &chain,
        clock: &clock,
        input,
        amount,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    };
    let sold = pool.quote(&ask(wsol, 1_000_000_000)).unwrap();
    assert_eq!(sold.amount, 59_176_280, "1 SOL");
    let bought = pool.quote(&ask(usdc, 10_000_000)).unwrap();
    assert_eq!(bought.amount, 168_000_000, "10 USDC");
    assert_eq!(instruction::SWAP, [15]);
}

#[test]
fn the_spot_answer_holds() {
    let (market, chain, clock) = recorded();
    let pool = MODULE.open(&Candidate::account(market), &chain).unwrap();
    check::spot(
        &*pool,
        &address(WSOL),
        &[1, 1_000_000, 1_000_000_000],
        Walk::WIDEST,
        &chain,
        &clock,
    )
    .unwrap();
    check::spot(
        &*pool,
        &address(USDC),
        &[1, 59_216, 10_000_000],
        Walk::WIDEST,
        &chain,
        &clock,
    )
    .unwrap();
}
