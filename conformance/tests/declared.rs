//! **Every account of a program that a quote reads is declared.** A feed
//! follows the accounts of programs by what the modules declare
//! ([`Watch`](dad_venue::Watch)): one a pool reads and no row matches is
//! read once and never written again, and the pool is quoted on what it
//! held then.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dad_conformance::case::cases;
use dad_conformance::pairs::held_by;
use dad_conformance::proof::cases_dir;
use dad_conformance::route::public;
use dad_token::address::{is_token_program, SYSTEM_PROGRAM};
use dad_venue::{Account, Accounts, Address, Held, Role, Walk};

/// The owner of the sysvars.
const SYSVARS: Address = Address::from_str_const("Sysvar1111111111111111111111111111111111111");
/// Whose accounts no module declares.
const RUNTIME: [Address; 2] = [SYSTEM_PROGRAM, SYSVARS];

/// The programs of the stake pools, and the first byte of the lists of their
/// validators: rewritten whole, hundreds of kilobytes, over a thousand times
/// in the seconds an epoch starts in. A feed that followed them would fall
/// behind for every venue, so the module declares them to none.
const STAKE_POOLS: [Address; 3] = [
    dad_venue_stake_pool::program::PROGRAM,
    dad_venue_sanctum_single::PROGRAM,
    dad_venue_sanctum_multi::PROGRAM,
];
const LIST: u8 = 2;

struct Map(BTreeMap<Address, Account>, Vec<Address>);

impl Accounts for Map {
    fn get(&self, key: &Address) -> Held {
        match self.0.get(key) {
            Some(account) => Held::Present(account.clone()),
            None if self.1.contains(key) => Held::Absent,
            None => Held::NotHeld,
        }
    }
}

#[test]
fn an_account_a_quote_reads_is_one_a_module_declares() {
    let cases = cases(&cases_dir(), "").unwrap();
    let mut unseen = BTreeSet::new();
    let mut read = 0;
    for (name, case) in &cases {
        let held = Map(
            case.accounts
                .iter()
                .map(|(key, r)| {
                    (
                        *key,
                        Account {
                            data: Arc::from(r.data.clone()),
                            owner: r.owner,
                            lamports: r.lamports,
                        },
                    )
                })
                .collect(),
            case.absent.clone(),
        );
        for venue in public() {
            let info = venue.info();
            for (key, account) in &held.0 {
                if info.role(&account.owner, &account.data) != Some(Role::Pool) {
                    continue;
                }
                for at in held_by(venue, case, key) {
                    let Ok(pool) = venue.open(&at, &held) else {
                        continue;
                    };
                    let pair = pool.pair();
                    for input in [pair.base.mint, pair.quote.mint] {
                        for wanted in pool.reads(&input, Walk::WIDEST, &held) {
                            let Some(a) = held.0.get(&wanted) else {
                                continue;
                            };
                            // A token account's and a mint's writes come by
                            // the transactions that move them; what the
                            // runtime owns is read by address.
                            if is_token_program(&a.owner) || RUNTIME.contains(&a.owner) {
                                continue;
                            }
                            if STAKE_POOLS.contains(&a.owner) && a.data.first() == Some(&LIST) {
                                continue;
                            }
                            read += 1;
                            let declared = (public().iter())
                                .any(|v| v.info().role(&a.owner, &a.data).is_some());
                            if !declared {
                                unseen.insert(format!(
                                    "{} {wanted} (of {}, {} bytes, {:?}) in {name}",
                                    info.name,
                                    a.owner,
                                    a.data.len(),
                                    &a.data[..a.data.len().min(8)],
                                ));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(read > 0, "no case holds an account a quote reads");
    assert!(
        unseen.is_empty(),
        "accounts a quote reads and no `watch` matches:\n{}",
        unseen.into_iter().collect::<Vec<_>>().join("\n")
    );
}
