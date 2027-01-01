//! **A curve that migrated**, as the chain holds it: the coin is bought and
//! sold at once.
//!
//! - One under its platform's own config, whichever of the curve and the pool
//!   it moved to the index reads first. The config is the platform's choice,
//!   and the candidates its module gives of the coin
//!   ([`dad_venue::Venue::successors`]) are under three others: the curve
//!   names its pool ([`dad_venue::Pool::successor`]).
//! - One whose pool was listed before, and holds shares of vaults that every
//!   pool of their mint shares: what it holds its module says
//!   ([`dad_venue::Pool::reserves`]).

#![forbid(unsafe_code)]

use std::sync::Arc;

use dad_budget::Ledger;
use dad_cold::memory::{MemoryDirectory, PART as NOTES};
use dad_index::{Index, IndexFollower, IndexSettings, Look};
use dad_ingest::{AccountWrite, Follower, SlotSeen, SlotStatus, WriteOrder, Writer};
use dad_search::guard::Limits;
use dad_search::market::Market;
use dad_search::route::{self, Answer, Ask, Buildable, NoAnswer, Route, Scratch, Shape, VenueSet};
use dad_store::{Got, Origin, Store};
use dad_testkit::accounts::{account, Chain, Mint};
use dad_token::address::{CLOCK_SYSVAR, WRAPPED_SOL_MINT};
use dad_venue::{Accounts, Address, Candidate, Held, Mode, Registry, Role};

const SYSVAR: Address = Address::from_str_const("Sysvar1111111111111111111111111111111111111");

/// The recorded accounts: the curve first, and where each of the rest is.
struct Recorded {
    chain: Chain,
    /// When they were read.
    slot: u64,
    unix: i64,
    curve: Address,
    coin: Address,
    quote: Address,
    /// The pool it moved to, and what the pool reads.
    pool: Vec<Address>,
}

/// A curve under a config of its platform's.
fn configured() -> Recorded {
    let (chain, keys) = accounts(include_str!("data/graduated.txt"));
    Recorded {
        chain,
        slot: 488_678_930,
        unix: 1_798_823_000,
        curve: keys[0],
        coin: keys[5],
        quote: WRAPPED_SOL_MINT,
        pool: keys[6..].to_vec(),
    }
}

/// A curve paid in a token, moved into a pool of shares.
fn shared() -> Recorded {
    let (chain, keys) = accounts(include_str!("data/graduated-shares.txt"));
    Recorded {
        chain,
        slot: 488_747_460,
        unix: 1_798_839_871,
        curve: keys[0],
        coin: keys[4],
        quote: keys[3],
        pool: keys[5..].to_vec(),
    }
}

fn accounts(recorded: &str) -> (Chain, Vec<Address>) {
    let mut chain = Chain::new();
    let mut keys = Vec::new();
    for line in recorded.lines() {
        if line.starts_with('#') {
            continue;
        }
        let mut part = line.split(' ');
        let mut next = || part.next().unwrap();
        let (key, owner): (Address, Address) = (next().parse().unwrap(), next().parse().unwrap());
        let (lamports, hex) = (next().parse().unwrap(), next());
        let data = (0..hex.len())
            .step_by(2)
            .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
            .collect();
        chain.put(key, account(owner, data, lamports));
        keys.push(key);
    }
    chain.put(WRAPPED_SOL_MINT, Mint::spl(9).account());
    (chain, keys)
}

fn put(
    w: &mut Writer<'_>,
    f: &mut IndexFollower,
    chain: &Chain,
    keys: &[Address],
    slot: u64,
    origin: Origin,
) {
    for key in keys {
        let (owner, lamports, data) = match Accounts::get(chain, key) {
            Held::Present(a) => (a.owner, a.lamports, a.data),
            _ => (Address::default(), 0, Vec::new().into()),
        };
        let write = AccountWrite {
            key: *key,
            owner,
            lamports,
            data,
            slot,
            order: WriteOrder::UNKNOWN,
            cause: None,
        };
        let role = f.role(&write);
        let put = w.put(write.clone(), role, origin);
        f.written(w, &put, &write);
    }
}

fn boundary(w: &mut Writer<'_>, f: &mut IndexFollower, slot: u64, unix: i64) {
    let mut bytes = vec![0u8; 40];
    bytes[..8].copy_from_slice(&slot.to_le_bytes());
    bytes[16..24].copy_from_slice(&(slot / 432_000).to_le_bytes());
    bytes[32..40].copy_from_slice(&unix.to_le_bytes());
    let mut sysvars = Chain::new();
    sysvars.put(CLOCK_SYSVAR, account(SYSVAR, bytes, 1));
    put(w, f, &sysvars, &[CLOCK_SYSVAR], slot, Origin::Feed);
    w.slot(&SlotSeen {
        slot,
        parent: None,
        status: SlotStatus::Processed,
    });
    f.boundary(w);
}

/// A build that takes every route.
struct Builds;

impl Buildable for Builds {
    fn shape(&self, _routes: &[Route], _ask: &Ask) -> Result<Shape, &'static str> {
        Ok(Shape {
            keys: 20,
            compute_units: 100_000,
            loaded_bytes: 10_000,
            wire_bytes: 600,
            spend: None,
        })
    }
}

#[expect(clippy::result_large_err, reason = "the search's own answer")]
fn quote(index: &Index, input: Address, output: Address, amount: u64) -> Result<Answer, NoAnswer> {
    let ask = Ask {
        input,
        output,
        amount,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        max_steps: 1,
        venues: VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: Limits::DEFAULT,
        work: 1_024,
        until: None,
        sample_deep: false,
    };
    route::quote(index, &Builds, &ask, None, &mut Scratch::new())
}

