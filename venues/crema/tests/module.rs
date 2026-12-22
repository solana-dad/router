//! Module checks on recorded accounts and the program's paid amounts.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, LegReq, Mode, Pool, Query, Refusal,
    Venue, Walk,
};
use dad_venue_crema::program::PROGRAM;
use dad_venue_crema::{Crema, MODULE};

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
        name: "crema-bsol-sol",
        slot: 484425270,
        epoch: 1121,
        unix_timestamp: 1797904711,
        accounts: &[
            (
                Address::from_str_const("2LCn3rW2YbvXMUaVahBuKJVJHARDYyLxJyhmSgq8mLJL"),
                PROGRAM,
                6096964,
                include_bytes!("data/2LCn3rW2YbvXMUaVahBuKJVJHARDYyLxJyhmSgq8mLJL.bin"),
            ),
            (
                Address::from_str_const("2BJ8MqESRTzJLPbboWijfxVYwm7VaB5tbt2Pc9bxduxP"),
                PROGRAM,
                60440640,
                include_bytes!("data/2BJ8MqESRTzJLPbboWijfxVYwm7VaB5tbt2Pc9bxduxP.bin"),
            ),
            (
                Address::from_str_const("4FoN2U6VEBACtemwaN9My9HRQxvHdQUmhxKAcUAHaW8a"),
                PROGRAM,
                60440640,
                include_bytes!("data/4FoN2U6VEBACtemwaN9My9HRQxvHdQUmhxKAcUAHaW8a.bin"),
            ),
            (
                Address::from_str_const("85iFWBx66KkHbZRXAh2g3pvNHnmCKK7PBVNiWeDYoRfu"),
                PROGRAM,
                60440640,
                include_bytes!("data/85iFWBx66KkHbZRXAh2g3pvNHnmCKK7PBVNiWeDYoRfu.bin"),
            ),
            (
                Address::from_str_const("8BzjVJFv7d3qZs4vgAZw9QMw4YTRiu4zsPFLYR7REwTg"),
                PROGRAM,
                60440640,
                include_bytes!("data/8BzjVJFv7d3qZs4vgAZw9QMw4YTRiu4zsPFLYR7REwTg.bin"),
            ),
            (
                Address::from_str_const("8GmPQwQPG6NTGktat4mstKrkUaVtGDaw23jaABNj7J6b"),
                PROGRAM,
                60440640,
                include_bytes!("data/8GmPQwQPG6NTGktat4mstKrkUaVtGDaw23jaABNj7J6b.bin"),
            ),
            (
                Address::from_str_const("8fu4b1cqR4wzRUzwyUGyyW6bPMjfZdQmxf6Kns8A2zAw"),
                PROGRAM,
                60440640,
                include_bytes!("data/8fu4b1cqR4wzRUzwyUGyyW6bPMjfZdQmxf6Kns8A2zAw.bin"),
            ),
            (
                Address::from_str_const("D1fYFbsSEqSpEgauLTXovS9mwsonFTAStFDqRgoBC2a6"),
                PROGRAM,
                6987840,
                include_bytes!("data/D1fYFbsSEqSpEgauLTXovS9mwsonFTAStFDqRgoBC2a6.bin"),
            ),
            (
                Address::from_str_const("RkkzXGQkEXy47eHZUJ6UJbjnf7K79JTJiq1TLEPS1Vu"),
                PROGRAM,
                60440640,
                include_bytes!("data/RkkzXGQkEXy47eHZUJ6UJbjnf7K79JTJiq1TLEPS1Vu.bin"),
            ),
        ],
    },
    Fixture {
        name: "crema-bsol-usdc",
        slot: 484425000,
        epoch: 1121,
        unix_timestamp: 1797904653,
        accounts: &[
            (
                Address::from_str_const("4yg7Q7nRdbeeNfbed8wpXkgY9vqJqhgYYiDdJpZ6rYkG"),
                PROGRAM,
                6096975,
                include_bytes!("data/4yg7Q7nRdbeeNfbed8wpXkgY9vqJqhgYYiDdJpZ6rYkG.bin"),
            ),
            (
                Address::from_str_const("6GmYXtn9givEbX4m7aL26Fca6RdetATKGHrv6KeiWwax"),
                PROGRAM,
                60440640,
                include_bytes!("data/6GmYXtn9givEbX4m7aL26Fca6RdetATKGHrv6KeiWwax.bin"),
            ),
            (
                Address::from_str_const("6c8cYrEPBjXiUMBPszpqDTYeFeSpoNHwmJLTizv4se9k"),
                PROGRAM,
                60440640,
                include_bytes!("data/6c8cYrEPBjXiUMBPszpqDTYeFeSpoNHwmJLTizv4se9k.bin"),
            ),
            (
                Address::from_str_const("6wkoTWrQUnmU2DLkP7cecyr7fesbVobaj5oupd1FNdiQ"),
                PROGRAM,
                60440640,
                include_bytes!("data/6wkoTWrQUnmU2DLkP7cecyr7fesbVobaj5oupd1FNdiQ.bin"),
            ),
            (
                Address::from_str_const("7GGK8hgsCeMskjifXAXgqz1kV7Lsb4xMXUoomA1JgWQM"),
                PROGRAM,
                60440640,
                include_bytes!("data/7GGK8hgsCeMskjifXAXgqz1kV7Lsb4xMXUoomA1JgWQM.bin"),
            ),
            (
                Address::from_str_const("BZUxvF7j4dUxLVwFWauzU9W2AUDWTbJCLXpWEeZMDTpK"),
                PROGRAM,
                60440640,
                include_bytes!("data/BZUxvF7j4dUxLVwFWauzU9W2AUDWTbJCLXpWEeZMDTpK.bin"),
            ),
            (
                Address::from_str_const("CeE19pv463LfLqNTG3kXZoycHGGL5pq8r3JkECoUZN8t"),
                PROGRAM,
                6987840,
                include_bytes!("data/CeE19pv463LfLqNTG3kXZoycHGGL5pq8r3JkECoUZN8t.bin"),
            ),
            (
                Address::from_str_const("EsjiKZCo832eq2o3e4Lja4gg4UsCRZhsmtbabbC26FVU"),
                PROGRAM,
                60440640,
                include_bytes!("data/EsjiKZCo832eq2o3e4Lja4gg4UsCRZhsmtbabbC26FVU.bin"),
            ),
            (
                Address::from_str_const("HaZvBYspJuUeY3U5ETszMeiHcryWnaPuiF7JfrVN3eJ5"),
                PROGRAM,
                60440640,
                include_bytes!("data/HaZvBYspJuUeY3U5ETszMeiHcryWnaPuiF7JfrVN3eJ5.bin"),
            ),
        ],
    },
    Fixture {
        name: "crema-sol-usdc",
        slot: 484424737,
        epoch: 1121,
        unix_timestamp: 1797904596,
        accounts: &[
            (
                Address::from_str_const("DV569UDdnjkYWJDnpJfJZE4HyzYKYyRGowtdPQrFUZpm"),
                PROGRAM,
                6104574,
                include_bytes!("data/DV569UDdnjkYWJDnpJfJZE4HyzYKYyRGowtdPQrFUZpm.bin"),
            ),
            (
                Address::from_str_const("2noodfNtCXZiw1sjYCXDKML4QcAjh6HMW8SgAZ5W4opq"),
                PROGRAM,
                6987840,
                include_bytes!("data/2noodfNtCXZiw1sjYCXDKML4QcAjh6HMW8SgAZ5W4opq.bin"),
            ),
            (
                Address::from_str_const("3LvbJqdTppMb3NRd7Hup2g45S4cCgxUjBvSeMurnZpWJ"),
                PROGRAM,
                60440640,
                include_bytes!("data/3LvbJqdTppMb3NRd7Hup2g45S4cCgxUjBvSeMurnZpWJ.bin"),
            ),
            (
                Address::from_str_const("4KUrL6jAaCx1kgapAo3kkCZKEPwWQWZurUGWBtT2GPD2"),
                PROGRAM,
                60440640,
                include_bytes!("data/4KUrL6jAaCx1kgapAo3kkCZKEPwWQWZurUGWBtT2GPD2.bin"),
            ),
            (
                Address::from_str_const("59UaAmhxJ16i8SaeWRZRTYjc3es1568Giu72y7se7dzM"),
                PROGRAM,
                60440640,
                include_bytes!("data/59UaAmhxJ16i8SaeWRZRTYjc3es1568Giu72y7se7dzM.bin"),
            ),
            (
                Address::from_str_const("5C7JwiU4c5EkF2U9gmBqxKJwuSrGixteA5RWRoQcNXku"),
                PROGRAM,
                60440640,
                include_bytes!("data/5C7JwiU4c5EkF2U9gmBqxKJwuSrGixteA5RWRoQcNXku.bin"),
            ),
            (
                Address::from_str_const("5SroGZpjj5TCi9H5k2UfGpsxMXYos189V7uBkDFW2aQV"),
                PROGRAM,
                60440640,
                include_bytes!("data/5SroGZpjj5TCi9H5k2UfGpsxMXYos189V7uBkDFW2aQV.bin"),
            ),
            (
                Address::from_str_const("6hcX32PtyRsVxdsWZHCn6edt9bsxWHRP3TPkmcfmwJzT"),
                PROGRAM,
                60440640,
                include_bytes!("data/6hcX32PtyRsVxdsWZHCn6edt9bsxWHRP3TPkmcfmwJzT.bin"),
            ),
            (
                Address::from_str_const("7kDjYVixL55tcQXAzkUsDtCqvYEyZkYecJCi2qAR97HH"),
                PROGRAM,
                60440640,
                include_bytes!("data/7kDjYVixL55tcQXAzkUsDtCqvYEyZkYecJCi2qAR97HH.bin"),
            ),
            (
                Address::from_str_const("Do5aHRV3YyU1QiEwc1AqcTq9PJdYMoMwpiL2Qgu3uAN4"),
                PROGRAM,
                60440640,
                include_bytes!("data/Do5aHRV3YyU1QiEwc1AqcTq9PJdYMoMwpiL2Qgu3uAN4.bin"),
            ),
            (
                Address::from_str_const("FCyZER2tMrW3fNgYbEgjMMGD6AHZf1LSqEpVtKBRxYvQ"),
                PROGRAM,
                60440640,
                include_bytes!("data/FCyZER2tMrW3fNgYbEgjMMGD6AHZf1LSqEpVtKBRxYvQ.bin"),
            ),
            (
                Address::from_str_const("GJVeGpgFfykzVkK3YiNt5jiu1xiWHacdiKmTxApApGGG"),
                PROGRAM,
                60440640,
                include_bytes!("data/GJVeGpgFfykzVkK3YiNt5jiu1xiWHacdiKmTxApApGGG.bin"),
            ),
            (
                Address::from_str_const("GiS27Q28iRbiXQDGqwMBzb3J3KxFtDw4EEqUwuJ1shmU"),
                PROGRAM,
                60440640,
                include_bytes!("data/GiS27Q28iRbiXQDGqwMBzb3J3KxFtDw4EEqUwuJ1shmU.bin"),
            ),
        ],
    },
];

#[test]
fn exact_in_matches_the_amounts_the_program_credits() {
    let rows = include_str!("data/swaps.in");
    assert_eq!(rows.lines().count(), 42);
    for fixture in FIXTURES {
        let chain = fixture.chain();
        let pool = Crema::at(fixture.pool(), &chain).unwrap();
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
