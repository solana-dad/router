//! Module checks on recorded accounts and the program's paid amounts.

use std::collections::BTreeMap;
use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{
    check, Account, Accounts, Address, Candidate, Clock, Held, LegReq, Mode, Pool, Query, Refusal,
    Venue, Walk,
};
use dad_venue_scale_amm::{ScaleAmmPool, MODULE, PROGRAM};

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
        name: "scale-amm-coin",
        slot: 484427354,
        epoch: 1121,
        unix_timestamp: 1797905162,
        accounts: &[
            (
                Address::from_str_const("39vCmy9yfgZRRmc1t6ip66YCWPngjtWhC7ZPgWLyZTMy"),
                PROGRAM,
                3159840,
                include_bytes!("data/39vCmy9yfgZRRmc1t6ip66YCWPngjtWhC7ZPgWLyZTMy.bin"),
            ),
            (
                Address::from_str_const("232KbYciAe6ma2VCB6gQyofix8qQwyZd2WYVhpNx8SyR"),
                PROGRAM,
                1635600,
                include_bytes!("data/232KbYciAe6ma2VCB6gQyofix8qQwyZd2WYVhpNx8SyR.bin"),
            ),
            (
                Address::from_str_const("34jgjksEhaNLFv7uv1fo29L73mnLhAuxgH3KbNSYQCRX"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/34jgjksEhaNLFv7uv1fo29L73mnLhAuxgH3KbNSYQCRX.bin"),
            ),
            (
                Address::from_str_const("CJ3EzhgkhoftNyany4SVKnep1w6Um6zUjVVEiUT4KqpE"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/CJ3EzhgkhoftNyany4SVKnep1w6Um6zUjVVEiUT4KqpE.bin"),
            ),
            (
                Address::from_str_const("CRXvgCjV3RTmm3nu6gJr9SgJ3X7DBXarM8GNVTj4fCRX"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/CRXvgCjV3RTmm3nu6gJr9SgJ3X7DBXarM8GNVTj4fCRX.bin"),
            ),
            (
                Address::from_str_const("Dry2rmKw3pVuzP6ijbJtpixfjqzArsm45Vp3of88vUUg"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/Dry2rmKw3pVuzP6ijbJtpixfjqzArsm45Vp3of88vUUg.bin"),
            ),
            (
                Address::from_str_const("HKEk5fpaBVs1DZnaxhSF7Fu8j3Eywmf3NmK7dER1CsEV"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/HKEk5fpaBVs1DZnaxhSF7Fu8j3Eywmf3NmK7dER1CsEV.bin"),
            ),
            (
                Address::from_str_const("T5CofxebR6WGDaXvcj8NT1cJw26a1Md4XZtBPtWfEMW"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/T5CofxebR6WGDaXvcj8NT1cJw26a1Md4XZtBPtWfEMW.bin"),
            ),
        ],
    },
    Fixture {
        name: "scale-amm-sol",
        slot: 484427051,
        epoch: 1121,
        unix_timestamp: 1797905095,
        accounts: &[
            (
                Address::from_str_const("H8uPkiqryuZcs4sDiupxpy8wVvU2KqwknyeBimHmavsv"),
                PROGRAM,
                3159840,
                include_bytes!("data/H8uPkiqryuZcs4sDiupxpy8wVvU2KqwknyeBimHmavsv.bin"),
            ),
            (
                Address::from_str_const("232KbYciAe6ma2VCB6gQyofix8qQwyZd2WYVhpNx8SyR"),
                PROGRAM,
                1635600,
                include_bytes!("data/232KbYciAe6ma2VCB6gQyofix8qQwyZd2WYVhpNx8SyR.bin"),
            ),
            (
                Address::from_str_const("7KYAjKNhCtBg7EusKdmBmTMxffhEUGNYs9JzwhWA2h6a"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/7KYAjKNhCtBg7EusKdmBmTMxffhEUGNYs9JzwhWA2h6a.bin"),
            ),
            (
                Address::from_str_const("BgtzEYuDFzP2puRjvefKBNyuq5YBAbTPmS9CaQ6mh2kX"),
                TOKEN_PROGRAM,
                368687511025,
                include_bytes!("data/BgtzEYuDFzP2puRjvefKBNyuq5YBAbTPmS9CaQ6mh2kX.bin"),
            ),
            (
                Address::from_str_const("CRXvgCjV3RTmm3nu6gJr9SgJ3X7DBXarM8GNVTj4fCRX"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/CRXvgCjV3RTmm3nu6gJr9SgJ3X7DBXarM8GNVTj4fCRX.bin"),
            ),
            (
                Address::from_str_const("CxDPw3sYmxDCSvWDHW8z6sHUVvdJb76F2VXrbcWSsWpu"),
                TOKEN_PROGRAM,
                457463373,
                include_bytes!("data/CxDPw3sYmxDCSvWDHW8z6sHUVvdJb76F2VXrbcWSsWpu.bin"),
            ),
            (
                Address::from_str_const("J1W2ktnQq6pnRWZsubcGECwsy3VpHkdKAbGqMF2JuW5E"),
                TOKEN_PROGRAM,
                131171248,
                include_bytes!("data/J1W2ktnQq6pnRWZsubcGECwsy3VpHkdKAbGqMF2JuW5E.bin"),
            ),
            (
                Address::from_str_const("So11111111111111111111111111111111111111112"),
                TOKEN_PROGRAM,
                1946950029588,
                include_bytes!("data/So11111111111111111111111111111111111111112.bin"),
            ),
        ],
    },
    Fixture {
        name: "scale-amm-token-2022",
        slot: 484427208,
        epoch: 1121,
        unix_timestamp: 1797905129,
        accounts: &[
            (
                Address::from_str_const("DLYVeGh9KXbPPDvVJdmyEwERPRFJZn83wbUcAhe9Crcb"),
                PROGRAM,
                3159840,
                include_bytes!("data/DLYVeGh9KXbPPDvVJdmyEwERPRFJZn83wbUcAhe9Crcb.bin"),
            ),
            (
                Address::from_str_const("232KbYciAe6ma2VCB6gQyofix8qQwyZd2WYVhpNx8SyR"),
                PROGRAM,
                1635600,
                include_bytes!("data/232KbYciAe6ma2VCB6gQyofix8qQwyZd2WYVhpNx8SyR.bin"),
            ),
            (
                Address::from_str_const("6fVMGHMyQBTd3UjaHSqu3Js9voZzbCAAYnVCKod9NhG"),
                TOKEN_2022_PROGRAM,
                2039280,
                include_bytes!("data/6fVMGHMyQBTd3UjaHSqu3Js9voZzbCAAYnVCKod9NhG.bin"),
            ),
            (
                Address::from_str_const("AHYHmd1DjU7nUgNxTNhgjWgwuwTEVj3XZwiEFRchCjWj"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/AHYHmd1DjU7nUgNxTNhgjWgwuwTEVj3XZwiEFRchCjWj.bin"),
            ),
            (
                Address::from_str_const("CJ3EzhgkhoftNyany4SVKnep1w6Um6zUjVVEiUT4KqpE"),
                TOKEN_PROGRAM,
                2039280,
                include_bytes!("data/CJ3EzhgkhoftNyany4SVKnep1w6Um6zUjVVEiUT4KqpE.bin"),
            ),
            (
                Address::from_str_const("CRXvgCjV3RTmm3nu6gJr9SgJ3X7DBXarM8GNVTj4fCRX"),
                TOKEN_PROGRAM,
                1461600,
                include_bytes!("data/CRXvgCjV3RTmm3nu6gJr9SgJ3X7DBXarM8GNVTj4fCRX.bin"),
            ),
            (
                Address::from_str_const("UYoGJwBcrhj9x3CpcLcQAWb7NN539ApxLKujrYhpump"),
                TOKEN_2022_PROGRAM,
                3751440,
                include_bytes!("data/UYoGJwBcrhj9x3CpcLcQAWb7NN539ApxLKujrYhpump.bin"),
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
        let pool = ScaleAmmPool::at(fixture.pool(), &chain).unwrap();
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

/// **The platform's token account is shared**, the pool's other accounts
/// are not: what it holds moves no quote, and one that takes nothing stops
/// the pool opened before.
///
/// Red (none shared, the trait's default): each write of that one account
/// opened every pool of the program again.
#[test]
fn the_platforms_account_is_shared_and_what_it_holds_moves_no_quote() {
    let mut seen = Vec::new();
    for fixture in FIXTURES {
        let chain = fixture.chain();
        let clock = fixture.clock();
        let pool = ScaleAmmPool::at(fixture.pool(), &chain).unwrap();
        let input = pool.pair().quote.mint;
        let reads = pool.reads(&input, Walk::WIDEST, &chain);
        // The last it reads, after the pool's own beneficiaries.
        let platform = *reads.last().unwrap();
        seen.push(platform);
        for key in reads.iter().chain([&fixture.pool()]) {
            assert_eq!(pool.shared(key), *key == platform, "{}", fixture.name);
        }
        let with = |at: usize, bytes: &[u8]| {
            let mut chain = fixture.chain();
            let account = chain.0.get_mut(&platform).unwrap();
            let mut data = account.data.to_vec();
            data[at..at + bytes.len()].copy_from_slice(bytes);
            account.data = Arc::from(data);
            chain
        };
        let quote = |chain: &Chain| {
            pool.quote(&Query {
                accounts: chain,
                clock: &clock,
                input,
                amount: 1_000_000,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            })
        };
        assert!(quote(&chain).is_ok(), "{}", fixture.name);
        assert_eq!(quote(&with(64, &77_777u64.to_le_bytes())), quote(&chain));
        // A token account's state: frozen.
        assert!(matches!(quote(&with(108, &[2])), Err(Refusal::Inactive(_))));
    }
    // Wrapped SOL's, which nearly every pool of the program reads.
    let of_sol = Address::from_str_const("CJ3EzhgkhoftNyany4SVKnep1w6Um6zUjVVEiUT4KqpE");
    assert!(seen.contains(&of_sol));
}
