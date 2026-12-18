//! **The integrator's `feeAccount` is a wallet.** A token fee goes to the
//! fee wallet's associated account of the fee's mint. A token account
//! named there (what the field means at Jupiter) would be paid into an
//! associated account it owns: out of reach, for good where the token
//! account is a program's. Where the build reads the wallet, the fee
//! wallet is read in the same call, and a token account is declined
//! `platform_fee`; a wallet, a multisig or an address never seen is paid.

mod world;

use dad_api::Code;
use dad_testkit::accounts::{account, address, token_account, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_token::address::{SYSTEM_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{Account, Address};
use serde_json::json;
use world::*;

const FEE: Address = address("fee account named");

fn x() -> Address {
    coin("fee wallet x")
}

fn world_of(named: Option<Account>) -> World {
    let pool = VaultsSpec::canonical(x(), [1_000 * E9, 1_000 * E9]);
    let mut more = Chain::new();
    if let Some(named) = named {
        more.put(FEE, named);
    }
    let w = world(kit(), vec![pool], &more);
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": x().to_string(),
        "amount": "1000000000",
    }));
    block_on(w.router.quote_request(&asked)).expect("served");
    assert!(w.settled(&asked));
    w
}

fn build(w: &World) -> Result<dad_router::build::Building, dad_api::parse::Refused> {
    let ask = w
        .build_ask(json!({
            "userPublicKey": WALLET.to_string(),
            "inputMint": SOL.to_string(),
            "outputMint": x().to_string(),
            "amount": "1000000000",
            "feeAccount": FEE.to_string(),
            "feeBps": 50,
            "feeOnInput": false,
        }))
        .expect("reads");
    block_on(w.router.build(&ask))
}

/// Red (the fee wallet never read): built, the fee paid into the
/// associated account the token account owns.
#[test]
fn a_token_account_named_as_the_fee_wallet_is_declined() {
    let w = world_of(Some(token_account(&x(), &WALLET, 5, &TOKEN_PROGRAM)));
    match build(&w) {
        Err(refused) => {
            assert_eq!(refused.code, Code::PlatformFee);
            assert_eq!(refused.code.status(), 400);
        }
        Ok(_) => panic!("built: the fee paid into the token account's own associated account"),
    }
    w.router.stop();
}

#[test]
fn a_wallet_named_as_the_fee_wallet_is_paid() {
    let paid = dad_token::pda::ata(&FEE, &TOKEN_PROGRAM, &x()).unwrap();
    for named in [
        None,
        Some(account(SYSTEM_PROGRAM, Vec::new(), E9)),
        Some(account(TOKEN_PROGRAM, vec![1; 355], 3_361_680)),
    ] {
        let w = world_of(named.clone());
        let before = w.node.calls().len();
        let built = build(&w).unwrap_or_else(|r| panic!("{named:?}: {r:?}"));
        assert!(built
            .built
            .instructions
            .iter()
            .any(|ix| ix.accounts.iter().any(|m| m.pubkey == paid)));
        let calls = w.node.calls();
        assert_eq!(calls.len(), before + 1, "one call: {calls:?}");
        assert!(calls[before].contains(&FEE));
        w.router.stop();
    }
}
