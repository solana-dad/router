//! **The index**: what a pool's republish costs (a write that marks it,
//! then the boundary that opens it again and publishes its state with
//! one replace of its cell), for the kit's pool of vaults and for a
//! made-up pool that reads [`ARRAYS`] arrays ([`Wide`]); what a reader's
//! load of a state costs; a quote through a state's accounts; and a
//! mint's list and neighbours copied into a reader's buffers.
//!
//! A republish is measured whole, with the write that marks it: the
//! store's put of the vault (its data handed by reference, not copied),
//! the follower told, the slot, and the boundary. What it allocates is
//! the new state and what its module's open and reads allocate.
//!
//! **The target is 3 µs a republish, median** (the design's budget for
//! the index). On the machine of the change that wrote this page, quiet,
//! `micro --only index. --rounds 5` read: a pool of vaults 1.88 µs; a
//! pool of 20 arrays 5.18, of 40 arrays 10.9: about 0.26 µs a held
//! array, so a pool that holds more than about four arrays is over the
//! target: about two each way where its two directions read different
//! arrays. Every account a state holds by value is read again
//! from the store at each republish: no array is shared between two
//! states of a pool. Sharing the arrays a write did not touch is the
//! design's remedy, not taken here and left to decide; the index's
//! census compares every account's bytes with its model's, so a copy
//! kept from an earlier state where the store has a newer one is caught
//! there.

use std::hint::black_box;
use std::sync::Arc;

use dad_budget::Ledger;
use dad_cold::memory::{MemoryDirectory, PART as NOTES};
use dad_index::{Index, IndexFollower, IndexSettings};
use dad_ingest::{AccountWrite, Follower, SlotSeen, SlotStatus, WriteOrder, Writer};
use dad_search::market::{Edges, Market, MintId, Pinned, PoolId};
use dad_store::{Origin, Store};
use dad_testkit::accounts::{account, address, Chain};
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{CLOCK, KIT_VAULTS, KIT_WALK};
use dad_venue::{
    Accounts, Address, Candidate, Clock, Decline, Image, Info, Inverse, Kind, Leg, LegReq, Mode,
    Named, Pair, PinsOutput, Pool, Query, Quoted, Refusal, Registry, Role, Row, Side, SignerBound,
    Venue, VenueId, Walk, Watch,
};

use crate::ops::Op;

/// The arrays a made-up pool's republish is measured at.
pub const ARRAYS: [usize; 2] = [20, 40];

const PROGRAM: Address = address("perf wide program");
const POOL_TAG: [u8; 4] = *b"WIDE";
const ARRAY_TAG: [u8; 4] = *b"ARRY";

static WATCH: [Watch; 2] = [
    Watch {
        owner: PROGRAM,
        role: Role::Pool,
        prefix: &POOL_TAG,
        len: None,
    },
    Watch {
        owner: PROGRAM,
        role: Role::Array,
        prefix: &ARRAY_TAG,
        len: None,
    },
];

static INFO: Info = Info {
    id: VenueId(4_000),
    name: "PerfWide",
    label: "Perf Wide",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(100_000),
    also_loads: &[],
    kind: Kind::Walk,
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    signer_bound_output: SignerBound::NEITHER,
    watch: &WATCH,
    proved: &[],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// **A made-up venue whose pool reads as many arrays as its account
/// says**, every one both ways: what a pool that walks wide costs the
/// index. It prices nothing.
pub struct Wide;

pub static WIDE: Wide = Wide;

/// A wide pool's account: its tag, how many arrays, its two mints.
fn decode(data: &[u8]) -> Option<(usize, Address, Address)> {
    if data.len() != 69 || data[..4] != POOL_TAG {
        return None;
    }
    let mint = |at: usize| {
        let mut bytes = [0u8; 32];
        bytes.copy_from_slice(&data[at..at + 32]);
        Address::new_from_array(bytes)
    };
    Some((usize::from(data[4]), mint(5), mint(37)))
}

/// The account of a wide pool of `arrays` arrays.
pub fn wide(arrays: usize, base: &Address, quote: &Address) -> Vec<u8> {
    let mut data = POOL_TAG.to_vec();
    data.push(arrays as u8);
    data.extend_from_slice(base.as_ref());
    data.extend_from_slice(quote.as_ref());
    data
}

/// The `n`th array of the pool at `pool`: its address with its last two
/// bytes the array's number.
pub fn array(pool: &Address, n: usize) -> Address {
    let mut bytes = pool.to_bytes();
    bytes[30] = 0xA0;
    bytes[31] = n as u8;
    Address::new_from_array(bytes)
}

struct WidePool {
    key: Address,
    pair: Pair,
    arrays: Arc<[Address]>,
}

impl Venue for Wide {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let (_, base, quote) = decode(data).filter(|_| role == Role::Pool)?;
        Some(Named {
            mints: [base, quote],
            vaults: [None, None],
        })
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        decode(data).filter(|_| role == Role::Pool).map(|_| true)
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let account = accounts.owned(&at.pool, &PROGRAM)?;
        let (n, base, quote) =
            decode(&account.data).ok_or(Refusal::Degenerate("the account is not a pool"))?;
        let side = |mint| Side {
            mint,
            token_program: dad_token::address::TOKEN_PROGRAM,
            native: false,
        };
        Ok(Arc::new(WidePool {
            key: at.pool,
            pair: Pair {
                base: side(base),
                quote: side(quote),
            },
            arrays: (0..n).map(|i| array(&at.pool, i)).collect(),
        }))
    }

    fn row(&self) -> Row {
        KIT_WALK.row()
    }
}

