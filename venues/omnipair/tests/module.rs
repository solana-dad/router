//! Module checks on recorded accounts and the program's paid amounts.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, LegReq, Mode, Pool, Query, Refusal,
    Venue, Walk,
};
use dad_venue_omnipair::{OmnipairPool, MODULE, PROGRAM};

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
        name: "omnipair-both-lent",
        slot: 484165681,
        epoch: 1120,
        unix_timestamp: 1797848508,
        accounts: &[
            (
                Address::from_str_const("BZi9iPbcpLWDkHs8nNQe5pb9MxLQe8fbgHtypj2pL4UB"),
                PROGRAM,
                3346888,
                include_bytes!("data/BZi9iPbcpLWDkHs8nNQe5pb9MxLQe8fbgHtypj2pL4UB.bin"),
            ),
            (
                Address::from_str_const("2SMS1Y4EAyL2dQLpXD6VJCrNbQJ2eQ2pN3qYcX1vim3E"),
                PROGRAM,
                1927920,
                include_bytes!("data/2SMS1Y4EAyL2dQLpXD6VJCrNbQJ2eQ2pN3qYcX1vim3E.bin"),
            ),
            (
                Address::from_str_const("4ETWZmPqQqAA4EYbVpNKZ9vE3pV1JQ4GUhHY2Yx3nFAi"),
                PROGRAM,
                1336320,
                include_bytes!("data/4ETWZmPqQqAA4EYbVpNKZ9vE3pV1JQ4GUhHY2Yx3nFAi.bin"),
            ),
        ],
    },
    Fixture {
        name: "omnipair-idle",
        slot: 484165393,
        epoch: 1120,
        unix_timestamp: 1797848444,
        accounts: &[
            (
                Address::from_str_const("BPQP5XkQpFSDbE2nFoMuBGegLNRGfSKtox9tVAFUmuQr"),
                PROGRAM,
                3326880,
                include_bytes!("data/BPQP5XkQpFSDbE2nFoMuBGegLNRGfSKtox9tVAFUmuQr.bin"),
            ),
            (
                Address::from_str_const("2SMS1Y4EAyL2dQLpXD6VJCrNbQJ2eQ2pN3qYcX1vim3E"),
                PROGRAM,
                1927920,
                include_bytes!("data/2SMS1Y4EAyL2dQLpXD6VJCrNbQJ2eQ2pN3qYcX1vim3E.bin"),
            ),
            (
                Address::from_str_const("5b4rW72KFZbvmG4ppb5GUeLVLWzXGwUSwcStww8EHoPg"),
                PROGRAM,
                1336320,
                include_bytes!("data/5b4rW72KFZbvmG4ppb5GUeLVLWzXGwUSwcStww8EHoPg.bin"),
            ),
        ],
    },
    Fixture {
        name: "omnipair-meta-usdc",
        slot: 484164709,
        epoch: 1120,
        unix_timestamp: 1797848299,
        accounts: &[
            (
                Address::from_str_const("Cp2nGCWWfqkUmPR3pPKoR376Fti8wuYRFrSWJZq1a9SA"),
                PROGRAM,
                3358888,
                include_bytes!("data/Cp2nGCWWfqkUmPR3pPKoR376Fti8wuYRFrSWJZq1a9SA.bin"),
            ),
            (
                Address::from_str_const("2SMS1Y4EAyL2dQLpXD6VJCrNbQJ2eQ2pN3qYcX1vim3E"),
                PROGRAM,
                1927920,
                include_bytes!("data/2SMS1Y4EAyL2dQLpXD6VJCrNbQJ2eQ2pN3qYcX1vim3E.bin"),
            ),
            (
                Address::from_str_const("sABETiFEiSHGbvYL6kWqz5r8RnkhsnV5Eewb5x6ppbb"),
                PROGRAM,
                1336320,
                include_bytes!("data/sABETiFEiSHGbvYL6kWqz5r8RnkhsnV5Eewb5x6ppbb.bin"),
            ),
        ],
    },
    Fixture {
        name: "omnipair-no-debt",
        slot: 484165225,
        epoch: 1120,
        unix_timestamp: 1797848408,
        accounts: &[
            (
                Address::from_str_const("Fi2io8p7c9gsFEmRxzaVC5ko72ctxc8AfU7KiQfM8Ys1"),
                PROGRAM,
                3326880,
                include_bytes!("data/Fi2io8p7c9gsFEmRxzaVC5ko72ctxc8AfU7KiQfM8Ys1.bin"),
            ),
            (
                Address::from_str_const("2SMS1Y4EAyL2dQLpXD6VJCrNbQJ2eQ2pN3qYcX1vim3E"),
                PROGRAM,
                1927920,
                include_bytes!("data/2SMS1Y4EAyL2dQLpXD6VJCrNbQJ2eQ2pN3qYcX1vim3E.bin"),
            ),
            (
                Address::from_str_const("7466hKbedGMmYdejCTuvtbxBHz57riS179DfCEuwzvM5"),
                PROGRAM,
                1336320,
                include_bytes!("data/7466hKbedGMmYdejCTuvtbxBHz57riS179DfCEuwzvM5.bin"),
            ),
        ],
    },
    Fixture {
        name: "omnipair-sol-growing-rate",
        slot: 484164877,
        epoch: 1120,
        unix_timestamp: 1797848335,
        accounts: &[
            (
                Address::from_str_const("5WSi5DCxLXDkAEqzFUGKE1Yyh3guCtS3zBJ9ovauuEGD"),
                PROGRAM,
                3327881,
                include_bytes!("data/5WSi5DCxLXDkAEqzFUGKE1Yyh3guCtS3zBJ9ovauuEGD.bin"),
            ),
            (
                Address::from_str_const("2SMS1Y4EAyL2dQLpXD6VJCrNbQJ2eQ2pN3qYcX1vim3E"),
                PROGRAM,
                1927920,
                include_bytes!("data/2SMS1Y4EAyL2dQLpXD6VJCrNbQJ2eQ2pN3qYcX1vim3E.bin"),
            ),
            (
                Address::from_str_const("4hMswnJxTdHMCHUkP6jUCDsEVnL8ibwgj2h31JKLmFsy"),
                PROGRAM,
                1336320,
                include_bytes!("data/4hMswnJxTdHMCHUkP6jUCDsEVnL8ibwgj2h31JKLmFsy.bin"),
            ),
        ],
    },
    Fixture {
        name: "omnipair-sol-usdc",
        slot: 484165074,
        epoch: 1120,
        unix_timestamp: 1797848376,
        accounts: &[
            (
                Address::from_str_const("3cPJTS5kfD7414aTRPcyBrA55aSx8csCUPWsrS4mnFWV"),
                PROGRAM,
                3326890,
                include_bytes!("data/3cPJTS5kfD7414aTRPcyBrA55aSx8csCUPWsrS4mnFWV.bin"),
            ),
            (
                Address::from_str_const("2SMS1Y4EAyL2dQLpXD6VJCrNbQJ2eQ2pN3qYcX1vim3E"),
                PROGRAM,
                1927920,
                include_bytes!("data/2SMS1Y4EAyL2dQLpXD6VJCrNbQJ2eQ2pN3qYcX1vim3E.bin"),
            ),
            (
                Address::from_str_const("GEbFhfNcpu1gnKbyuzGZ4wfP4kXzuyKj4J8xRm2yTKeG"),
                PROGRAM,
                1336320,
                include_bytes!("data/GEbFhfNcpu1gnKbyuzGZ4wfP4kXzuyKj4J8xRm2yTKeG.bin"),
            ),
        ],
    },
    Fixture {
        name: "omnipair-usdc-usdt",
        slot: 484165535,
        epoch: 1120,
        unix_timestamp: 1797848476,
        accounts: &[
            (
                Address::from_str_const("G7enNSGb5k264XRJCPuUXxAjQrWSEvu9qvWe4rg8ADAv"),
                PROGRAM,
                3326880,
                include_bytes!("data/G7enNSGb5k264XRJCPuUXxAjQrWSEvu9qvWe4rg8ADAv.bin"),
            ),
            (
                Address::from_str_const("2SMS1Y4EAyL2dQLpXD6VJCrNbQJ2eQ2pN3qYcX1vim3E"),
                PROGRAM,
                1927920,
                include_bytes!("data/2SMS1Y4EAyL2dQLpXD6VJCrNbQJ2eQ2pN3qYcX1vim3E.bin"),
            ),
            (
                Address::from_str_const("V1XoysCDRG4yrkUwzMFurjGr3xbn3BPDYWZBbjz3PY6"),
                PROGRAM,
                1336320,
                include_bytes!("data/V1XoysCDRG4yrkUwzMFurjGr3xbn3BPDYWZBbjz3PY6.bin"),
            ),
        ],
    },
];

#[test]
fn exact_in_matches_the_amounts_the_program_credits() {
    let rows = include_str!("data/swaps.in");
    assert_eq!(rows.lines().count(), 98);
    for fixture in FIXTURES {
        let chain = fixture.chain();
        let pool = OmnipairPool::at(fixture.pool(), &chain).unwrap();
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