/// The coin of `r`, as an index serves it once a request looked for it and
/// what it asked for was read: bought for 0.01 of the quote's nine decimals
/// and sold. `held_before` has the pool listed before the curve is read.
/// Whether the pair migrates, and the two answers.
fn asked(
    r: &Recorded,
    registry: Registry,
    held_before: bool,
) -> (bool, [Result<Answer, NoAnswer>; 2]) {
    let specs: Vec<_> = dad_store::PARTS
        .iter()
        .chain(&dad_index::PARTS)
        .copied()
        .collect();
    let ledger = Arc::new(Ledger::new(None, &specs).unwrap().0);
    let (notes, ids) = Ledger::new(None, &[NOTES]).unwrap();
    let notes = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
    let store = Arc::new(Store::new(ledger.clone(), &[], 4));
    let settings = IndexSettings {
        hubs: vec![r.quote],
        ..IndexSettings::default()
    };
    let index = Index::new(Arc::new(registry), store.clone(), ledger, notes, &settings);
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut keys = vec![r.quote];
    if held_before {
        keys.push(r.coin);
        keys.extend(&r.pool);
    }
    put(&mut w, &mut f, &r.chain, &keys, r.slot, Origin::Feed);
    boundary(&mut w, &mut f, r.slot, r.unix);

    // A request's look, and the rounds of reads it asks for.
    let mut look = Look::new();
    index.look(&[r.coin, r.quote], &mut look);
    let mut asked = look.fetch().to_vec();
    if let Some(work) = look.work(&index) {
        work(&mut w, &mut f);
    }
    boundary(&mut w, &mut f, r.slot + 1, r.unix);
    for slot in r.slot + 2..r.slot + 14 {
        put(&mut w, &mut f, &r.chain, &asked, slot, Origin::Read);
        boundary(&mut w, &mut f, slot, r.unix);
        index.fetch(&mut asked);
        // What a quote lacks it says, and the request reads it.
        if let Err(NoAnswer::Fetching(lacks)) = quote(&index, r.quote, r.coin, 10_000_000) {
            asked.extend(lacks.accounts.iter().copied());
        }
    }

    let coin = index.mint(&r.coin).unwrap();
    assert!(
        matches!(store.get(&r.curve), Got::Present(..)),
        "the curve is not read: the case shows nothing"
    );
    let bought = quote(&index, r.quote, r.coin, 10_000_000);
    let sold = quote(&index, r.coin, r.quote, 1_000_000_000);
    (index.migrating(coin), [bought, sold])
}

/// The pair does not migrate, and both ways go through the pool it moved to.
fn is_bought_and_sold(r: &Recorded, registry: Registry, held_before: bool) {
    let (migrating, answers) = asked(r, registry, held_before);
    assert!(!migrating, "held before: {held_before}: {answers:?}");
    for answer in answers {
        assert_eq!(answer.unwrap().routes[0].steps[0].pool, r.pool[0]);
    }
}

fn registry() -> Registry {
    let modules = dad_modules::public();
    Registry::new(modules.iter().map(|m| m.venue())).unwrap()
}

/// **A graduated coin is bought and sold**: with its pool held before the
/// request reads the curve, and with nothing held but what the request reads.
/// The pair does not migrate, and both ways go through the pool.
///
/// Red: the pair migrating for `stopped_slots` from the read of the curve, a
/// buy and a sale declined as unmeasured, or the pool never asked for.
#[test]
fn a_coin_graduated_under_its_platforms_config_is_bought_and_sold() {
    for held_before in [true, false] {
        let (r, registry) = (configured(), registry());
        let owner = |key| Accounts::account(&r.chain, key).unwrap().owner;
        let moved_to = registry.by_program(&owner(&r.pool[0])).unwrap();
        assert!(
            !moved_to
                .successors(&r.coin)
                .iter()
                .any(|c| c.pool == r.pool[0]),
            "the coin alone gives the pool: the case shows nothing"
        );
        let curve = registry
            .by_program(&owner(&r.curve))
            .unwrap()
            .open(&Candidate::of_mint(r.curve, r.coin), &r.chain)
            .unwrap();
        assert_eq!(curve.successor().map(|(_, pool)| pool), Some(r.pool[0]));
        is_bought_and_sold(&r, registry, held_before);
    }
}

/// **So is one whose pool holds shares of vaults**, listed before the curve
/// is read: no account of the pool's own says what it holds, and its module
/// does, at least half of what the curve raised. With half its shares, which
/// is less than that, it is anybody's, and the pair migrates.
///
/// Red: as above, the pool taken for an empty one somebody else opened; or
/// any pool of shares ending the migration.
#[test]
fn a_coin_graduated_into_a_pool_of_shares_is_bought_and_sold() {
    let (r, registry) = (shared(), registry());
    let own = Accounts::account(&r.chain, &r.pool[0]).unwrap();
    let moved_to = registry.by_program(&own.owner).unwrap();
    let named = moved_to.names(Role::Pool, &own.data).unwrap();
    assert_eq!(
        named.vaults,
        [None, None],
        "its account says what it holds: the case shows nothing"
    );
    is_bought_and_sold(&r, registry, true);

    let mut r = r;
    let shares = r.pool[7];
    let mut held = Accounts::account(&r.chain, &shares).unwrap();
    let mut data = held.data.to_vec();
    let amount = u64::from_le_bytes(data[64..72].try_into().unwrap());
    data[64..72].copy_from_slice(&(amount / 2).to_le_bytes());
    held.data = data.into();
    r.chain.put(shares, held);
    let (migrating, [_, sold]) = asked(&r, self::registry(), true);
    assert!(migrating && sold.is_err(), "{sold:?}");
}