impl Pool for WidePool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        self.pair
    }

    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        self.arrays.to_vec()
    }

    fn quote(&self, _q: &Query<'_>) -> Result<Quoted, Refusal> {
        Err(Refusal::NoDepth)
    }

    fn at_spot(&self, _q: &Query<'_>) -> Result<u64, Refusal> {
        Err(Refusal::NoDepth)
    }

    fn leg(&self, _req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        Err(Decline::Layout("a made-up pool builds nothing"))
    }

    /// The same arrays: the account says how many, and that does not
    /// change here.
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        let reopened = || -> Result<Arc<dyn Pool>, Refusal> {
            let account = accounts.owned(&self.key, &PROGRAM)?;
            decode(&account.data).ok_or(Refusal::Degenerate("the account is not a pool"))?;
            Ok(Arc::new(WidePool {
                key: self.key,
                pair: self.pair,
                arrays: self.arrays.clone(),
            }))
        };
        Some(reopened())
    }
}

/// **An index of the kit's pools of vaults and of [`Wide`] pools**, on a
/// store of no limit, its follower and the store's writer, for the rest
/// of the process.
pub fn made() -> (Arc<Index>, Writer<'static>, IndexFollower) {
    let registry = Arc::new(
        Registry::new([
            &KIT_VAULTS as &'static dyn Venue,
            &WIDE as &'static dyn Venue,
        ])
        .expect("a registry of two venues"),
    );
    let mut specs = dad_store::PARTS.to_vec();
    specs.extend(dad_index::PARTS);
    let ledger = Arc::new(Ledger::new(None, &specs).expect("the parts").0);
    let (notes, ids) = Ledger::new(None, &[NOTES]).expect("the notes' part");
    let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
    let store: &'static Arc<Store> =
        Box::leak(Box::new(Arc::new(Store::new(ledger.clone(), &[], 16))));
    let index = Index::new(
        registry,
        store.clone(),
        ledger,
        dir,
        &IndexSettings::default(),
    );
    let follower = index.follower().expect("the follower");
    (index, store.writer().expect("the writer"), follower)
}

fn write(key: Address, account: &dad_venue::Account, slot: u64) -> AccountWrite {
    AccountWrite {
        key,
        owner: account.owner,
        lamports: account.lamports,
        data: account.data.clone(),
        slot,
        order: WriteOrder::UNKNOWN,
        cause: None,
    }
}

/// Writes `keys` of `chain` at `slot`, the follower told, then the slot
/// and a boundary.
pub fn feed(w: &mut Writer<'_>, f: &mut IndexFollower, chain: &Chain, keys: &[Address], slot: u64) {
    for key in keys {
        let dad_venue::Held::Present(account) = Accounts::get(chain, key) else {
            continue;
        };
        let write = write(*key, &account, slot);
        let role = f.role(&write);
        let put = w.put(write.clone(), role, Origin::Feed);
        f.written(w, &put, &write);
    }
    w.slot(&SlotSeen {
        slot,
        parent: None,
        status: SlotStatus::Processed,
    });
    f.boundary(w);
}

/// **A republish, measured whole**: each call writes `key` again at the
/// next slot (its data by reference), tells the follower, moves the head
/// and tells the boundary, which republishes the one pool it marks.
fn republish(
    name: String,
    what: String,
    mut w: Writer<'static>,
    mut f: IndexFollower,
    key: Address,
    account: dad_venue::Account,
    mut slot: u64,
) -> Op {
    Op::new(name, what, move |_| {
        slot += 1;
        let write = write(key, &account, slot);
        let put = w.put(write.clone(), None, Origin::Feed);
        f.written(&mut w, &put, &write);
        w.slot(&SlotSeen {
            slot,
            parent: None,
            status: SlotStatus::Processed,
        });
        f.boundary(&mut w);
        black_box(&f);
    })
}

