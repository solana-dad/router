//! Module checks on recorded accounts and the program's paid amounts.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, LegReq, Mode, Pool, Query, Refusal,
    Venue, Walk,
};
use dad_venue_penguin::{SwapPool, MODULE, PROGRAM};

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
        name: "penguin-empty",
        slot: 483958861,
        epoch: 1120,
        unix_timestamp: 1797803767,
        accounts: &[
            (
                Address::from_str_const("3U7EvL2ZVParrPtYaTQaRGUVkZtMDr554YCaGxEaY93h"),
                PROGRAM,
                3145920,
                include_bytes!("data/3U7EvL2ZVParrPtYaTQaRGUVkZtMDr554YCaGxEaY93h.bin"),
            ),
            (
                Address::from_str_const("E85qF4M4aw2waXFG6Vfev1cTqkMrTaiAc7ia5iUruxT5"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/E85qF4M4aw2waXFG6Vfev1cTqkMrTaiAc7ia5iUruxT5.bin"),
            ),
            (
                Address::from_str_const("7pdfdqDRAVS1gQLYqfr8wT1Qz13j1kQ6i8um46sMUuad"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/7pdfdqDRAVS1gQLYqfr8wT1Qz13j1kQ6i8um46sMUuad.bin"),
            ),
            (
                Address::from_str_const("5um8cp3sDc1of1nF3rKX9MCh7k3XVQn61skUgXQjV7f6"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/5um8cp3sDc1of1nF3rKX9MCh7k3XVQn61skUgXQjV7f6.bin"),
            ),
        ],
    },
    Fixture {
        name: "penguin-sol",
        slot: 483958498,
        epoch: 1120,
        unix_timestamp: 1797803688,
        accounts: &[
            (
                Address::from_str_const("GfgZJgNycWxsc5K8xB6F75KDHKsR71gQXCtkhx7PPfQ5"),
                PROGRAM,
                3145920,
                include_bytes!("data/GfgZJgNycWxsc5K8xB6F75KDHKsR71gQXCtkhx7PPfQ5.bin"),
            ),
            (
                Address::from_str_const("GwrPHFdL2gbYTDM6RESdvrBebB2cpRYyUppmQ45ggkWL"),
                TOKEN_PROGRAM,
                55033723050,
                include_bytes!("data/GwrPHFdL2gbYTDM6RESdvrBebB2cpRYyUppmQ45ggkWL.bin"),
            ),
            (
                Address::from_str_const("J1KE5GBjVMgPtZvJ58RmkWDiCR7Uxr4djRRKwDbhxCkZ"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/J1KE5GBjVMgPtZvJ58RmkWDiCR7Uxr4djRRKwDbhxCkZ.bin"),
            ),
            (
                Address::from_str_const("Fq7XL97MWnbneVk4Tzr61BkL8LtEqRCZWruwhyswtnDw"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/Fq7XL97MWnbneVk4Tzr61BkL8LtEqRCZWruwhyswtnDw.bin"),
            ),
        ],
    },
    Fixture {
        name: "penguin-sol-usdc",
        slot: 483958620,
        epoch: 1120,
        unix_timestamp: 1797803714,
        accounts: &[
            (
                Address::from_str_const("4ud3yocHceDYYzi556EvvnyrrDJhgprBiiszctifxxKy"),
                PROGRAM,
                3145920,
                include_bytes!("data/4ud3yocHceDYYzi556EvvnyrrDJhgprBiiszctifxxKy.bin"),
            ),
            (
                Address::from_str_const("D8ggsRRK8MEK8wuEHk7BDQNrSAYxFNzGabSeqAZWwwz6"),
                TOKEN_PROGRAM,
                13883252,
                include_bytes!("data/D8ggsRRK8MEK8wuEHk7BDQNrSAYxFNzGabSeqAZWwwz6.bin"),
            ),
            (
                Address::from_str_const("29r3B8wC1YGd3hvsUxtcgATG6c1BzKRsJ4MZgB7pL779"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/29r3B8wC1YGd3hvsUxtcgATG6c1BzKRsJ4MZgB7pL779.bin"),
            ),
            (
                Address::from_str_const("8QqAT4XqdCQdcyvnjtpQcAXUMNtZLvhwEVejkhXLJ7wB"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/8QqAT4XqdCQdcyvnjtpQcAXUMNtZLvhwEVejkhXLJ7wB.bin"),
            ),
        ],
    },
    Fixture {
        name: "penguin-thin",
        slot: 483958739,
        epoch: 1120,
        unix_timestamp: 1797803740,
        accounts: &[
            (
                Address::from_str_const("5niCukG5maB72UcaGaHAg5GiFrfNY6mEddrdA8FcDFNp"),
                PROGRAM,
                3145920,
                include_bytes!("data/5niCukG5maB72UcaGaHAg5GiFrfNY6mEddrdA8FcDFNp.bin"),
            ),
            (
                Address::from_str_const("8nCjozYgYHnGaByAj6MMBy39X34WFRcgi6fHPB1rhhpF"),
                TOKEN_PROGRAM,
                761754,
                include_bytes!("data/8nCjozYgYHnGaByAj6MMBy39X34WFRcgi6fHPB1rhhpF.bin"),
            ),
            (
                Address::from_str_const("DvMph3PbB1DfmoW6E3KphxHjhKgNhTBd2dkhqZ8bsd5A"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/DvMph3PbB1DfmoW6E3KphxHjhKgNhTBd2dkhqZ8bsd5A.bin"),
            ),
            (
                Address::from_str_const("5ATNFRnFS8niLsdnmXz5KPSFa5HWYqPvPCP6qL34fXwj"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/5ATNFRnFS8niLsdnmXz5KPSFa5HWYqPvPCP6qL34fXwj.bin"),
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
