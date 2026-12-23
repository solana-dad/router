//! Module checks on recorded accounts and the program's paid amounts.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, Kept, LegReq, Mode, Pool, Query,
    Refusal, Venue, Walk,
};
use dad_venue_aldrin::{AldrinPool, MODULE, PROGRAM};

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
        name: "aldrin-msol-usdt",
        slot: 484426411,
        epoch: 1121,
        unix_timestamp: 1797904957,
        accounts: &[
            (
                Address::from_str_const("FC4sYMpsMvdsq8hHMEtmWA8xN25W71t2c7RycU5juX35"),
                PROGRAM,
                3960240,
                include_bytes!("data/FC4sYMpsMvdsq8hHMEtmWA8xN25W71t2c7RycU5juX35.bin"),
            ),
            (
                Address::from_str_const("4aiKnDHFmNnLsopVsDyRBh8sbVohZYgdGzh3P9orpqNB"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/4aiKnDHFmNnLsopVsDyRBh8sbVohZYgdGzh3P9orpqNB.bin"),
            ),
            (
                Address::from_str_const("77qHkg6TEe4FuZAr35bthTEadmT4ueWe1xomFFZkwiGQ"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/77qHkg6TEe4FuZAr35bthTEadmT4ueWe1xomFFZkwiGQ.bin"),
            ),
            (
                Address::from_str_const("HFHGsYQyni5gFMGudaHWpRzN5CejNpHr42PfQ4D6aGZM"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/HFHGsYQyni5gFMGudaHWpRzN5CejNpHr42PfQ4D6aGZM.bin"),
            ),
        ],
    },
    Fixture {
        name: "aldrin-rin-sol",
        slot: 484426584,
        epoch: 1121,
        unix_timestamp: 1797904994,
        accounts: &[
            (
                Address::from_str_const("7nrkzur3LUxgfxr3TBj9GpUsiABCwMgzwtNhHKG4hPYz"),
                PROGRAM,
                3960240,
                include_bytes!("data/7nrkzur3LUxgfxr3TBj9GpUsiABCwMgzwtNhHKG4hPYz.bin"),
            ),
            (
                Address::from_str_const("3LX2NHkUux6gGjiQXY2nMCnLTr9QuCjguqh7KTwaupV5"),
                TOKEN_PROGRAM,
                12216462433,
                include_bytes!("data/3LX2NHkUux6gGjiQXY2nMCnLTr9QuCjguqh7KTwaupV5.bin"),
            ),
            (
                Address::from_str_const("3reyueV93V8CxXakMk4FF96uqBibDS9Di7zWgjxhkqt7"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/3reyueV93V8CxXakMk4FF96uqBibDS9Di7zWgjxhkqt7.bin"),
            ),
            (
                Address::from_str_const("HFNv9CeUtKFKm7gPoX1QG1NnrPnDhA5W6xqHGxmV6kxX"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/HFNv9CeUtKFKm7gPoX1QG1NnrPnDhA5W6xqHGxmV6kxX.bin"),
            ),
        ],
    },
    Fixture {
        name: "aldrin-sol-usdc",
        slot: 484426249,
        epoch: 1121,
        unix_timestamp: 1797904922,
        accounts: &[
            (
                Address::from_str_const("4GUniSDrCAZR3sKtLa1AWC8oyYubZeKJQ8KraQmy3Wt5"),
                PROGRAM,
                3960240,
                include_bytes!("data/4GUniSDrCAZR3sKtLa1AWC8oyYubZeKJQ8KraQmy3Wt5.bin"),
            ),
            (
                Address::from_str_const("2M1JTZsc71V6FhRNjCDSttcs17HewC4KNNNkkc81L3gB"),
                TOKEN_PROGRAM,
                2039285,
                include_bytes!("data/2M1JTZsc71V6FhRNjCDSttcs17HewC4KNNNkkc81L3gB.bin"),
            ),
            (
                Address::from_str_const("3sbMDzGtyHAzJqzxE7DPdLMhrsxQASYoKLkHMYJPuWkp"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/3sbMDzGtyHAzJqzxE7DPdLMhrsxQASYoKLkHMYJPuWkp.bin"),
            ),
            (
                Address::from_str_const("CLt1DtCioiByTizqLhxLAXweXr2g9D4ZEAStibACBg4L"),
                TOKEN_PROGRAM,
                81764964523,
                include_bytes!("data/CLt1DtCioiByTizqLhxLAXweXr2g9D4ZEAStibACBg4L.bin"),
            ),
        ],
    },
];

#[test]
fn exact_in_matches_the_amounts_the_program_credits() {
    let rows = include_str!("data/swaps.in");
    assert_eq!(rows.lines().count(), 42);
    let mut left = 0;
    for fixture in FIXTURES {
        let chain = fixture.chain();
        let pool = AldrinPool::of(fixture.pool(), &chain).unwrap();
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
            let got = pool.quote(&query);
            match fields[3] {
                "no_depth" => assert_eq!(got, Err(Refusal::NoDepth), "{row}"),
                pays => assert_eq!(got.unwrap().amount.to_string(), pays, "{row}"),
            }
            // A swap that leaves some of its input was said to.
            if pool.priced(&query).is_ok_and(|p| p.takes < query.amount) {
                assert_eq!(pool.keeps_input(&query), Kept::Dust, "{row}");
                left += 1;
            }
        }
    }
    assert_eq!(left, 22, "swaps that left some of their input");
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