/// Adds the index's operations.
pub fn ops(ops: &mut Vec<Op>) -> Result<(), String> {
    let (a, b) = (address("perf index mint a"), address("perf index mint b"));
    // A pool of vaults, everything it reads held.
    let (index, mut w, mut f) = made();
    let mut chain = Chain::new();
    let spec = VaultsSpec::new(address("perf index vaults"), a, b, [1_000_000, 2_000_000]);
    spec.put(&mut chain);
    let s = spec.state;
    feed(
        &mut w,
        &mut f,
        &chain,
        &[spec.key, s.base_vault, s.quote_vault, a, b],
        1,
    );
    let ia = index.mint(&a).ok_or("the mint is not held")?;
    let mut edges = Edges::new();
    index.edges(ia, &mut edges);
    let pool: PoolId = edges.first().ok_or("the pool is not listed")?.pool;
    let pin = index.pool(pool).ok_or("the pool has no state")?;
    if *pin.held().status != dad_search::market::Status::Trades {
        return Err(format!("the pool does not trade: {:?}", pin.held().status));
    }
    let reader = index.clone();
    ops.push(Op::new(
        "index.state.load",
        "a reader pins a pool's state and reads it: one reference",
        move |_| {
            let pin = reader.pool(black_box(pool));
            black_box(pin.map(|pin| pin.held().state_slot));
        },
    ));
    let standing = index.pool(pool).ok_or("no state of the pool")?;
    ops.push(Op::new(
        "index.state.moment.100",
        "a state's accounts asked their moment a hundred times",
        move |_| {
            let held = standing.held();
            for _ in 0..100 {
                black_box(black_box(held.accounts).moment());
            }
        },
    ));
    ops.push(Op::new(
        "index.quote.vaults",
        "a pool of vaults quoted through its pinned state's accounts",
        move |_| {
            let held = pin.held();
            let _ = black_box(held.pool.quote(&Query {
                accounts: held.accounts,
                clock: &CLOCK,
                input: a,
                amount: 1_000,
                mode: Mode::ExactIn,
                walk: Walk::WIDEST,
            }));
        },
    ));
    let reader = index.clone();
    ops.push(Op::new(
        "index.edges",
        "a mint's list copied into a reader's buffer, grown once",
        move |_| {
            black_box(reader.edges(ia, &mut edges));
        },
    ));
    let reader = index.clone();
    let mut near = [MintId::default(); 4];
    ops.push(Op::new(
        "index.near",
        "the neighbours of a mint of one pool, worked out on the stack",
        move |_| {
            black_box(reader.near(ia, &mut near));
        },
    ));
    let vault = match Accounts::get(&chain, &s.base_vault) {
        dad_venue::Held::Present(account) => account,
        _ => return Err("the vault is not on the chain".to_string()),
    };
    ops.push(republish(
        "index.republish.vaults".to_string(),
        "a vault written, then the boundary that republishes its pool of vaults".to_string(),
        w,
        f,
        s.base_vault,
        vault,
        1,
    ));
    // Wide pools.
    for n in ARRAYS {
        let (index, mut w, mut f) = made();
        let key = address(&format!("perf index wide {n}"));
        let mut chain = Chain::new();
        chain.put(key, account(PROGRAM, wide(n, &a, &b), 1));
        let mut keys = vec![key, a, b];
        for i in 0..n {
            let mut data = ARRAY_TAG.to_vec();
            data.resize(64, 0);
            chain.put(array(&key, i), account(PROGRAM, data, 1));
            keys.push(array(&key, i));
        }
        for mint in [a, b] {
            chain.put(mint, dad_testkit::accounts::Mint::spl(6).account());
        }
        feed(&mut w, &mut f, &chain, &keys, 1);
        // The arrays were wanted once the pool was opened: written again.
        feed(&mut w, &mut f, &chain, &keys[3..], 2);
        let ia = index.mint(&a).ok_or("the mint is not held")?;
        let mut edges = Edges::new();
        index.edges(ia, &mut edges);
        let id = edges.first().ok_or("the wide pool is not listed")?.pool;
        let held = index.pool(id).ok_or("the wide pool has no state")?;
        if *held.held().status != dad_search::market::Status::Trades {
            return Err(format!(
                "the wide pool does not trade: {:?}",
                held.held().status
            ));
        }
        let array0 = match Accounts::get(&chain, &array(&key, 0)) {
            dad_venue::Held::Present(account) => account,
            _ => return Err("the array is not on the chain".to_string()),
        };
        ops.push(republish(
            format!("index.republish.wide.{n}"),
            format!("an array written, then the boundary that republishes its pool of {n} arrays"),
            w,
            f,
            array(&key, 0),
            array0,
            2,
        ));
    }
    Ok(())
}
