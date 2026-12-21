//! Module checks on recorded accounts and the program's paid amounts.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, LegReq, Mode, Pool, Query, Refusal,
    Venue, Walk,
};
use dad_venue_bonkswap::{BonkswapPool, MODULE, PROGRAM};

struct Chain(BTreeMap<Address, Account>);

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        self.0
            .get(key)
            .map_or(Held::NotHeld, |a| Held::Present(a.clone()))
    }
}

type Recorded = (Address, Address, u64, &'static [u8]);

struct Fixture {
    name: &'static str,
    slot: u64,
    epoch: u64,
    unix_timestamp: i64,
    accounts: &'static [Recorded],
}

impl Fixture {
    fn chain(&self) -> Chain {
        Chain(
            self.accounts
                .iter()
                .map(|(key, owner, lamports, data)| {
                    (
                        *key,
                        Account {
                            owner: *owner,
                            lamports: *lamports,
                            data: Arc::from(*data),
                        },
                    )
                })
                .collect(),
        )
    }

    fn pool(&self) -> Address {
        self.accounts[0].0
    }

    fn clock(&self) -> Clock {
        Clock {
            slot: self.slot,
            epoch: self.epoch,
            unix_timestamp: self.unix_timestamp,
        }
    }
}

const FIXTURES: &[Fixture] = &[
    Fixture {
        name: "bonkswap-bonk-sol",
        slot: 484154651,
        epoch: 1120,
        unix_timestamp: 1797846124,
        accounts: &[(
            Address::from_str_const("GBmzQL7BTKwSV9Qg7h5iXQad1q61xwMSzMpdbBkCyo2p"),
            PROGRAM,
            3793200,
            include_bytes!("data/GBmzQL7BTKwSV9Qg7h5iXQad1q61xwMSzMpdbBkCyo2p.bin"),
        )],
    },
    Fixture {
        name: "bonkswap-bonk-usdc",
        slot: 484154486,
        epoch: 1120,
        unix_timestamp: 1797846088,
        accounts: &[(
            Address::from_str_const("5MMaArf3NgUjaDqYZiwYP2wbXLd8myKmmYzBzzqdfYSb"),
            PROGRAM,
            3793200,
            include_bytes!("data/5MMaArf3NgUjaDqYZiwYP2wbXLd8myKmmYzBzzqdfYSb.bin"),
        )],
    },
    Fixture {
        name: "bonkswap-dust",
        slot: 484154986,
        epoch: 1120,
        unix_timestamp: 1797846198,
        accounts: &[(
            Address::from_str_const("13F1PzRarrhNW7JYRdmSDT8Anh8hmHqE8ApGigpPWc53"),
            PROGRAM,
            3793200,
            include_bytes!("data/13F1PzRarrhNW7JYRdmSDT8Anh8hmHqE8ApGigpPWc53.bin"),
        )],
    },
    Fixture {
        name: "bonkswap-usdc-usdt",
        slot: 484154818,
        epoch: 1120,
        unix_timestamp: 1797846161,
        accounts: &[(
            Address::from_str_const("77x2WCWqiGizvax9b4Wp4duBWo1jHcnA9oLxSeBF8Ycd"),
            PROGRAM,
            3793200,
            include_bytes!("data/77x2WCWqiGizvax9b4Wp4duBWo1jHcnA9oLxSeBF8Ycd.bin"),
        )],
    },
];

#[test]
fn exact_in_matches_the_amounts_the_program_debits_and_credits() {
    let rows = include_str!("data/swaps.in");
    assert_eq!(rows.lines().count(), 56);
    for fixture in FIXTURES {
        let chain = fixture.chain();
        let pool = BonkswapPool::of(MODULE, fixture.pool(), &chain).unwrap();
        let pair = pool.pair();
        let clock = fixture.clock();
        for row in rows.lines() {
            let fields: Vec<_> = row.split_ascii_whitespace().collect();
            if fields[0] != fixture.name {
                continue;
            }
            let input = if fields[1] == "true" {
                pair.base.mint
            } else {
                pair.quote.mint
            };
            let query = Query {
                accounts: &chain,
                clock: &clock,
                input,
                amount: fields[2].parse().unwrap(),
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            };
            let got = pool.priced(&query);
            if fields[3] == "no_depth" {
                assert_eq!(got, Err(Refusal::NoDepth), "{row}");
            } else {
                let got = got.unwrap();
                assert_eq!(got.pays, fields[3].parse::<u64>().unwrap(), "{row}");
                assert_eq!(got.fee, fields[4].parse::<u64>().unwrap(), "{row}");
            }
        }
    }
}

#[test]
fn holds_the_module_contract() {
    MODULE.row().of(MODULE.info()).unwrap();
    for fixture in FIXTURES {
        let chain = fixture.chain();
        let clock = fixture.clock();
        let pool = MODULE
            .open(&Candidate::account(fixture.pool()), &chain)
            .unwrap();
        check::bytes(&MODULE, &*pool, &chain, &clock).unwrap();
        let pair = pool.pair();
        let amounts = [1, 1_000, 10_000, 1_000_000, 100_000_000];
        check::worked_out(&*pool, &amounts, &chain, &clock).unwrap();
        for (input, output) in [
            (pair.base.mint, pair.quote.mint),
            (pair.quote.mint, pair.base.mint),
        ] {
            check::spot(&*pool, &input, &amounts, Walk::WIDEST, &chain, &clock).unwrap();
            for amount in amounts {
                let q = Query {
                    accounts: &chain,
                    clock: &clock,
                    input,
                    amount,
                    mode: Mode::ExactIn,
                    walk: Walk::WIDEST,
                };
                if let Ok(quote) = pool.quote(&q) {
                    let trader = Address::new_from_array([50; 32]);
                    let recipient = Address::new_from_array([51; 32]);
                    let req = LegReq {
                        trader,
                        recipient: trader,
                        payer: trader,
                        input,
                        output,
                        amount_in: amount,
                        amount_out: quote.amount,
                        slippage_bps: 0,
                        mode: Mode::ExactIn,
                        walk_steps: None,
                        walk: Walk::WIDEST,
                    };
                    check::descriptor(&MODULE, &*pool, &req, &recipient, &chain, &clock).unwrap();
                }
            }
        }
    }
}
