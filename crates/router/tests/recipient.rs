//! **Another recipient is a wallet.** `destinationTokenAccount` (alias
//! `recipient`) names the wallet the output goes to: the route delivers
//! into that wallet's associated account of the output mint. A token
//! account named there (what the field means at other routers) would
//! receive the output into an associated account of its own: out of the
//! wallet's reach (an associated account's is recovered only by the
//! associated token program's `RecoverNested`, another's not at all).
//!
//! So a build that names another recipient reads that account, in the
//! wallet's one call where there is one, else alone, and refuses an
//! account of a token program, 400 `bad_recipient`; a multisig of a token
//! program is a wallet (it signs for its own accounts). Where the node
//! does not answer that read, the build is refused 503 `rpc`, never built
//! blind.

mod world;

use std::sync::atomic::Ordering;

use dad_api::parse::Refused;
use dad_api::Code;
use dad_router::build::Building;
use dad_testkit::accounts::{account, address, token_account, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_token::address::{SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{Account, Address};
use serde_json::{json, Value};
use world::*;

/// The address a request names as its recipient.
const NAMED: Address = address("recipient named");

fn x() -> Address {
    coin("recipient x")
}

/// A router holding the coin's canonical pool; the node holds `named` at
/// [`NAMED`] (`None`: nothing there).
fn world_of(named: Option<Account>) -> World {
    let pool = VaultsSpec::canonical(x(), [1_000 * E9, 1_000 * E9]);
    let mut more = Chain::new();
    if let Some(named) = named {
        more.put(NAMED, named);
    }
    let w = world(kit(), vec![pool], &more);
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": x().to_string(),
        "amount": "1000000000",
    }));
    block_on(w.router.quote_request(&asked)).expect("served");
    assert!(w.settled(&asked), "what the quote reads behind it landed");
    w
}

/// A pair build of SOL for the coin, paid to [`NAMED`], with `more`.
fn build(w: &World, more: Value) -> Result<Building, Refused> {
    let mut body = json!({
        "userPublicKey": WALLET.to_string(),
        "inputMint": SOL.to_string(),
        "outputMint": x().to_string(),
        "amount": "1000000000",
        "destinationTokenAccount": NAMED.to_string(),
    });
    if let Value::Object(fields) = more {
        for (k, v) in fields {
            body[k] = v;
        }
    }
    block_on(w.router.build(&w.build_ask(body).expect("reads")))
}

/// `wallet`'s associated account of the coin.
fn ata_of(wallet: &Address) -> Address {
    dad_token::pda::ata(wallet, &TOKEN_PROGRAM, &x()).unwrap()
}

/// Whether `building` names `account` anywhere.
fn names(building: &Building, account: &Address) -> bool {
    building
        .built
        .instructions
        .iter()
        .any(|ix| ix.accounts.iter().any(|m| m.pubkey == *account))
}

/// The trader's accounts, said, so that the build reads nothing of the
/// trader's.
fn said() -> Value {
    json!({ "userAccounts": {
        dad_token::pda::ata(&WALLET, &TOKEN_PROGRAM, &SOL).unwrap().to_string(): "absent",
        ata_of(&WALLET).to_string(): "exists",
    }})
}

/// A Token-2022 token account with one extension: 165 bytes, the byte
/// that says "account", and an extension.
fn extended_account() -> Account {
    let base = token_account(&x(), &WALLET, 5, &TOKEN_2022_PROGRAM);
    let mut d = base.data.to_vec();
    d.push(2);
    d.extend_from_slice(&[7, 0, 0, 0]);
    account(TOKEN_2022_PROGRAM, d, base.lamports)
}

