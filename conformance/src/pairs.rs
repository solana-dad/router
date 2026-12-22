//! **Which pool an address or a case means.** An account is a pool; a mint
//! names the pool a venue keeps for it; and an account that trades more
//! than one pair ([`Venue::pairs`]) is a pool a pair: a mint names the
//! pairs it is of, and a case holds the pairs whose two mints it holds.

use dad_venue::{Accounts, Address, Candidate, Held, Named, Role, Venue};

use crate::case::Case;

/// The pairs of the account `data` at `pool` that `takes` one of.
fn pairs(
    venue: &dyn Venue,
    pool: Address,
    data: &[u8],
    takes: impl Fn(&Named) -> bool,
) -> Vec<Candidate> {
    (0..venue.pairs(data))
        .filter(|pair| {
            venue
                .names_pair(Role::Pool, data, *pair)
                .is_some_and(|named| takes(&named))
        })
        .map(|pair| Candidate {
            pair,
            ..Candidate::account(pool)
        })
        .collect()
}

/// **What `address` may name for `venue`**: the account itself, the pool
/// the venue keeps for that mint, or the pairs of that mint in the pools
/// it knows. A pool it knows that is not held yet is named whole.
pub fn named_by(venue: &dyn Venue, address: &Address, accounts: &dyn Accounts) -> Vec<Candidate> {
    let mut found = vec![Candidate::account(*address)];
    found.extend(venue.derive(address));
    for pool in venue.known(address) {
        match accounts.get(&pool) {
            Held::Present(account) => found.extend(pairs(venue, pool, &account.data, |named| {
                named.mints.contains(address)
            })),
            _ => found.push(Candidate::account(pool)),
        }
    }
    found
}

/// **The pools of the account at `key` that the cases hold**: the account
/// where it is one pool, else each pair `held` says both mints of are.
pub fn held_of(
    venue: &dyn Venue,
    key: &Address,
    data: &[u8],
    held: impl Fn(&Address) -> bool,
) -> Vec<Candidate> {
    match venue.pairs(data) {
        1 => vec![Candidate::account(*key)],
        _ => pairs(venue, *key, data, |named| named.mints.iter().all(&held)),
    }
}

/// [`held_of`], of one case.
pub fn held_by(venue: &dyn Venue, case: &Case, key: &Address) -> Vec<Candidate> {
    case.accounts.get(key).map_or(Vec::new(), |account| {
        held_of(venue, key, &account.data, |mint| {
            case.accounts.contains_key(mint)
        })
    })
}
