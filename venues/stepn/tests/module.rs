//! Module checks on recorded accounts and the program's paid amounts.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, LegReq, Mode, Pool, Query, Refusal,
    Venue, Walk,
};
use dad_venue_stepn::{SwapPool, MODULE, PROGRAM};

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
        name: "stepn-gmt-usdc",
        slot: 484147723,
        epoch: 1120,
        unix_timestamp: 1797844626,
        accounts: &[
            (
                Address::from_str_const("AkpQwi28Q5XgDCrmT6GtRCnhjSdx5hiU1DjSzKXGKUUf"),
                PROGRAM,
                3145920,
                include_bytes!("data/AkpQwi28Q5XgDCrmT6GtRCnhjSdx5hiU1DjSzKXGKUUf.bin"),
            ),
            (
                Address::from_str_const("HxxC4ugMgGLc5MAtsYfYZsFyP3EqiPzNNNNaxbkKsk6y"),
                TOKEN_PROGRAM,
                2039286,
                include_bytes!("data/HxxC4ugMgGLc5MAtsYfYZsFyP3EqiPzNNNNaxbkKsk6y.bin"),
            ),
            (
                Address::from_str_const("7n6tCH5pGJS8xVdWs3wjZZprHTrmDT2y5vnhCXY3irig"),
                TOKEN_PROGRAM,
                2039283,
                include_bytes!("data/7n6tCH5pGJS8xVdWs3wjZZprHTrmDT2y5vnhCXY3irig.bin"),
            ),
            (
                Address::from_str_const("3eJArkszriMQNWMaTLUGNi2CxXNkbtc79AEDhsYm1n3U"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/3eJArkszriMQNWMaTLUGNi2CxXNkbtc79AEDhsYm1n3U.bin"),
            ),
        ],
    },
    Fixture {
        name: "stepn-gst-usdc",
        slot: 484147841,
        epoch: 1120,
        unix_timestamp: 1797844652,
        accounts: &[
            (
                Address::from_str_const("HQ1XxvXdEk3adEFgvbZgghhp8Aizor6W7m4VoRDx2f9i"),
                PROGRAM,
                3145920,
                include_bytes!("data/HQ1XxvXdEk3adEFgvbZgghhp8Aizor6W7m4VoRDx2f9i.bin"),
            ),
            (
                Address::from_str_const("FQ5i7oCTe1n3WALyWNiT72eP33NrMEC9LgvCoYcBPhoh"),
                TOKEN_PROGRAM,
                2039783,
                include_bytes!("data/FQ5i7oCTe1n3WALyWNiT72eP33NrMEC9LgvCoYcBPhoh.bin"),
            ),
            (
                Address::from_str_const("6nwK7nXb5q1EUmAD2fKF5XjBZnkeZYm4xfF1GEraB1XH"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/6nwK7nXb5q1EUmAD2fKF5XjBZnkeZYm4xfF1GEraB1XH.bin"),
            ),
            (
                Address::from_str_const("88o6mPgy4jw9Egkyd1kNABW6WCiXXb4DpefM5uCDNQGK"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/88o6mPgy4jw9Egkyd1kNABW6WCiXXb4DpefM5uCDNQGK.bin"),
            ),
        ],
    },
    Fixture {
        name: "stepn-sol-usdc",
        slot: 484147597,
        epoch: 1120,
        unix_timestamp: 1797844600,
        accounts: &[
            (
                Address::from_str_const("5GGvkcqQ1554ibdc18JXiPqR8aJz6WV3JSNShoj32ufT"),
                PROGRAM,
                3145920,
                include_bytes!("data/5GGvkcqQ1554ibdc18JXiPqR8aJz6WV3JSNShoj32ufT.bin"),
            ),
            (
                Address::from_str_const("GVfKYBNMdaER21wwuqa4CSQV8ajVpuPbNZVV3wcuKWhE"),
                TOKEN_PROGRAM,
                23068858025879,
                include_bytes!("data/GVfKYBNMdaER21wwuqa4CSQV8ajVpuPbNZVV3wcuKWhE.bin"),
            ),
            (
                Address::from_str_const("ARryk4nSoS6bu7nyv6BgQah8oU23svFm7Rek7kR4fy3X"),
                TOKEN_PROGRAM,
                2039284,
                include_bytes!("data/ARryk4nSoS6bu7nyv6BgQah8oU23svFm7Rek7kR4fy3X.bin"),
            ),
            (
                Address::from_str_const("DajMqwbJXA7JbqgU97zycA1zReQhmTqf1YjNNQjo6gCQ"),
                TOKEN_PROGRAM,
                1471600,
                include_bytes!("data/DajMqwbJXA7JbqgU97zycA1zReQhmTqf1YjNNQjo6gCQ.bin"),
            ),
        ],
    },
    Fixture {
        name: "stepn-thin",
        slot: 484147963,
        epoch: 1120,
        unix_timestamp: 1797844678,
        accounts: &[
            (
                Address::from_str_const("BbNXgbZhuERNM6t4kPX7pTXkLbRZUhEDbXemFK3B7wXB"),
                PROGRAM,
                3145920,
                include_bytes!("data/BbNXgbZhuERNM6t4kPX7pTXkLbRZUhEDbXemFK3B7wXB.bin"),
            ),
            (
                Address::from_str_const("HwoPuG9ZqNii8KwrbnwC2kquFvgCxhmkwjhLy1grBmRt"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/HwoPuG9ZqNii8KwrbnwC2kquFvgCxhmkwjhLy1grBmRt.bin"),
            ),
            (
                Address::from_str_const("AJUZ61TZzMQ5PwQ8auC2tj9fhztX3Yje9LdsunMJJkHG"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/AJUZ61TZzMQ5PwQ8auC2tj9fhztX3Yje9LdsunMJJkHG.bin"),
            ),
            (
                Address::from_str_const("A9oqGYfZGvnCNak94vJbSNnb8kHDoqVkfxQWf8oUTZCm"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/A9oqGYfZGvnCNak94vJbSNnb8kHDoqVkfxQWf8oUTZCm.bin"),
            ),
        ],
    },
];

#[test]
fn exact_in_matches_the_amounts_the_program_debits_and_credits() {
    let rows = include_str!("data/swaps.in");
    assert_eq!(rows.lines().count(), 56);
    for fixture in FIXTURES {
        let chain = fixture.chain();
        let pool = SwapPool::at(MODULE, fixture.pool(), &chain).unwrap();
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
                let fees = got.trade_fee + got.owner_fee;
                assert_eq!(fees, fields[4].parse::<u64>().unwrap(), "{row}");
                assert_eq!(got.takes, fields[5].parse::<u64>().unwrap(), "{row}");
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
