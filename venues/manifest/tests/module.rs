//! The recorded SOL/USDC market, quoted and held to the spot rule.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::account::{Account, Accounts, Held};
use dad_venue::{Address, Candidate, Clock, Venue, Walk};
use dad_venue_manifest::program::PROGRAM;
use dad_venue_manifest::MODULE;

struct Chain {
    held: HashMap<Address, Account>,
}

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        self.held
            .get(key)
            .cloned()
            .map(Held::Present)
            .unwrap_or(Held::NotHeld)
    }
}

fn addr(name: &str) -> Address {
    name.parse().unwrap()
}

#[test]
fn the_recorded_market_holds_its_spot() {
    let market = addr("5Kyv6NgCLcU9oesuZe8xfci8q88qVr5eMEaiwGY7ktcx");
    let base = addr("So11111111111111111111111111111111111111112");
    let quote = addr("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
    let mut held = HashMap::new();
    held.insert(
        market,
        Account {
            data: Arc::from(include_bytes!("data/market.bin").as_slice()),
            owner: PROGRAM,
            lamports: 1,
        },
    );
    for mint in [base, quote] {
        // A mint the token program owns. The bytes are not read: only the owner.
        held.insert(
            mint,
            Account {
                data: Arc::from([0u8; 82].as_slice()),
                owner: TOKEN_PROGRAM,
                lamports: 1,
            },
        );
    }
    let chain = Chain { held };
    let pool = MODULE
        .open(&Candidate::account(market), &chain)
        .unwrap_or_else(|why| panic!("{why}"));
    let clock = Clock {
        slot: 478_808_628,
        unix_timestamp: 1_796_693_809,
        epoch: 1108,
    };
    dad_venue::check::spot(
        &*pool,
        &base,
        &[1, 1_000_000, 1_000_000_000],
        Walk::WIDEST,
        &chain,
        &clock,
    )
    .unwrap();
    dad_venue::check::spot(
        &*pool,
        &quote,
        &[1, 59_204, 10_000_000],
        Walk::WIDEST,
        &chain,
        &clock,
    )
    .unwrap();
}