/// **A token account named as the recipient is refused**: the wallet's
/// own token account of the coin (what another router's field takes), an
/// extended Token-2022 account, a mint: 400 `bad_recipient`, whether the
/// build reads the trader's accounts or is told them.
///
/// Red (the account named is never read): built, paying the coin into
/// the associated account the token account would own.
#[test]
fn a_token_account_named_as_the_recipient_is_refused() {
    let mut mint = vec![0u8; 82];
    mint[45] = 1;
    for (what, named) in [
        (
            "the wallet's own token account",
            token_account(&x(), &WALLET, 5, &TOKEN_PROGRAM),
        ),
        ("a Token-2022 account", extended_account()),
        ("a mint", account(TOKEN_PROGRAM, mint.clone(), 1_461_600)),
    ] {
        let w = world_of(Some(named));
        for more in [json!({}), said()] {
            match build(&w, more.clone()) {
                Err(refused) => {
                    assert_eq!(refused.code, Code::BadRecipient, "{what} {more}");
                    assert_eq!(refused.code.status(), 400);
                }
                Ok(built) => panic!(
                    "{what} {more}: built, the coin paid into {} (the account it would own: {})",
                    ata_of(&NAMED),
                    names(&built, &ata_of(&NAMED)),
                ),
            }
        }
        w.router.stop();
    }
}

/// **A wallet named as the recipient is paid**: one never seen, one of
/// lamports, and a multisig of a token program, which signs for its own
/// accounts; the route pays the coin into the recipient's associated
/// account. The recipient is read in the wallet's one call, or alone
/// where the trader's accounts are said.
#[test]
fn a_wallet_named_as_the_recipient_is_paid() {
    for (what, named) in [
        ("a wallet never seen", None),
        (
            "a wallet of lamports",
            Some(account(SYSTEM_PROGRAM, Vec::new(), E9)),
        ),
        (
            "a multisig",
            Some(account(TOKEN_PROGRAM, vec![1; 355], 3_361_680)),
        ),
    ] {
        let w = world_of(named);
        for more in [json!({}), said()] {
            let before = w.node.calls().len();
            let built = build(&w, more.clone()).unwrap_or_else(|r| panic!("{what} {more}: {r:?}"));
            assert!(
                names(&built, &ata_of(&NAMED)),
                "{what} {more}: paid to its account"
            );
            let calls = w.node.calls();
            assert_eq!(calls.len(), before + 1, "{what} {more}: one call {calls:?}");
            assert!(calls[before].contains(&NAMED), "{what} {more}: {calls:?}");
            assert_eq!(built.reads, 1, "{what} {more}");
        }
        w.router.stop();
    }
}

/// **The trader paid, nothing more is read**: with no other recipient,
/// the build reads the trader's accounts alone, as before.
#[test]
fn the_trader_paid_reads_no_recipient() {
    let w = world_of(None);
    let before = w.node.calls().len();
    let built = build(&w, json!({ "destinationTokenAccount": WALLET.to_string() })).expect("built");
    assert!(names(&built, &ata_of(&WALLET)));
    let calls = w.node.calls();
    assert_eq!(calls.len(), before + 1, "{calls:?}");
    assert!(!calls[before].contains(&NAMED));
    // Told the trader's accounts: no read at all.
    let before = w.node.calls().len();
    let mut told = said();
    told["destinationTokenAccount"] = json!(WALLET.to_string());
    let built = build(&w, told).expect("built");
    assert_eq!(built.reads, 0);
    assert_eq!(w.node.calls().len(), before);
    w.router.stop();
}

/// **A recipient the node does not read is not paid blind**: the node
/// fails every read; the build naming another recipient is refused 503
/// `rpc`, whether or not the trader's accounts are said.
///
/// Red: built, the recipient never read.
#[test]
fn a_recipient_the_node_does_not_read_is_not_paid_blind() {
    let w = world_of(Some(token_account(&x(), &WALLET, 5, &TOKEN_PROGRAM)));
    w.node.fail.store(true, Ordering::Relaxed);
    for more in [json!({}), said()] {
        let refused = build(&w, more.clone())
            .err()
            .unwrap_or_else(|| panic!("{more}: built"));
        assert_eq!(refused.code, Code::Rpc, "{more}");
        assert_eq!(refused.code.status(), 503);
    }
    w.router.stop();
}
