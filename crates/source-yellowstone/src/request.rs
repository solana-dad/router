//! **What the feed writes**: the subscription, fitted to what the provider
//! takes, and a ping. Two messages of the protocol, `SubscribeRequest`
//! with its filters or with a ping alone.

use std::collections::HashSet;

use dad_source::{OwnerFilter, Want};
use dad_venue::Address;

use crate::proto::Out;

/// The `Clock` sysvar, first of the keys kept.
pub const CLOCK: Address = Address::from_str_const("SysvarC1ock11111111111111111111111111111111");
/// The `Rent` sysvar, kept with the clock.
pub const RENT: Address = Address::from_str_const("SysvarRent111111111111111111111111111111111");

/// A subscription fitted to what the provider takes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fit {
    /// The keys subscribed by address, by rank.
    pub keys: Vec<Address>,
    /// The keys asked for and left out, over the limit: nothing streams
    /// them, and the router is told which were taken.
    pub left_out: Vec<Address>,
    /// The owner filters subscribed.
    pub owners: Vec<OwnerFilter>,
    /// Whether the filters asked for were over the limit and merged: one
    /// filter an owner, with no bytes, or one filter of every owner.
    pub merged: bool,
    /// The programs whose transactions are asked for.
    pub programs: Vec<Address>,
}

/// The rank of a key, lower first: the sysvars the router reads time
/// and rent from, then the programs whose transactions it follows, then
/// the rest in the order the router asked for them.
fn rank(key: &Address, want: &Want) -> u8 {
    if *key == CLOCK || *key == RENT {
        0
    } else if want.programs.contains(key) {
        1
    } else {
        2
    }
}

/// **Fits `want` to a provider** that takes `keys_most` keys and
/// `owners_most` owner filters a subscription, leaving out `too_large`,
/// the accounts over its message limit, which are read from the node.
///
/// Keys past the limit are not cut in silence: they are ranked, the
/// first kept, the rest listed in [`Fit::left_out`]. Owner filters past
/// the limit are merged, one an owner with no bytes, and if the owners
/// are still too many, one filter of all of them: the store drops what no
/// module claims. A key asked twice is asked once.
pub fn fit(want: &Want, keys_most: u32, owners_most: u32, too_large: &[Address]) -> Fit {
    let mut keys: Vec<Address> = Vec::with_capacity(want.keys.len());
    let mut asked: HashSet<&Address> = too_large.iter().collect();
    for key in &want.keys {
        if asked.insert(key) {
            keys.push(*key);
        }
    }
    // A stable sort: within a rank, the router's order.
    keys.sort_by_key(|k| rank(k, want));
    let most = usize::try_from(keys_most).unwrap_or(usize::MAX);
    let left_out = if keys.len() > most {
        keys.split_off(most)
    } else {
        Vec::new()
    };

    let mut owners: Vec<OwnerFilter> = Vec::with_capacity(want.owners.len());
    for f in &want.owners {
        if !owners.contains(f) {
            owners.push(f.clone());
        }
    }
    let most = usize::try_from(owners_most.max(1)).unwrap_or(usize::MAX);
    let merged = owners.len() > most;
    if merged {
        let mut each: Vec<OwnerFilter> = Vec::new();
        for f in &owners {
            if !each.iter().any(|e| e.owner == f.owner) {
                each.push(OwnerFilter {
                    owner: f.owner,
                    prefix: Vec::new(),
                    len: None,
                    at: None,
                });
            }
        }
        owners = each;
    }
    let mut programs: Vec<Address> = Vec::with_capacity(want.programs.len());
    for p in &want.programs {
        if !programs.contains(p) {
            programs.push(*p);
        }
    }
    Fit {
        keys,
        left_out,
        owners,
        merged,
        programs,
    }
}

impl Fit {
    /// How many owner filters the request has: one of all the owners
    /// where they are still over `owners_most` after merging.
    pub fn owner_filters(&self, owners_most: u32) -> usize {
        if self.owners.len() > usize::try_from(owners_most.max(1)).unwrap_or(usize::MAX) {
            1
        } else {
            self.owners.len()
        }
    }
}

