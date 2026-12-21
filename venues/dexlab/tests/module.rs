//! Module checks on recorded accounts and the program's paid amounts.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, LegReq, Mode, Pool, Query, Refusal,
    Venue, Walk,
};
use dad_venue_dexlab::{DexLabPool, MODULE, PROGRAM};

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
        name: "dexlab-2022-both",
        slot: 484148570,
        epoch: 1120,
        unix_timestamp: 1797844808,
        accounts: &[
            (
                Address::from_str_const("2dLC31k3Y4nNvtiyrjkDJTE6EcnZjPXBXwZ4cvvZu13B"),
                PROGRAM,
                3145920,
                include_bytes!("data/2dLC31k3Y4nNvtiyrjkDJTE6EcnZjPXBXwZ4cvvZu13B.bin"),
            ),
            (
                Address::from_str_const("2J981qChCAnqfstAKPhpp2cWY7mpeLq66ubL1kmEHWPT"),
                TOKEN_2022_PROGRAM,
                2074080,
                include_bytes!("data/2J981qChCAnqfstAKPhpp2cWY7mpeLq66ubL1kmEHWPT.bin"),
            ),
            (
                Address::from_str_const("Bi8qb24QM23EJB1uudeTK4yHd7obQBLFjEqXLb6T68s5"),
                TOKEN_2022_PROGRAM,
                2074080,
                include_bytes!("data/Bi8qb24QM23EJB1uudeTK4yHd7obQBLFjEqXLb6T68s5.bin"),
            ),
            (
                Address::from_str_const("Di8SpQy61K6ACorkG2NcCVstExK7acKE2o6GH66wVxEB"),
                TOKEN_2022_PROGRAM,
                5101680,
                include_bytes!("data/Di8SpQy61K6ACorkG2NcCVstExK7acKE2o6GH66wVxEB.bin"),
            ),
            (
                Address::from_str_const("5TzGQbJTkKmcM4n5FaJCmsBhEK86y4vsXepT2ycZAias"),
                TOKEN_2022_PROGRAM,
                6062160,
                include_bytes!("data/5TzGQbJTkKmcM4n5FaJCmsBhEK86y4vsXepT2ycZAias.bin"),
            ),
        ],
    },
    Fixture {
        name: "dexlab-2022-sol",
        slot: 484146661,
        epoch: 1120,
        unix_timestamp: 1797844397,
        accounts: &[
            (
                Address::from_str_const("3S1QsscpJmmGf9wpvG9hNVnBRmHuKzTRTvMdLbM54Cvt"),
                PROGRAM,
                3145920,
                include_bytes!("data/3S1QsscpJmmGf9wpvG9hNVnBRmHuKzTRTvMdLbM54Cvt.bin"),
            ),
            (
                Address::from_str_const("75jpmAc3vhX21KXtq1TNMzcEffREyQEfq8a9ZcAX72Zf"),
                TOKEN_2022_PROGRAM,
                2157600,
                include_bytes!("data/75jpmAc3vhX21KXtq1TNMzcEffREyQEfq8a9ZcAX72Zf.bin"),
            ),
            (
                Address::from_str_const("4386zE8eicuobvZivcb6Di4yDjcrkcSvQSjfwm9XSiJp"),
                TOKEN_PROGRAM,
                166337303912,
                include_bytes!("data/4386zE8eicuobvZivcb6Di4yDjcrkcSvQSjfwm9XSiJp.bin"),
            ),
            (
                Address::from_str_const("HDaPAGVzD9kBEB4iTrNewuk9wrz58J8fXMs9Q3U31u5N"),
                TOKEN_2022_PROGRAM,
                2860560,
                include_bytes!("data/HDaPAGVzD9kBEB4iTrNewuk9wrz58J8fXMs9Q3U31u5N.bin"),
            ),
            (
                Address::from_str_const("So11111111111111111111111111111111111111112"),
                TOKEN_PROGRAM,
                1946898646640,
                include_bytes!("data/So11111111111111111111111111111111111111112.bin"),
            ),
        ],
    },
    Fixture {
        name: "dexlab-2022-sol-extensions",
        slot: 484146793,
        epoch: 1120,
        unix_timestamp: 1797844426,
        accounts: &[
            (
                Address::from_str_const("FjRrU8uthbsr3tMjf4g2kau99QXYQW91Lp9z8YTH8gtX"),
                PROGRAM,
                3145920,
                include_bytes!("data/FjRrU8uthbsr3tMjf4g2kau99QXYQW91Lp9z8YTH8gtX.bin"),
            ),
            (
                Address::from_str_const("3iRNNC6C1E4ZZTunpeU4bnH92KnyZbuSfYUq8nNE8A2j"),
                TOKEN_2022_PROGRAM,
                2157600,
                include_bytes!("data/3iRNNC6C1E4ZZTunpeU4bnH92KnyZbuSfYUq8nNE8A2j.bin"),
            ),
            (
                Address::from_str_const("cywdEmsM6z735cqEVrBAnW3RkfbcZHtvmj4n8543tW1"),
                TOKEN_PROGRAM,
                9242884101,
                include_bytes!("data/cywdEmsM6z735cqEVrBAnW3RkfbcZHtvmj4n8543tW1.bin"),
            ),
            (
                Address::from_str_const("DfSebK7iiJMCdQFFvRKtKGfxAo2D5kmEkWhHs5bXoRR4"),
                TOKEN_2022_PROGRAM,
                7871760,
                include_bytes!("data/DfSebK7iiJMCdQFFvRKtKGfxAo2D5kmEkWhHs5bXoRR4.bin"),
            ),
            (
                Address::from_str_const("So11111111111111111111111111111111111111112"),
                TOKEN_PROGRAM,
                1946898646640,
                include_bytes!("data/So11111111111111111111111111111111111111112.bin"),
            ),
        ],
    },
    Fixture {
        name: "dexlab-2022-usdc",
        slot: 484146926,
        epoch: 1120,
        unix_timestamp: 1797844455,
        accounts: &[
            (
                Address::from_str_const("6FH9gAuix8KQ5sdZ79UP5GEVtWQVR2oUwmFqCkftwvET"),
                PROGRAM,
                3145920,
                include_bytes!("data/6FH9gAuix8KQ5sdZ79UP5GEVtWQVR2oUwmFqCkftwvET.bin"),
            ),
            (
                Address::from_str_const("FxZ84mxpRRdDV8s7Nf4uSeNMa9axFyNJWT8HTw6Wekfz"),
                TOKEN_2022_PROGRAM,
                2157600,
                include_bytes!("data/FxZ84mxpRRdDV8s7Nf4uSeNMa9axFyNJWT8HTw6Wekfz.bin"),
            ),
            (
                Address::from_str_const("8vGzpG1zAwGbTmegeJkkrRPVWgGzvHSyDiSAsKPUy9PS"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/8vGzpG1zAwGbTmegeJkkrRPVWgGzvHSyDiSAsKPUy9PS.bin"),
            ),
            (
                Address::from_str_const("CyjSeQU7q1HukBqYtJXQQrqiMH1k2BqJa5jhvznbB3WV"),
                TOKEN_2022_PROGRAM,
                8846160,
                include_bytes!("data/CyjSeQU7q1HukBqYtJXQQrqiMH1k2BqJa5jhvznbB3WV.bin"),
            ),
            (
                Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
                TOKEN_PROGRAM,
                564602052123,
                include_bytes!("data/EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v.bin"),
            ),
        ],
    },
    Fixture {
        name: "dexlab-2022-usdt",
        slot: 484147060,
        epoch: 1120,
        unix_timestamp: 1797844484,
        accounts: &[
            (
                Address::from_str_const("7dn419mwW5VKjwiDEx1GCNciySnBZWP9pjScYgvfXXUH"),
                PROGRAM,
                3145920,
                include_bytes!("data/7dn419mwW5VKjwiDEx1GCNciySnBZWP9pjScYgvfXXUH.bin"),
            ),
            (
                Address::from_str_const("FWpPHNUPJbh5ELcXfANre2g8aNH74PbDt9GHhjKeQy1n"),
                TOKEN_2022_PROGRAM,
                2157600,
                include_bytes!("data/FWpPHNUPJbh5ELcXfANre2g8aNH74PbDt9GHhjKeQy1n.bin"),
            ),
            (
                Address::from_str_const("4zfMBdaQnEzM7ioTtCCw7paQbTfcjt5WqVc5uoeQJrcg"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/4zfMBdaQnEzM7ioTtCCw7paQbTfcjt5WqVc5uoeQJrcg.bin"),
            ),
            (
                Address::from_str_const("C7Pudxd9B1pKSzjpVf76SRbJxNWef8KSLKyM46JQXyx"),
                TOKEN_2022_PROGRAM,
                9563040,
                include_bytes!("data/C7Pudxd9B1pKSzjpVf76SRbJxNWef8KSLKyM46JQXyx.bin"),
            ),
            (
                Address::from_str_const("Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB"),
                TOKEN_PROGRAM,
                214266861008,
                include_bytes!("data/Es9vMFrzaCERmJfrF4H2FYD4KCoNkY11McCe8BenwNYB.bin"),
            ),
        ],
    },
    Fixture {
        name: "dexlab-empty",
        slot: 484147461,
        epoch: 1120,
        unix_timestamp: 1797844570,
        accounts: &[
            (
                Address::from_str_const("1BXu4MGWfuL71hjWa8GWZ7JTJcU4fHGWRDQ94sLe2nM"),
                PROGRAM,
                3145920,
                include_bytes!("data/1BXu4MGWfuL71hjWa8GWZ7JTJcU4fHGWRDQ94sLe2nM.bin"),
            ),
            (
                Address::from_str_const("H4ro9JFv95aJxXeC2Y4wDYJpJpX8c5in3q9P7uakfMV5"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/H4ro9JFv95aJxXeC2Y4wDYJpJpX8c5in3q9P7uakfMV5.bin"),
            ),
            (
                Address::from_str_const("DWbCM357Hm9mkDg1jDEdwskHsv8aTfcN8ie1jbGVXzxG"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/DWbCM357Hm9mkDg1jDEdwskHsv8aTfcN8ie1jbGVXzxG.bin"),
            ),
            (
                Address::from_str_const("JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN"),
                TOKEN_PROGRAM,
                74282537543,
                include_bytes!("data/JUPyiwrYJFskUPiHa7hkeR8VUtAeFoSYbKedZNsDvCN.bin"),
            ),
            (
                Address::from_str_const("BpvdBXBooXCrQYzRCxFv4aiTPCCGzoNifhm36pAm7vnP"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/BpvdBXBooXCrQYzRCxFv4aiTPCCGzoNifhm36pAm7vnP.bin"),
            ),
        ],
    },
    Fixture {
        name: "dexlab-sol-usdc",
        slot: 484146530,
        epoch: 1120,
        unix_timestamp: 1797844369,
        accounts: &[
            (
                Address::from_str_const("4KizLX56YSbTtc8NJQWDBz3iiwSTpJRHFUXAvB4v6MM3"),
                PROGRAM,
                3145920,
                include_bytes!("data/4KizLX56YSbTtc8NJQWDBz3iiwSTpJRHFUXAvB4v6MM3.bin"),
            ),
            (
                Address::from_str_const("CWsGReFnBvkKEfXA2indKgUC6zwKyJ7kDsdbhXFe3Eyf"),
                TOKEN_PROGRAM,
                38930724466,
                include_bytes!("data/CWsGReFnBvkKEfXA2indKgUC6zwKyJ7kDsdbhXFe3Eyf.bin"),
            ),
            (
                Address::from_str_const("5Pfj8T9Em2vxtMXkqiQxBbXDEaDgm3LT7kqVC1BsZ65v"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/5Pfj8T9Em2vxtMXkqiQxBbXDEaDgm3LT7kqVC1BsZ65v.bin"),
            ),
            (
                Address::from_str_const("So11111111111111111111111111111111111111112"),
                TOKEN_PROGRAM,
                1946898646640,
                include_bytes!("data/So11111111111111111111111111111111111111112.bin"),
            ),
            (
                Address::from_str_const("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v"),
                TOKEN_PROGRAM,
                564602052123,
                include_bytes!("data/EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v.bin"),
            ),
        ],
    },
    Fixture {
        name: "dexlab-thin",
        slot: 484147327,
        epoch: 1120,
        unix_timestamp: 1797844541,
        accounts: &[
            (
                Address::from_str_const("GMJNex4Eu9g79BHHzEAjxVjJ2wn2uvLq4MqaXmC3EtMa"),
                PROGRAM,
                3145920,
                include_bytes!("data/GMJNex4Eu9g79BHHzEAjxVjJ2wn2uvLq4MqaXmC3EtMa.bin"),
            ),
            (
                Address::from_str_const("HETif8hx87bqPNfaYPm4V3EYeoaLp8VqqLZvw4TMkkaH"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/HETif8hx87bqPNfaYPm4V3EYeoaLp8VqqLZvw4TMkkaH.bin"),
            ),
            (
                Address::from_str_const("wv4vBQo18FuzLWYKJPnUJghMXKVBh9AsuAxgayLM2VG"),
                TOKEN_PROGRAM,
                1032098,
                include_bytes!("data/wv4vBQo18FuzLWYKJPnUJghMXKVBh9AsuAxgayLM2VG.bin"),
            ),
            (
                Address::from_str_const("4PxdjnqPraXXdAnuoc7dcmep45KygJmTMcdz1tqDt7nE"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/4PxdjnqPraXXdAnuoc7dcmep45KygJmTMcdz1tqDt7nE.bin"),
            ),
            (
                Address::from_str_const("So11111111111111111111111111111111111111112"),
                TOKEN_PROGRAM,
                1946898646640,
                include_bytes!("data/So11111111111111111111111111111111111111112.bin"),
            ),
        ],
    },
    Fixture {
        name: "dexlab-top-fees",
        slot: 484147195,
        epoch: 1120,
        unix_timestamp: 1797844512,
        accounts: &[
            (
                Address::from_str_const("2YvWKwC2Qqdntm3sW5ej4W4uDb3k8qAhHoUktCz6BL8d"),
                PROGRAM,
                3145920,
                include_bytes!("data/2YvWKwC2Qqdntm3sW5ej4W4uDb3k8qAhHoUktCz6BL8d.bin"),
            ),
            (
                Address::from_str_const("9a99hab5NpZZDN99SmLY18fSz6k2B7mVLYZPadVWMT6Y"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/9a99hab5NpZZDN99SmLY18fSz6k2B7mVLYZPadVWMT6Y.bin"),
            ),
            (
                Address::from_str_const("5J5T1yqDzeqAA5fUF3QtKFNoMrP8jebiun4j32F95h8a"),
                TOKEN_PROGRAM,
                12707087820,
                include_bytes!("data/5J5T1yqDzeqAA5fUF3QtKFNoMrP8jebiun4j32F95h8a.bin"),
            ),
            (
                Address::from_str_const("GyfyvG3Q6b3zC1e8s2QNZYNG7ETHjEk2DjVacbQuE2YF"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/GyfyvG3Q6b3zC1e8s2QNZYNG7ETHjEk2DjVacbQuE2YF.bin"),
            ),
            (
                Address::from_str_const("So11111111111111111111111111111111111111112"),
                TOKEN_PROGRAM,
                1946898646640,
                include_bytes!("data/So11111111111111111111111111111111111111112.bin"),
            ),
        ],
    },
];

#[test]
fn exact_in_matches_the_amounts_the_program_debits_and_credits() {
    let rows = include_str!("data/swaps.in");
    assert_eq!(rows.lines().count(), 125);
    for fixture in FIXTURES {
        let chain = fixture.chain();
        let pool = DexLabPool::of(MODULE, fixture.pool(), &chain).unwrap();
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
                assert_eq!(got.receives, fields[3].parse::<u64>().unwrap(), "{row}");
                let fees = got.swapped.trade_fee + got.swapped.owner_fee;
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
            // What each mint's transfer fee leaves of a transfer: the rate
            // is one between the amounts the pool itself moves.
            let fees = |mint: &Address| {
                let owner = chain.0[mint].owner;
                dad_token::mint::transfer_fee(&chain, mint, &owner)
                    .unwrap()
                    .filter(|fee| fee.charges(Some(clock.epoch)))
            };
            let (fee_in, fee_out) = (fees(&input), fees(&output));
            let left = |fee: &Option<dad_token::TransferFeeConfig>, sent| {
                fee.map_or(sent, |fee| {
                    fee.after_fee_at(sent, Some(clock.epoch)).unwrap()
                })
            };
            let (arrives, received) = (|sent| left(&fee_in, sent), |sent| left(&fee_out, sent));
            let kept = check::Kept {
                input: &arrives,
                output: &received,
            };
            let withholds = (fee_in.is_some() || fee_out.is_some()).then_some(&kept);
            check::spot_net(
                &*pool,
                &input,
                &amounts,
                Walk::WIDEST,
                &chain,
                &clock,
                withholds,
            )
            .unwrap();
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
