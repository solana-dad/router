//! Module checks on recorded accounts and the program's paid amounts.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, LegReq, Mode, Pool, Query, Refusal,
    Venue, Walk,
};
use dad_venue_orca_v1::{SwapPool, MODULE, PROGRAM};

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
            epoch: 1120,
            unix_timestamp: 1_797_795_817,
        }
    }
}

const FIXTURES: &[Fixture] = &[
    Fixture {
        name: "orca-v1-empty",
        slot: 483922289,
        accounts: &[
            (
                Address::from_str_const("AFTiphksgAFff3wC82qdJvvu7etQPJ8Xm8nWUvr7DLtZ"),
                PROGRAM,
                3145920,
                include_bytes!("data/AFTiphksgAFff3wC82qdJvvu7etQPJ8Xm8nWUvr7DLtZ.bin"),
            ),
            (
                Address::from_str_const("3DY5BRoi2dsBW8XsBep5GXAipbDqUJwLwGxJVTcZ3Xfe"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/3DY5BRoi2dsBW8XsBep5GXAipbDqUJwLwGxJVTcZ3Xfe.bin"),
            ),
            (
                Address::from_str_const("GtnU7VTM5bn2Z8LSfAa1Jz3YedeffxzkExkieFQsAjTP"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/GtnU7VTM5bn2Z8LSfAa1Jz3YedeffxzkExkieFQsAjTP.bin"),
            ),
            (
                Address::from_str_const("AfwKRiMcANbPdELxAisQY3hCJg9M86fDGQMGPYGswvYX"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/AfwKRiMcANbPdELxAisQY3hCJg9M86fDGQMGPYGswvYX.bin"),
            ),
        ],
    },
    Fixture {
        name: "orca-v1-sol-usdc",
        slot: 483922113,
        accounts: &[
            (
                Address::from_str_const("6fTRDD7sYxCN7oyoSQaN1AWC3P2m8A6gVZzGrpej9DvL"),
                PROGRAM,
                1223149955,
                include_bytes!("data/6fTRDD7sYxCN7oyoSQaN1AWC3P2m8A6gVZzGrpej9DvL.bin"),
            ),
            (
                Address::from_str_const("FdiTt7XQ94fGkgorywN1GuXqQzmURHCDgYtUutWRcy4q"),
                TOKEN_PROGRAM,
                1284197172,
                include_bytes!("data/FdiTt7XQ94fGkgorywN1GuXqQzmURHCDgYtUutWRcy4q.bin"),
            ),
            (
                Address::from_str_const("7VcwKUtdKnvcgNhZt5BQHsbPrXLxhdVomsgrr7k2N5P5"),
                TOKEN_PROGRAM,
                12039285,
                include_bytes!("data/7VcwKUtdKnvcgNhZt5BQHsbPrXLxhdVomsgrr7k2N5P5.bin"),
            ),
            (
                Address::from_str_const("ECFcUGwHHMaZynAQpqRHkYeTBnS5GnPWZywM8aggcs3A"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/ECFcUGwHHMaZynAQpqRHkYeTBnS5GnPWZywM8aggcs3A.bin"),
            ),
        ],
    },
    Fixture {
        name: "orca-v1-thin",
        slot: 483922235,
        accounts: &[
            (
                Address::from_str_const("A9PK4JDtGzy5WaWnDMpEbduBYPsGSGF9K5hiaXv47Erw"),
                PROGRAM,
                3145920,
                include_bytes!("data/A9PK4JDtGzy5WaWnDMpEbduBYPsGSGF9K5hiaXv47Erw.bin"),
            ),
            (
                Address::from_str_const("57rzPZze2yKWWbvzqXPPZTKpiAPhnfJXYbmGAzhv42xj"),
                TOKEN_PROGRAM,
                759268,
                include_bytes!("data/57rzPZze2yKWWbvzqXPPZTKpiAPhnfJXYbmGAzhv42xj.bin"),
            ),
            (
                Address::from_str_const("ENU15KAqNk38KVXBnDUffGNpU8Ww6fJsn3aDEbcH8dH"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/ENU15KAqNk38KVXBnDUffGNpU8Ww6fJsn3aDEbcH8dH.bin"),
            ),
            (
                Address::from_str_const("6PLe9r81ix63YYiGHLUzMF1JZWNY2GoXAuMxScuBjMB2"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/6PLe9r81ix63YYiGHLUzMF1JZWNY2GoXAuMxScuBjMB2.bin"),
            ),
        ],
    },
    Fixture {
        name: "orca-v1-usdc-usdt",
        slot: 483922177,
        accounts: &[
            (
                Address::from_str_const("8KZjKCNTshjwapD4TjWQonXBdi1Jm4Eks5rgrViK9UCx"),
                PROGRAM,
                3145920,
                include_bytes!("data/8KZjKCNTshjwapD4TjWQonXBdi1Jm4Eks5rgrViK9UCx.bin"),
            ),
            (
                Address::from_str_const("EDukSdAegSUtKsGi6wdKTpaBuYK9ZcVj9Uz1f39ffdgi"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/EDukSdAegSUtKsGi6wdKTpaBuYK9ZcVj9Uz1f39ffdgi.bin"),
            ),
            (
                Address::from_str_const("9oaFyrMCwxKE6kBQRP5v9Jo5Uh39Y5p2fFaqGtcxnjYr"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/9oaFyrMCwxKE6kBQRP5v9Jo5Uh39Y5p2fFaqGtcxnjYr.bin"),
            ),
            (
                Address::from_str_const("3H5XKkE9uVvxsdrFeN4BLLGCmohiQN6aZJVVcJiXQ4WC"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/3H5XKkE9uVvxsdrFeN4BLLGCmohiQN6aZJVVcJiXQ4WC.bin"),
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
