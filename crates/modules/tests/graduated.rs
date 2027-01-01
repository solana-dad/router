//! **A curve that migrated under its platform's own config**, as the chain
//! holds it: the coin is bought and sold at once, whichever of the curve and
//! the pool it moved to the index reads first. The config is the platform's
//! choice, and the candidates its module gives of the coin
//! ([`dad_venue::Venue::successors`]) are under three others: the curve names
//! its pool ([`dad_venue::Pool::successor`]).

#![forbid(unsafe_code)]

use std::sync::Arc;

use dad_budget::Ledger;
use dad_cold::memory::{MemoryDirectory, PART as NOTES};
use dad_index::{Index, IndexFollower, IndexSettings, Look};
use dad_ingest::{AccountWrite, Follower, SlotSeen, SlotStatus, WriteOrder, Writer};
use dad_search::guard::Limits;
use dad_search::market::Market;
use dad_search::route::{self, Answer, Ask, Buildable, NoAnswer, Route, Scratch, Shape, VenueSet};
use dad_store::{Origin, Store};
use dad_testkit::accounts::{account, Chain, Mint};
use dad_token::address::{CLOCK_SYSVAR, WRAPPED_SOL_MINT};
use dad_venue::{Accounts, Address, Candidate, Held, Mode, Registry};

const SYSVAR: Address = Address::from_str_const("Sysvar1111111111111111111111111111111111111");
/// When the accounts were read.
const SLOT: u64 = 488_678_930;
const UNIX: i64 = 1_798_823_000;

/// The recorded accounts: the curve first, and where each of the rest is.
struct Recorded {
    chain: Chain,
    curve: Address,
    coin: Address,
    /// The pool it moved to, and what the pool reads.
    pool: [Address; 5],
}

fn recorded() -> Recorded {
    let mut chain = Chain::new();
    let mut keys = Vec::new();
    for line in include_str!("data/graduated.txt").lines() {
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
    Recorded {
        chain,
        curve: keys[0],
        coin: keys[5],
        pool: keys[6..11].try_into().unwrap(),
    }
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

fn boundary(w: &mut Writer<'_>, f: &mut IndexFollower, slot: u64) {
    let mut bytes = vec![0u8; 40];
    bytes[..8].copy_from_slice(&slot.to_le_bytes());
    bytes[16..24].copy_from_slice(&(slot / 432_000).to_le_bytes());
    bytes[32..40].copy_from_slice(&UNIX.to_le_bytes());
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

/// **A graduated coin is bought and sold**: with its pool held before the
/// request reads the curve, and with nothing held but what the request reads.
/// The pair does not migrate, and both ways go through the pool.
///
/// Red: the pair migrating for `stopped_slots` from the read of the curve, a
/// buy and a sale declined as unmeasured, or the pool never asked for.
#[test]
fn a_coin_graduated_under_its_platforms_config_is_bought_and_sold() {
    for held_before in [true, false] {
        let r = recorded();
        let modules = dad_modules::public();
        let registry = Registry::new(modules.iter().map(|m| m.venue())).unwrap();
        let cpmm = registry
            .by_program(&Accounts::account(&r.chain, &r.pool[0]).unwrap().owner)
            .unwrap();
        assert!(
            !cpmm.successors(&r.coin).iter().any(|c| c.pool == r.pool[0]),
            "the coin alone gives the pool: the case shows nothing"
        );
        let curve = registry
            .by_program(&Accounts::account(&r.chain, &r.curve).unwrap().owner)
            .unwrap()
            .open(&Candidate::of_mint(r.curve, r.coin), &r.chain)
            .unwrap();
        assert_eq!(curve.successor().map(|(_, pool)| pool), Some(r.pool[0]));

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
            hubs: vec![WRAPPED_SOL_MINT],
            ..IndexSettings::default()
        };
        let index = Index::new(Arc::new(registry), store.clone(), ledger, notes, &settings);
        let mut w = store.writer().unwrap();
        let mut f = index.follower().unwrap();
        let mut keys = vec![WRAPPED_SOL_MINT];
        if held_before {
            keys.push(r.coin);
            keys.extend(r.pool);
        }
        put(&mut w, &mut f, &r.chain, &keys, SLOT, Origin::Feed);
        boundary(&mut w, &mut f, SLOT);

        // A request's look, and the rounds of reads it asks for.
        let mut look = Look::new();
        index.look(&[r.coin, WRAPPED_SOL_MINT], &mut look);
        let mut asked = look.fetch().to_vec();
        if let Some(work) = look.work(&index) {
            work(&mut w, &mut f);
        }
        boundary(&mut w, &mut f, SLOT + 1);
        for slot in SLOT + 2..SLOT + 14 {
            put(&mut w, &mut f, &r.chain, &asked, slot, Origin::Read);
            boundary(&mut w, &mut f, slot);
            index.fetch(&mut asked);
            // What a quote lacks it says, and the request reads it.
            if let Err(NoAnswer::Fetching(lacks)) =
                quote(&index, WRAPPED_SOL_MINT, r.coin, 10_000_000)
            {
                asked.extend(lacks.accounts.iter().copied());
            }
        }

        let coin = index.mint(&r.coin).unwrap();
        let bought = quote(&index, WRAPPED_SOL_MINT, r.coin, 10_000_000);
        let sold = quote(&index, r.coin, WRAPPED_SOL_MINT, 1_000_000_000);
        assert!(
            !index.migrating(coin),
            "held before: {held_before}: {bought:?} {sold:?}"
        );
        for answer in [bought.unwrap(), sold.unwrap()] {
            assert_eq!(answer.routes[0].steps[0].pool, r.pool[0]);
        }
    }
}
