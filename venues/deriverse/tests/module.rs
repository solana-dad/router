//! The recorded SOL/USDC instrument: the accounts it derives, and the two
//! quotes the program pays on those bytes.

use std::collections::HashMap;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_venue::account::{Account, Accounts, Held};
use dad_venue::{Address, Candidate, Clock, Mode, Query, Refusal, Role, Venue, Walk};
use dad_venue_deriverse::accounts::{vault_of, Instrument};
use dad_venue_deriverse::program::PROGRAM;
use dad_venue_deriverse::MODULE;

struct Chain {
    held: HashMap<Address, Account>,
}

impl Accounts for Chain {
    fn get(&self, key: &Address) -> Held {
        self.held
            .get(key)
            .cloned()
            .map(Held::Present)
            .unwrap_or(Held::NotHeld)
    }
}

fn addr(name: &str) -> Address {
    name.parse().unwrap()
}

fn owned(bytes: &[u8]) -> Account {
    Account {
        data: Arc::from(bytes),
        owner: PROGRAM,
        lamports: 1,
    }
}

/// A token-state account whose vault field is `vault`.
fn state(vault: Address) -> Vec<u8> {
    let mut data = vec![0u8; 88];
    data[40..72].copy_from_slice(vault.as_ref());
    data
}

#[test]
fn the_recorded_market_holds_its_spot() {
    let raw = include_bytes!("data/instr.bin").as_slice();
    let instrument = Instrument::decode(raw).expect("instrument");
    let market = addr("8Wk2L1yDovBJifCN1o86X7g7pDcqLau39m6tEsJ9Sheh");
    assert_eq!(
        instrument.lines,
        addr("5163SrbBvsKPQz86yfSGXLnPqu83X6bAQD1Gy7AA4n3")
    );
    assert_eq!(
        instrument.bid_orders,
        addr("BaojxUEuwerwQHQRBtTpuuMUreboaxymjyySPsdoJkYc")
    );
    assert_eq!(
        instrument.ask_orders,
        addr("DUSwtK7JwPbCbRpUmKZsDmuaZasGVnvX5VJpgR8yHKKY")
    );
    assert_eq!(
        instrument.bids_tree,
        addr("3vCToKSjuzX3dZ48hert2LsCTRyfDS6Cf7fXULfxsoPy")
    );
    assert_eq!(
        instrument.asks_tree,
        addr("5HrX1UJLHQEBy3r5MTFNqEEw5sdQ3Fq4Sjq1JCmFgYWA")
    );
    assert_eq!(
        instrument.clients,
        addr("HfJ9RgUGSrcsx1ctERFUUkHaMeeNr4a6vB7QQDFBKFwJ")
    );
    assert_eq!(
        instrument.maps,
        addr("9zeBhQkMGmvko7CyPcYg3TUmfneES329dTYtMGs3wx6j")
    );
    let asset_vault = addr("CJ1fhvsz9FwFM54JyXpNvAj6dvxtiRQjMhYmG1aQVVX8");
    let crncy_vault = addr("EPUHjseXG3izk3MVUJ1PcyWT9xeBhtAnq8gUpq3j8Uni");

    let base = addr("So11111111111111111111111111111111111111112");
    let quote = addr("EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v");
    let asset_state = state(asset_vault);
    let crncy_state = state(crncy_vault);
    assert_eq!(vault_of(&asset_state), Some(asset_vault));
    let mut held = HashMap::new();
    held.insert(market, owned(raw));
    held.insert(instrument.lines, owned(include_bytes!("data/lines.bin")));
    held.insert(
        instrument.bid_orders,
        owned(include_bytes!("data/bid_orders.bin")),
    );
    held.insert(
        instrument.ask_orders,
        owned(include_bytes!("data/ask_orders.bin")),
    );
    held.insert(instrument.asset_state, owned(&asset_state));
    held.insert(instrument.crncy_state, owned(&crncy_state));
    for mint in [base, quote] {
        held.insert(
            mint,
            Account {
                data: Arc::from([0u8; 82].as_slice()),
                owner: TOKEN_PROGRAM,
                lamports: 1,
            },
        );
    }
    // Not opened before the maps a swap reads are held (read from the node:
    // no feed streams them): a build would count them as an account nobody
    // holds, a 776 KB account at 1 KiB.
    let without = Chain { held: held.clone() };
    assert!(matches!(
        MODULE.open(&Candidate::account(market), &without),
        Err(Refusal::NotHeld(key)) if key == instrument.maps
    ));
    let mut maps = vec![0u8; 64];
    maps[..8].copy_from_slice(&[10, 0, 0, 0, 1, 0, 0, 0]);
    held.insert(instrument.maps, owned(&maps));
    let chain = Chain { held };
    let pool = MODULE
        .open(&Candidate::account(market), &chain)
        .unwrap_or_else(|why| panic!("{why}"));
    let clock = Clock {
        slot: 478_815_383,
        unix_timestamp: 1,
        epoch: 1108,
    };
    let ask = |input, amount| {
        pool.quote(&Query {
            accounts: &chain,
            clock: &clock,
            input,
            amount,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        })
        .map(|quoted| quoted.amount)
    };
    assert_eq!(ask(base, 1_000_000_000).unwrap(), 59_289_755);
    assert_eq!(ask(quote, 10_000_000).unwrap(), 168_593_812);
}

/// **Every account a quote reads is the module's, with its role**: the
/// instrument a pool; its lines and its bid and ask orders arrays; a
/// token's state another account of it. Watched, the feed's writes of them
/// are held from the first; unwatched, a pool missed them until a request
/// for its coins read them.
#[test]
fn every_account_a_quote_reads_is_watched() {
    let info = MODULE.info();
    let role = |bytes: &[u8]| info.role(&PROGRAM, bytes);
    assert_eq!(role(include_bytes!("data/instr.bin")), Some(Role::Pool));
    assert_eq!(role(include_bytes!("data/lines.bin")), Some(Role::Array));
    assert_eq!(
        role(include_bytes!("data/bid_orders.bin")),
        Some(Role::Array)
    );
    assert_eq!(
        role(include_bytes!("data/ask_orders.bin")),
        Some(Role::Array)
    );
    let mut token_state = state(addr("EPUHjseXG3izk3MVUJ1PcyWT9xeBhtAnq8gUpq3j8Uni"));
    token_state[..8].copy_from_slice(&[4, 0, 0, 0, 1, 0, 0, 0]);
    assert_eq!(role(&token_state), Some(Role::Other));
    // What the program owns of other kinds is not: the clients, and the
    // maps a swap reads, whose bytes no quote reads, read from the node
    // when a pool opens and never streamed (776 to 803 KB rewritten twice a
    // second: red, the maps watched).
    assert_eq!(role(&[12, 0, 0, 0, 1, 0, 0, 0, 0, 0]), None);
    assert_eq!(role(&[10, 0, 0, 0, 1, 0, 0, 0, 0, 0]), None);
}
