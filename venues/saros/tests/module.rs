//! Module checks on recorded accounts and the program's paid amounts.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, LegReq, Mode, Pool, Query, Refusal,
    Venue, Walk,
};
use dad_venue_saros::{SwapPool, MODULE, PROGRAM};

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
        name: "saros-both-fees",
        slot: 483958110,
        epoch: 1120,
        unix_timestamp: 1797803603,
        accounts: &[
            (
                Address::from_str_const("7EFmig3Jb9j1kJ7ppaUs5iY8P5pBnRdQXUR4q9vSCY37"),
                PROGRAM,
                3145920,
                include_bytes!("data/7EFmig3Jb9j1kJ7ppaUs5iY8P5pBnRdQXUR4q9vSCY37.bin"),
            ),
            (
                Address::from_str_const("92Rj7gDnupwVjaamHXCoaHTNo6EzKgxpbAx1kqFiYYvB"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/92Rj7gDnupwVjaamHXCoaHTNo6EzKgxpbAx1kqFiYYvB.bin"),
            ),
            (
                Address::from_str_const("Fweht1K4X5D9nir4tr8yqec5iYCfuav9YArrtKSVs9v6"),
                TOKEN_PROGRAM,
                2039282,
                include_bytes!("data/Fweht1K4X5D9nir4tr8yqec5iYCfuav9YArrtKSVs9v6.bin"),
            ),
            (
                Address::from_str_const("F9vNaTS6uDR6Xz11VEL8xMrgZPVWjnMbDcwTYWfC1Wsj"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/F9vNaTS6uDR6Xz11VEL8xMrgZPVWjnMbDcwTYWfC1Wsj.bin"),
            ),
        ],
    },
    Fixture {
        name: "saros-constant-price",
        slot: 483958400,
        epoch: 1120,
        unix_timestamp: 1797803666,
        accounts: &[
            (
                Address::from_str_const("ECzA2NLV69hNZijMJwKCbcrDMnXfoMYeSu5JVswT9ypC"),
                PROGRAM,
                3145920,
                include_bytes!("data/ECzA2NLV69hNZijMJwKCbcrDMnXfoMYeSu5JVswT9ypC.bin"),
            ),
            (
                Address::from_str_const("Gb5LeoTY2QWqpvfHPP8qdcJ631hqDLDnLz2hdoQh89Kc"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/Gb5LeoTY2QWqpvfHPP8qdcJ631hqDLDnLz2hdoQh89Kc.bin"),
            ),
            (
                Address::from_str_const("6wrkHUKLqoUDFtA5zYAgCUf94PhtZZdKBLHeByUqVts6"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/6wrkHUKLqoUDFtA5zYAgCUf94PhtZZdKBLHeByUqVts6.bin"),
            ),
            (
                Address::from_str_const("7tDP73QM8g1kE3D72km14E19m9nQDEAL29bYczmEKxCD"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/7tDP73QM8g1kE3D72km14E19m9nQDEAL29bYczmEKxCD.bin"),
            ),
        ],
    },
    Fixture {
        name: "saros-sol-usdc",
        slot: 483958008,
        epoch: 1120,
        unix_timestamp: 1797803582,
        accounts: &[
            (
                Address::from_str_const("Djxfn7zWFxFqYgwesXfq8BeAirfXwfhQmNcCousXh7G7"),
                PROGRAM,
                3145920,
                include_bytes!("data/Djxfn7zWFxFqYgwesXfq8BeAirfXwfhQmNcCousXh7G7.bin"),
            ),
            (
                Address::from_str_const("MXRyxFjF3mqGgEGdoQ6LwAUKVjdp2TgjNCcvugpJQ6w"),
                TOKEN_PROGRAM,
                30385628954,
                include_bytes!("data/MXRyxFjF3mqGgEGdoQ6LwAUKVjdp2TgjNCcvugpJQ6w.bin"),
            ),
            (
                Address::from_str_const("GsVQjvW7KzEqe8thTSXDLQVoiDxAvCpMPYbBaeSZQfK6"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/GsVQjvW7KzEqe8thTSXDLQVoiDxAvCpMPYbBaeSZQfK6.bin"),
            ),
            (
                Address::from_str_const("5kvBykCa3dTU2HVpikGuZ5gsuqrf7L1ywrdMBozh8Hj8"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/5kvBykCa3dTU2HVpikGuZ5gsuqrf7L1ywrdMBozh8Hj8.bin"),
            ),
        ],
    },
    Fixture {
        name: "saros-thin",
        slot: 483958305,
        epoch: 1120,
        unix_timestamp: 1797803646,
        accounts: &[
            (
                Address::from_str_const("5ytzUznUwQy2oTtzGdXqa6KDsA6e3BnXy4mLuxWE88bq"),
                PROGRAM,
                3145920,
                include_bytes!("data/5ytzUznUwQy2oTtzGdXqa6KDsA6e3BnXy4mLuxWE88bq.bin"),
            ),
            (
                Address::from_str_const("3Q8krv5sSNF9fURR7VfANXQuTMyzY1z5G52WLnUVKGJr"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/3Q8krv5sSNF9fURR7VfANXQuTMyzY1z5G52WLnUVKGJr.bin"),
            ),
            (
                Address::from_str_const("7Nmv5yPiCgRdkqFdbzmjVyR3Bw1hbUG6kgky5mzJRhSM"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/7Nmv5yPiCgRdkqFdbzmjVyR3Bw1hbUG6kgky5mzJRhSM.bin"),
            ),
            (
                Address::from_str_const("3HxATWHN14XxHME64kDr4b6dqUvTyjiKWtR2YFwCkcTB"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/3HxATWHN14XxHME64kDr4b6dqUvTyjiKWtR2YFwCkcTB.bin"),
            ),
        ],
    },
    Fixture {
        name: "saros-usdc-usdt",
        slot: 483958210,
        epoch: 1120,
        unix_timestamp: 1797803625,
        accounts: &[
            (
                Address::from_str_const("DtLM35DLrZTCPsh3WYRDi36528aZiNsTwXk71EJTjRFG"),
                PROGRAM,
                3145920,
                include_bytes!("data/DtLM35DLrZTCPsh3WYRDi36528aZiNsTwXk71EJTjRFG.bin"),
            ),
            (
                Address::from_str_const("2PNC93VZsyd38QD23NApjhesUCMZSNcArsj4xzB74rQ3"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/2PNC93VZsyd38QD23NApjhesUCMZSNcArsj4xzB74rQ3.bin"),
            ),
            (
                Address::from_str_const("gziKuBRMtdcHSzAQRJLFbkLQHB7DQKx1Hz83APnEQYT"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/gziKuBRMtdcHSzAQRJLFbkLQHB7DQKx1Hz83APnEQYT.bin"),
            ),
            (
                Address::from_str_const("9LHtzoDpKgqS7jMr4RHruTvxHDZKPcKnQvcbm4LUfpwN"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/9LHtzoDpKgqS7jMr4RHruTvxHDZKPcKnQvcbm4LUfpwN.bin"),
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