/// A map entry `name -> message`, field `number` of the request.
fn entry(out: &mut Out, number: u32, name: &str, f: impl FnOnce(&mut Out)) {
    out.message(number, |e| {
        e.bytes(1, name.as_bytes());
        e.message(2, f);
    });
}

fn text(a: &Address) -> String {
    a.to_string()
}

/// What the name of the filter of accounts by key begins with; the
/// number of the want follows ([`keys_filter`]).
pub const KEYS: &str = "keys";

/// **The name of the filter of accounts by key** of the subscription
/// numbered `number`: a provider writes on each update the names of the
/// filters that matched it, so an update that carries this name was made
/// by this subscription, applied, and by no earlier one.
pub fn keys_filter(number: u64) -> String {
    format!("{KEYS}{number}")
}

/// **The number in a filter's name**, where it is the name of a filter of
/// accounts by key ([`keys_filter`]).
pub fn keys_number(name: &[u8]) -> Option<u64> {
    let digits = name.strip_prefix(KEYS.as_bytes())?;
    if digits.is_empty() || digits.len() > 20 || !digits.iter().all(u8::is_ascii_digit) {
        return None;
    }
    digits.iter().try_fold(0u64, |n, d| {
        n.checked_mul(10)?.checked_add(u64::from(d - b'0'))
    })
}

/// **The subscription** numbered `number`, as `SubscribeRequest` bytes:
/// at `processed`, accounts by owner (each filter its leading bytes and
/// length) and by key (the filter named with the number,
/// [`keys_filter`]), the successful transactions that are not votes and
/// name one of the programs where `transactions`, slots of every status,
/// and block meta where `block_meta`.
pub fn subscribe(
    fit: &Fit,
    number: u64,
    owners_most: u32,
    transactions: bool,
    block_meta: bool,
) -> Vec<u8> {
    let mut out = Out::new();
    if fit.owner_filters(owners_most) < fit.owners.len() {
        entry(&mut out, 1, "owners", |f| {
            for o in &fit.owners {
                f.bytes(3, text(&o.owner).as_bytes());
            }
        });
    } else {
        for (i, o) in fit.owners.iter().enumerate() {
            entry(&mut out, 1, &format!("owner{i}"), |f| {
                f.bytes(3, text(&o.owner).as_bytes());
                if !o.prefix.is_empty() {
                    // memcmp at 0 of the leading bytes.
                    f.message(4, |m| {
                        m.message(1, |c| {
                            c.varint(1, 0);
                            c.bytes(2, &o.prefix);
                        })
                    });
                }
                if let Some(len) = o.len {
                    f.message(4, |m| m.varint(2, u64::from(len)));
                }
                if let Some((at, bytes)) = &o.at {
                    // memcmp at `at` of the 32 bytes.
                    f.message(4, |m| {
                        m.message(1, |c| {
                            c.varint(1, u64::from(*at));
                            c.bytes(2, bytes);
                        })
                    });
                }
            });
        }
    }
    if !fit.keys.is_empty() {
        entry(&mut out, 1, &keys_filter(number), |f| {
            for k in &fit.keys {
                f.bytes(2, text(k).as_bytes());
            }
        });
    }
    // Slots of every status: not by commitment, and between them.
    entry(&mut out, 2, "slots", |f| {
        f.varint(1, 0);
        f.varint(2, 1);
    });
    if transactions && !fit.programs.is_empty() {
        entry(&mut out, 3, "programs", |f| {
            f.varint(1, 0);
            f.varint(2, 0);
            for p in &fit.programs {
                f.bytes(3, text(p).as_bytes());
            }
        });
    }
    if block_meta {
        entry(&mut out, 5, "meta", |_| {});
    }
    // At `processed`, said: the field has presence.
    out.varint(6, 0);
    out.buf
}

/// **A client's ping**, `SubscribeRequest` with its ping alone.
pub fn ping(id: i32) -> Vec<u8> {
    let mut out = Out::new();
    out.message(9, |p| p.varint(1, id as u64));
    out.buf
}
