//! **A caller's own legs, encoded**: `dad_assembler::encode_swap` writes
//! the `swap` instruction of routes a caller of the router built for its
//! own transactions to the byte of what an earlier encoder of the same
//! instruction wrote for them (`tests/data/encode`), from the config of
//! the deploy that ran them: the same account table, steps, patches, rates
//! and claims. Each leg's venue is the number its module declares, which
//! is the number of its row in that config.

use std::path::Path;

use dad_assembler::{
    encode_swap, Deploy, End, Intermediate, Spend, SwapConfig, SwapLeg, SwapRoute,
};
use dad_conformance::route::public;
use dad_conformance::rpc::unbase64;
use dad_venue::{AccountMeta, Address, Instruction, VenueId};
use serde_json::Value;

fn key(value: &Value) -> Address {
    value.as_str().unwrap().parse().unwrap()
}

fn number(value: &Value) -> u64 {
    value.as_u64().unwrap()
}

fn metas(value: &Value) -> Vec<AccountMeta> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|meta| AccountMeta {
            pubkey: key(&meta[0]),
            is_signer: meta[1].as_bool().unwrap(),
            is_writable: meta[2].as_bool().unwrap(),
        })
        .collect()
}

/// The number of the public module whose program `program` is.
fn venue_of(program: &Address) -> VenueId {
    public()
        .iter()
        .map(|venue| venue.info())
        .find(|info| info.program == *program)
        .unwrap_or_else(|| panic!("no public module runs {program}"))
        .id
}

#[test]
fn a_callers_legs_encode_to_the_bytes_its_own_encoder_wrote() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/encode/routes.json");
    let file: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
    let deploy = Deploy {
        program: key(&file["program"]),
        config: key(&file["config"]),
        config_data: unbase64(file["config_data"].as_str().unwrap()).unwrap(),
        program_bytes: 0,
    };
    let config = SwapConfig::read(&deploy).unwrap();
    let routes = file["routes"].as_array().unwrap();
    assert_eq!(routes.len(), 32);
    for (at, route) in routes.iter().enumerate() {
        let payer = key(&route["payer"]);
        let legs = route["legs"].as_array().unwrap();
        let accounts: Vec<Vec<AccountMeta>> =
            legs.iter().map(|leg| metas(&leg["accounts"])).collect();
        let mut wire: Vec<SwapLeg<'_>> = legs
            .iter()
            .zip(&accounts)
            .map(|(leg, accounts)| {
                let program = key(&leg["program"]);
                SwapLeg {
                    venue: venue_of(&program),
                    program,
                    accounts,
                    data: unbase64(leg["data"].as_str().unwrap()).unwrap().into(),
                    amount_in_at: leg["amount_in_at"].as_u64().map(|at| at as u16),
                    amount_in_mask: None,
                    amount_in_divisor: None,
                    source: key(&leg["source"]),
                    destination: key(&leg["destination"]),
                    amount_in: number(&leg["amount_in"]),
                    amount_out: number(&leg["amount_out"]),
                    rent_in_swap: number(&leg["rent"]),
                }
            })
            .collect();
        // The room the caller gave the payer is rent a leg takes inside the
        // instruction: none of these legs pays native SOL.
        assert!(wire
            .iter()
            .all(|leg| leg.destination != payer && leg.source != payer));
        wire[0].rent_in_swap += number(&route["allowance"]);
        let (lo, hi) = (
            route["source_box"][0].as_i64().unwrap(),
            route["source_box"][1].as_i64().unwrap(),
        );
        let amount_in = number(&route["amount_in"]);
        assert_eq!((lo, hi), (-(amount_in as i64), -(amount_in as i64)));
        let intermediates: Vec<Intermediate> = route["intermediates"]
            .as_array()
            .unwrap()
            .iter()
            .map(|middle| {
                Intermediate::ata(
                    &payer,
                    &key(&middle[0]),
                    &key(&middle[1]),
                    middle[2].as_bool().unwrap(),
                )
                .unwrap()
            })
            .collect();
        let end = |value: &Value| End {
            mint: key(&value[0]),
            token_program: key(&value[1]),
            mint_data: None,
        };
        let ours = encode_swap(
            &config,
            &SwapRoute {
                payer,
                recipient: key(&route["recipient"]),
                input: end(&route["input"]),
                output: end(&route["output"]),
                spend: Spend::Exactly(amount_in),
                min_out: number(&route["min_out"]),
                slippage_bps: number(&route["slippage_bps"]) as u32,
                strict: false,
                fee: None,
                intermediates: &intermediates,
            },
            &mut wire,
        )
        .unwrap_or_else(|declined| panic!("route {at}: {declined}"));
        let theirs = Instruction {
            program_id: deploy.program,
            accounts: metas(&route["swap"]["accounts"]),
            data: unbase64(route["swap"]["data"].as_str().unwrap()).unwrap(),
        };
        assert_eq!(ours, theirs, "route {at}");
    }
}
