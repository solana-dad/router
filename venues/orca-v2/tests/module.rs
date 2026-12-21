//! Module checks on recorded accounts and the program's paid amounts.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, LegReq, Mode, Pool, Query, Refusal,
    Venue, Walk,
};
use dad_venue_orca_v2::{SwapPool, MODULE, PROGRAM};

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
        name: "orca-v2-empty",
        slot: 483957884,
        epoch: 1120,
        unix_timestamp: 1797803555,
        accounts: &[
            (
                Address::from_str_const("2bA5aEPfKVDF5gVUKUFuhRJp9rxj4kwTXoRRuEayHTsD"),
                PROGRAM,
                3145920,
                include_bytes!("data/2bA5aEPfKVDF5gVUKUFuhRJp9rxj4kwTXoRRuEayHTsD.bin"),
            ),
            (
                Address::from_str_const("FbNcJKyFrireewBw4h45cm4vKFoDba961zK4r9A4Apuq"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/FbNcJKyFrireewBw4h45cm4vKFoDba961zK4r9A4Apuq.bin"),
            ),
            (
                Address::from_str_const("DAGdLBJfRhPNbzjsBk9vSxffoAcpUgPjoyR5VgZMoub5"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/DAGdLBJfRhPNbzjsBk9vSxffoAcpUgPjoyR5VgZMoub5.bin"),
            ),
            (
                Address::from_str_const("AFURg51wuQvy4mwgApeQRmY26xSxSPXfjiTtK2TgeRVd"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/AFURg51wuQvy4mwgApeQRmY26xSxSPXfjiTtK2TgeRVd.bin"),
            ),
        ],
    },
    Fixture {
        name: "orca-v2-orca-sol",
        slot: 483957520,
        epoch: 1120,
        unix_timestamp: 1797803476,
        accounts: &[
            (
                Address::from_str_const("2ZnVuidTHpi5WWKUwFXauYGhvdT9jRKYv5MDahtbwtYr"),
                PROGRAM,
                3145920,
                include_bytes!("data/2ZnVuidTHpi5WWKUwFXauYGhvdT9jRKYv5MDahtbwtYr.bin"),
            ),
            (
                Address::from_str_const("AioST8HKQJRqjE1mknk4Rydc8wVADhdQwRJmAAYX1T6Z"),
                TOKEN_PROGRAM,
                2041382,
                include_bytes!("data/AioST8HKQJRqjE1mknk4Rydc8wVADhdQwRJmAAYX1T6Z.bin"),
            ),
            (
                Address::from_str_const("73zdy95DynZP4exdpuXTDsexcrWbDJX9TFi2E6CDzXh4"),
                TOKEN_PROGRAM,
                4239451623778,
                include_bytes!("data/73zdy95DynZP4exdpuXTDsexcrWbDJX9TFi2E6CDzXh4.bin"),
            ),
            (
                Address::from_str_const("2uVjAuRXavpM6h1scGQaxqb6HVaNRn6T2X7HHXTabz25"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/2uVjAuRXavpM6h1scGQaxqb6HVaNRn6T2X7HHXTabz25.bin"),
            ),
        ],
    },
    Fixture {
        name: "orca-v2-sol-usdc",
        slot: 483957395,
        epoch: 1120,
        unix_timestamp: 1797803450,
        accounts: &[
            (
                Address::from_str_const("EGZ7tiLeH62TPV1gL8WwbXGzEPa9zmcpVnnkPKKnrE2U"),
                PROGRAM,
                78550961,
                include_bytes!("data/EGZ7tiLeH62TPV1gL8WwbXGzEPa9zmcpVnnkPKKnrE2U.bin"),
            ),
            (
                Address::from_str_const("ANP74VNsHwSrq9uUSjiSNyNWvf6ZPrKTmE4gHoNd13Lg"),
                TOKEN_PROGRAM,
                18254701302807,
                include_bytes!("data/ANP74VNsHwSrq9uUSjiSNyNWvf6ZPrKTmE4gHoNd13Lg.bin"),
            ),
            (
                Address::from_str_const("75HgnSvXbWKZBpZHveX68ZzAhDqMzNDS29X6BGLtxMo1"),
                TOKEN_PROGRAM,
                2039288,
                include_bytes!("data/75HgnSvXbWKZBpZHveX68ZzAhDqMzNDS29X6BGLtxMo1.bin"),
            ),
            (
                Address::from_str_const("APDFRM3HMr8CAGXwKHiu2f5ePSpaiEJhaURwhsRrUUt9"),
                TOKEN_PROGRAM,
                2461600,
                include_bytes!("data/APDFRM3HMr8CAGXwKHiu2f5ePSpaiEJhaURwhsRrUUt9.bin"),
            ),
        ],
    },
    Fixture {
        name: "orca-v2-stable-msol-sol",
        slot: 484128556,
        epoch: 1120,
        unix_timestamp: 1797840476,
        accounts: &[
            (
                Address::from_str_const("9EQMEzJdE2LDAY1hw1RytpufdwAXzatYfQ3M2UuT9b88"),
                PROGRAM,
                3145920,
                include_bytes!("data/9EQMEzJdE2LDAY1hw1RytpufdwAXzatYfQ3M2UuT9b88.bin"),
            ),
            (
                Address::from_str_const("6xmki5RtGNHrfhTiHFfp9k3RQ9t8qgL1cYP2YCG2h179"),
                TOKEN_PROGRAM,
                2039281,
                include_bytes!("data/6xmki5RtGNHrfhTiHFfp9k3RQ9t8qgL1cYP2YCG2h179.bin"),
            ),
            (
                Address::from_str_const("Ew2coQtVGLeca31vqB2ssHntjzZgUy1ad9VuuAX8yw7p"),
                TOKEN_PROGRAM,
                3339287178327,
                include_bytes!("data/Ew2coQtVGLeca31vqB2ssHntjzZgUy1ad9VuuAX8yw7p.bin"),
            ),
            (
                Address::from_str_const("29cdoMgu6MS2VXpcMo1sqRdWEzdUR9tjvoh8fcK8Z87R"),
                TOKEN_PROGRAM,
                1491600,
                include_bytes!("data/29cdoMgu6MS2VXpcMo1sqRdWEzdUR9tjvoh8fcK8Z87R.bin"),
            ),
        ],
    },
    Fixture {
        name: "orca-v2-stable-one-sided",
        slot: 484128825,
        epoch: 1120,
        unix_timestamp: 1797840534,
        accounts: &[
            (
                Address::from_str_const("Awp1hdAi5xi3CTDsXxiZsygSacpZV2a3L8rNNvpNRVn4"),
                PROGRAM,
                3145920,
                include_bytes!("data/Awp1hdAi5xi3CTDsXxiZsygSacpZV2a3L8rNNvpNRVn4.bin"),
            ),
            (
                Address::from_str_const("GZWYWkbZ63teAW3tUaThq7k4NMp67TqwF94TqAMRSPx4"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/GZWYWkbZ63teAW3tUaThq7k4NMp67TqwF94TqAMRSPx4.bin"),
            ),
            (
                Address::from_str_const("DMuVdnkRsqP7v8exbrdHNn7WoViNLjf4PVanEQtwgFZ6"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/DMuVdnkRsqP7v8exbrdHNn7WoViNLjf4PVanEQtwgFZ6.bin"),
            ),
            (
                Address::from_str_const("J1KfRtP5y2warpD7LdJhfBLPKoWwSqYuovdArSv1mpQ7"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/J1KfRtP5y2warpD7LdJhfBLPKoWwSqYuovdArSv1mpQ7.bin"),
            ),
        ],
    },
    Fixture {
        name: "orca-v2-stable-usdc-usdt",
        slot: 484128691,
        epoch: 1120,
        unix_timestamp: 1797840505,
        accounts: &[
            (
                Address::from_str_const("F13xvvx45jVGd84ynK3c8T89UejQVxjCLtmHfPmAXAHP"),
                PROGRAM,
                3145920,
                include_bytes!("data/F13xvvx45jVGd84ynK3c8T89UejQVxjCLtmHfPmAXAHP.bin"),
            ),
            (
                Address::from_str_const("6uUn2okWk5v4x9Gc4n2LLGHtWoa9tmizHq1363dW7t9W"),
                TOKEN_PROGRAM,
                2039281,
                include_bytes!("data/6uUn2okWk5v4x9Gc4n2LLGHtWoa9tmizHq1363dW7t9W.bin"),
            ),
            (
                Address::from_str_const("AiwmnLy7xPT28dqZpkRm6i1ZGwELUCzCsuN92v4JkSeU"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/AiwmnLy7xPT28dqZpkRm6i1ZGwELUCzCsuN92v4JkSeU.bin"),
            ),
            (
                Address::from_str_const("H2uzgruPvonVpCRhwwdukcpXK8TG17swFNzYFr2rtPxy"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/H2uzgruPvonVpCRhwwdukcpXK8TG17swFNzYFr2rtPxy.bin"),
            ),
        ],
    },
    Fixture {
        name: "orca-v2-thin",
        slot: 483957759,
        epoch: 1120,
        unix_timestamp: 1797803528,
        accounts: &[
            (
                Address::from_str_const("5i1VN2ub8j8Jh4cyxKmFbvxs7UyemX6bUNjUc1cMhaKT"),
                PROGRAM,
                3145920,
                include_bytes!("data/5i1VN2ub8j8Jh4cyxKmFbvxs7UyemX6bUNjUc1cMhaKT.bin"),
            ),
            (
                Address::from_str_const("2BdwDJ3yV5aAy7Ze7bVfzec8oEdMnzD2ds9CEcwpScKZ"),
                TOKEN_PROGRAM,
                791115,
                include_bytes!("data/2BdwDJ3yV5aAy7Ze7bVfzec8oEdMnzD2ds9CEcwpScKZ.bin"),
            ),
            (
                Address::from_str_const("5gMLYxbKDqr2a1tWhxwmrbL3NDog6eumjx7pYF7JVse6"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/5gMLYxbKDqr2a1tWhxwmrbL3NDog6eumjx7pYF7JVse6.bin"),
            ),
            (
                Address::from_str_const("A3iUhJdYsbq9YCSFzpUfKUzkoBgPs5KN73PsuedSjmMB"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/A3iUhJdYsbq9YCSFzpUfKUzkoBgPs5KN73PsuedSjmMB.bin"),
            ),
        ],
    },
];

#[test]
fn exact_in_matches_the_amounts_the_program_debits_and_credits() {
    let rows = include_str!("data/swaps.in");
    assert_eq!(rows.lines().count(), 98);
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
