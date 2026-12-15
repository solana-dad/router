//! **The memory of the whole**: the store, the index, the directory's
//! notes in memory and the writer's loop on one ledger under one limit,
//! fed as a feed feeds them and asked as requests ask them. What the
//! store's, the index's and the loop's own tests hold of each part alone,
//! this area holds of them together: that no part refuses what is new,
//! that a store loaded from a snapshot written at its bound still admits,
//! and that the process stays under its limit.
//!
//! [`Whole`] is the router's memory without its sockets: the loop of
//! `dad-ingest` on a thread of its own ([`dad_ingest::run`]), the store's
//! one writer, taking the events a feed pushes ([`Whole::push`]) and the
//! asks a request posts (a pool it opened, the accounts it read); the
//! snapshot, if one is given, loaded on the writer before the loop, as
//! the router loads it. A request ([`Whole::request`]) is the router's:
//! the index looks at the coins of the ask (`Index::look`), the pools it
//! opened are installed by the writer, what it asks to read is read from
//! a made-up node and put by the writer, then the search quotes. Nothing
//! here reads a network or a disk but a snapshot's file.
//!
//! **The made-up venues** are the kit's curve and pools of vaults
//! (`dad-testkit`), and [`Mix`], whose accounts are of any length and
//! open no pool: what a store holds besides the pools a request opens,
//! the arrays, configs and vaults of venues no request named yet, in the
//! lengths a census of a real store gives ([`MIX`], or `DAD_PERF_MIX`).
//!
//! **What the kernel says** ([`Resident`]): a thread reads the process's
//! resident bytes once a second and hands them to the ledger, as the
//! router does (`Ledger::resident`), and keeps the most it read; the
//! kernel's own high-water mark (`VmHWM`) is read beside it. [`churn`]
//! fills the whole to its limit and turns it over, a writer and 16
//! readers, and says what was resident against the limit, read by an
//! `--ignored` test of `perf/tests/router_memory.rs` with its command.
//!
//! **Read for the change that wrote this page**, the mix [`MIX`], 20,000
//! pools of vaults and 100,000 curves opened, three turns, 16 readers,
//! on mimalloc as the router's binary links it (the crate `mimalloc`
//! 0.1.52 over `libmimalloc-sys` 0.1.49, the C library 3.3.2), preloaded
//! as a shared library built from the same sources with its override on.
//! Resident over what the ledger counts, filled then churned; the
//! kernel's high-water mark against the limit; the quotes answered:
//!
//! | limit | machine | accounts | filled | churned | high-water | answered |
//! |---|---|---|---|---|---|---|
//! | 1.5 GiB | 16 cores, 15 GiB | 1.8 M | 1.41 | 1.58 | 0.971 | 99.86 % |
//! | 4 GiB | 16 cores, 15 GiB | 4.7 M | 1.21 | 1.38 | 0.883 | 99.98 % |
//! | 6 GiB | 16 cores, 15 GiB | 6.8 M | 1.19 | 1.36 | 0.859 | 99.99 % |
//! | 8 GiB | 8 cores, 31 GiB | 8.9 M | 1.15 | 1.26 | 0.826 | 99.99 % |
//!
//! At 4, 6 and 8 GiB the figure never passed 90 % of the limit, and the
//! kernel's figure cut nothing: the limit is held by the budget, which
//! allows for 1.38 times what is counted. At 1.5 GiB the process holds
//! more than that for each byte counted, and the figure cut: the state
//! tier's bound by 0.37 GiB at its lowest, given back in part as the
//! figure fell (the parts counted 0.96 GiB filled and 0.87 at the end).
//! What that run costs is the store: mimalloc gives back little of what
//! the store forgets at that size, and each cut makes the store forget
//! down to 90 % of its bound; in a run before it the parts ended at 0.65
//! GiB, the limit held the same.
//!
//! The run has one writer (the loop), one thread pushing as a feed's
//! does, 16 readers and the thread that feeds the kernel's figure. A
//! router has its own threads and sockets beside these; what they hold
//! is not in the ledger, and is in the 5 % of the limit nothing counts
//! (the settings' page has the figure read on the binary).

use std::hint::black_box;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use dad_budget::{Bound, Ledger, Limit, PartSpec, Report, Tier};
use dad_cold::memory::{MemoryDirectory, PART as NOTES};
use dad_index::{Index, IndexFollower, IndexSettings, Look, DERIVED};
use dad_ingest::{
    AccountWrite, Ask, Event, Poster, Pushed, QueueSink, Read, SessionOpened, Sink, SlotSeen,
    SlotStatus, Stop, Stopped, WriteOrder, QUEUE_BYTES,
};
use dad_search::guard::Limits;
use dad_search::market::Looked;
use dad_search::route::{self, Answer, Ask as Question, NoAnswer, Scratch, VenueSet};
use dad_store::snapshot::{self, Load, Loaded, Save, Saved};
use dad_store::{Got, Store};
use dad_testkit::accounts::{account, address, Mint};
use dad_testkit::curve::CurveSpec;
use dad_testkit::vaults::VaultsSpec;
use dad_testkit::{KIT_CURVE, KIT_VAULTS};
use dad_token::address::{CLOCK_SYSVAR, WRAPPED_SOL_MINT};
use dad_venue::{
    Account, Accounts, Address, Candidate, Held, Image, Info, Inverse, Kind, Mode, PinsOutput,
    Pool, Refusal, Registry, Role, Row, SignerBound, Venue, VenueId, Watch,
};

use crate::ops::Op;
use crate::router::search::Builds;

/// The program of [`Mix`].
pub const MIX_PROGRAM: Address = address("perf mix program");
/// The first bytes of an account of [`Mix`].
const MIX_TAG: [u8; 4] = *b"MIXD";
/// The sysvars' owner.
const SYSVARS: Address = Address::from_str_const("Sysvar1111111111111111111111111111111111111");
/// The hub beside wrapped SOL, and the pool of the two.
pub const USD: Address = address("perf memory usd");
const HUB_POOL: Address = address("perf memory hub pool");
/// What a snapshot of the whole is written and loaded with: the registry
/// and the chain as this area names them, the same for both.
const REGISTRY: [u8; 32] = [0x4d; 32];
const CHAIN: [u8; 32] = [0x43; 32];

/// **A made-up mix of account lengths**: a length in bytes and how many
/// accounts in a thousand have it. Round numbers, nobody's: most accounts
/// small, most bytes in a few large ones. A census of a real store gives
/// its own (`--mix`, `replay/src/bin/census.rs`).
pub const MIX: [(usize, u32); 8] = [
    (165, 300),
    (170, 250),
    (300, 150),
    (400, 100),
    (750, 100),
    (1_100, 60),
    (1_600, 30),
    (10_240, 10),
];

static MIX_WATCH: [Watch; 1] = [Watch {
    owner: MIX_PROGRAM,
    role: Role::Other,
    prefix: &MIX_TAG,
    len: None,
}];

static MIX_INFO: Info = Info {
    id: VenueId(4_002),
    name: "PerfMix",
    label: "Perf Mix",
    aliases: &[],
    program: MIX_PROGRAM,
    image: Image::Upgradeable(100_000),
    also_loads: &[],
    kind: Kind::Vaults,
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    signer_bound_output: SignerBound::NEITHER,
    watch: &MIX_WATCH,
    proved: &[],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// **A made-up venue whose accounts open no pool**: each is kept by its
/// address, as an account of a venue's program is, and forgotten by the
/// same rule as any other.
pub struct Mix;

pub static MIX_VENUE: Mix = Mix;

impl Venue for Mix {
    fn info(&self) -> &'static Info {
        &MIX_INFO
    }

    fn open(&self, _at: &Candidate, _accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        Err(Refusal::Degenerate("a mixed account is no pool"))
    }

    fn row(&self) -> Row {
        KIT_VAULTS.row()
    }
}

/// splitmix64 of `state`.
pub fn mixed(state: u64) -> u64 {
    let mut z = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// The address of the mixed account numbered `n`: computed, never kept.
pub fn mix_key(n: u64) -> Address {
    let mut key = [0u8; 32];
    for (at, word) in key.chunks_mut(8).enumerate() {
        word.copy_from_slice(&mixed(n.wrapping_mul(4).wrapping_add(at as u64)).to_le_bytes());
    }
    Address::new_from_array(key)
}

/// The length of the mixed account numbered `n`, drawn from `mix`: the
/// same every time it is asked. Four bytes at the least, its tag.
pub fn mix_len(n: u64, mix: &[(usize, u32)]) -> usize {
    let total: u64 = mix.iter().map(|(_, parts)| u64::from(*parts)).sum();
    let mut at = mixed(!n) % total.max(1);
    for (len, parts) in mix {
        if at < u64::from(*parts) {
            return (*len).max(MIX_TAG.len());
        }
        at -= u64::from(*parts);
    }
    MIX_TAG.len()
}

/// The mixed account numbered `n` as written at `slot`.
pub fn mix_account(n: u64, slot: u64, mix: &[(usize, u32)]) -> Account {
    let mut data = vec![slot as u8; mix_len(n, mix)];
    data[..MIX_TAG.len()].copy_from_slice(&MIX_TAG);
    account(MIX_PROGRAM, data, 1_000_000)
}

/// A mix as `length:count,length:count`, a census's line. A length under
/// four bytes, 0 among them, is written as the four bytes of a mixed
/// account's tag: what is held of it is its row.
pub fn mix_of(text: &str) -> Option<Vec<(usize, u32)>> {
    let mix: Vec<(usize, u32)> = text
        .split(',')
        .map(|class| {
            let (len, count) = class.split_once(':')?;
            Some((len.trim().parse().ok()?, count.trim().parse().ok()?))
        })
        .collect::<Option<_>>()?;
    let total: u64 = mix.iter().map(|(_, count)| u64::from(*count)).sum();
    (!mix.is_empty() && total > 0).then_some(mix)
}

/// The mean length of `mix`.
pub fn mix_mean(mix: &[(usize, u32)]) -> u64 {
    let total: u64 = mix.iter().map(|(_, count)| u64::from(*count)).sum();
    let bytes: u64 = mix
        .iter()
        .map(|(len, count)| (*len).max(MIX_TAG.len()) as u64 * u64::from(*count))
        .sum();
    bytes / total.max(1)
}

/// The coin numbered `n`.
pub fn coin(n: u64) -> Address {
    let mut key = mix_key(n ^ 0xC01C_01C0_1C01_C01C).to_bytes();
    key[0] = 0xC0;
    Address::new_from_array(key)
}

/// The pool of vaults of `coin` against the dollar.
pub fn dollar_pool(coin: &Address) -> VaultsSpec {
    let mut key = coin.to_bytes();
    key[0] = 0xD0;
    VaultsSpec::new(Address::new_from_array(key), *coin, USD, [1 << 40, 1 << 40])
}

/// The accounts of a pool of vaults, the pool first, which wants the
/// rest, as a feed writes them.
pub fn pool_accounts(spec: &VaultsSpec) -> Vec<(Address, Account)> {
    let mut chain = dad_testkit::accounts::Chain::new();
    spec.put(&mut chain);
    let s = spec.state;
    [spec.key, s.base_vault, s.quote_vault, s.base, s.quote]
        .into_iter()
        .filter_map(|key| match Accounts::get(&chain, &key) {
            Held::Present(a) => Some((key, a)),
            _ => None,
        })
        .collect()
}

/// The `Clock` sysvar at `slot`.
fn clock(slot: u64) -> Account {
    let mut bytes = vec![0u8; 40];
    bytes[..8].copy_from_slice(&slot.to_le_bytes());
    bytes[16..24].copy_from_slice(&dad_testkit::CLOCK.epoch.to_le_bytes());
    bytes[32..40].copy_from_slice(&dad_testkit::CLOCK.unix_timestamp.to_le_bytes());
    account(SYSVARS, bytes, 1)
}

/// **What a node answers for `key`**: the made-up chain of this area,
/// computed from the key: what it holds at `key`, `None` for an account
/// not on chain.
pub type Node = dyn Fn(&Address) -> Option<Account> + Send + Sync;

/// **How the ledger is shared**: the limit, and where a test shrinks them,
/// the state tier, the derived memo and the notes (a filler, a fixed part,
/// takes what the state tier is not to have).
#[derive(Debug, Clone, Copy)]
pub struct Shape {
    pub limit: Limit,
    /// The state tier's bytes; `None`: what the limit leaves it.
    pub state: Option<u64>,
    /// The derived memo's and the notes' most bytes; `None`: their own.
    pub derived: Option<u64>,
    pub notes: Option<u64>,
    pub shards: u32,
}

impl Shape {
    /// The router's own sharing of `limit`.
    pub fn of(limit: Limit) -> Shape {
        Shape {
            limit,
            state: None,
            derived: None,
            notes: None,
            shards: dad_store::RowId::SHARDS,
        }
    }
}

/// Every part the whole declares, in its order: the store's, its waiting
/// balances, the index's, the notes; the filler last where there is one.
fn parts(shape: &Shape) -> Vec<PartSpec> {
    let mut specs = dad_store::PARTS.to_vec();
    specs.push(dad_store::BALANCES);
    specs.extend(dad_index::PARTS);
    specs.push(NOTES);
    for spec in &mut specs {
        let max = match spec.name {
            n if n == DERIVED.name => shape.derived,
            n if n == NOTES.name => shape.notes,
            _ => None,
        };
        if let (Some(max), Bound::Share { bps, .. }) = (max, spec.bound) {
            spec.bound = Bound::Share {
                bps,
                max: Some(max),
            };
        }
    }
    if let Some(state) = shape.state {
        let budget = shape.limit.budget();
        let others: u64 = specs
            .iter()
            .filter_map(|p| match p.bound {
                Bound::Share { bps, max } => {
                    let share = budget * u64::from(bps) / 10_000;
                    Some(max.map_or(share, |max| share.min(max)))
                }
                Bound::Bytes(bytes) => Some(bytes),
                _ => None,
            })
            .sum();
        specs.push(PartSpec {
            name: "perf.filler",
            tier: Tier::Fixed,
            bound: Bound::Bytes(budget.saturating_sub(state + others)),
        });
    }
    specs
}

/// **The whole**: see the [module](self).
pub struct Whole {
    pub ledger: Arc<Ledger>,
    pub store: Arc<Store>,
    pub index: Arc<Index>,
    sink: Option<QueueSink>,
    poster: Poster,
    stop: Stop,
    writer: Option<JoinHandle<Stopped>>,
    /// The slot the feed is at.
    slot: u64,
    node: Box<Node>,
    /// What the snapshot given did, where one was.
    pub loaded: Option<Loaded>,
    /// What the state tier held once the snapshot was loaded, before the
    /// loop took anything.
    pub held_at_load: u64,
}

/// The node of this area's chain: the hubs' mints and a coin's. It
/// knows no curve: a curve a request quotes is the one the store holds.
fn kit_node() -> Box<Node> {
    Box::new(|key: &Address| {
        if *key == WRAPPED_SOL_MINT {
            return Some(Mint::spl(9).account());
        }
        if *key == USD || key.to_bytes()[0] == 0xC0 {
            return Some(Mint::spl(6).account());
        }
        None
    })
}

/// What [`Whole::request`] did.
#[derive(Debug)]
pub struct Asked {
    pub answer: Result<Answer, NoAnswer>,
    /// The rounds of reads it took, and every account read.
    pub rounds: u32,
    pub read: Vec<Address>,
}

impl Whole {
    /// **A whole of `shape`**, of the kit's curve and pools of vaults and
    /// of [`Mix`], its loop started, the snapshot at `load` loaded first
    /// where one is given; the hubs' pool written at the first slot.
    pub fn new(shape: Shape, load: Option<&Path>) -> Whole {
        let registry = Arc::new(
            Registry::new([&KIT_CURVE as &'static dyn Venue, &KIT_VAULTS, &MIX_VENUE])
                .expect("three venues"),
        );
        let specs = parts(&shape);
        let (ledger, ids) = Ledger::new(Some(shape.limit), &specs).expect("the parts fit");
        let ledger = Arc::new(ledger);
        let notes = ids[specs
            .iter()
            .position(|s| s.name == NOTES.name)
            .expect("the notes")];
        let dir = Arc::new(MemoryDirectory::new(ledger.clone(), notes));
        let store = Arc::new(Store::new(ledger.clone(), &[], shape.shards));
        let settings = IndexSettings {
            hubs: vec![WRAPPED_SOL_MINT, USD],
            ..IndexSettings::default()
        };
        let index = Index::new(registry, store.clone(), ledger.clone(), dir, &settings);
        let follower: IndexFollower = index.follower().expect("the follower");
        let (queue, sink) = dad_ingest::queue(QUEUE_BYTES);
        let (inbox, poster) = dad_ingest::inbox();
        let stop = Stop::new();
        let (said, heard) = mpsc::channel();
        let path = load.map(Path::to_path_buf);
        let writer = {
            let (store, stop) = (store.clone(), stop.clone());
            std::thread::Builder::new()
                .name(dad_ingest::THREAD.to_string())
                .spawn(move || {
                    let Some(mut w) = store.writer() else {
                        return Stopped::default();
                    };
                    let loaded = path.map(|path| {
                        snapshot::load(
                            &mut w,
                            &Load {
                                path: &path,
                                registry: REGISTRY,
                                chain: CHAIN,
                            },
                            &mut |_pool| {},
                        )
                    });
                    let _ = said.send((loaded, store.held()));
                    dad_ingest::run(queue, inbox, w, follower, stop)
                })
                .expect("the writer's thread")
        };
        let (loaded, held_at_load) = heard.recv().expect("the writer started");
        let mut whole = Whole {
            ledger,
            store,
            index,
            sink: Some(sink),
            poster,
            stop,
            writer: Some(writer),
            slot: 0,
            node: kit_node(),
            loaded,
            held_at_load,
        };
        // A loaded store holds nothing past the freshest account of its
        // file, where its coverage begins (0 where nothing was loaded).
        whole.slot = whole.store.coverage().covered_since + 10;
        whole.push(Event::Opened(SessionOpened {
            session: 1,
            replays_from: None,
        }));
        whole.next_slot();
        whole.hubs();
        whole.settle();
        whole
    }

    /// The slot the feed is at.
    pub fn slot(&self) -> u64 {
        self.slot
    }

    /// **Pushes `e`** into the loop's queue, waiting while it is full.
    pub fn push(&mut self, mut e: Event) {
        let sink = self.sink.as_mut().expect("the feed's side");
        loop {
            match sink.push(e) {
                Pushed::Taken => return,
                Pushed::Full(back) => {
                    e = back;
                    std::thread::sleep(Duration::from_micros(50));
                }
            }
        }
    }

    /// **The feed writes `account` at `key`**, at the feed's slot.
    pub fn write(&mut self, key: Address, account: Account) {
        let slot = self.slot;
        self.push(Event::Account(AccountWrite {
            key,
            owner: account.owner,
            lamports: account.lamports,
            data: account.data,
            slot,
            order: WriteOrder::UNKNOWN,
            cause: None,
        }));
    }

    /// **The head moves a slot**, the clock with it, and the hubs' pool
    /// is written: it is never the least fresh.
    pub fn next_slot(&mut self) {
        self.slot += 1;
        let slot = self.slot;
        self.push(Event::Slot(SlotSeen {
            slot,
            parent: None,
            status: SlotStatus::Processed,
        }));
        self.write(CLOCK_SYSVAR, clock(slot));
        if slot > 1 {
            self.hubs();
        }
    }

    /// The pool of wrapped SOL and the dollar, and their mints.
    fn hubs(&mut self) {
        let spec = VaultsSpec::new(HUB_POOL, WRAPPED_SOL_MINT, USD, [1 << 40, 1 << 40]);
        for (key, account) in pool_accounts(&spec) {
            self.write(key, account);
        }
    }

    /// **Waits for the loop** to have applied everything pushed and
    /// posted so far, and published it: the head moves a slot, the loop
    /// is seen there, then a mark posted after it comes back.
    pub fn settle(&mut self) {
        self.next_slot();
        let head = self.slot;
        while self.store.head() < head {
            std::thread::yield_now();
        }
        let (said, heard) = mpsc::channel();
        self.poster.post(Ask::Opened(Box::new(move |_, _| {
            let _ = said.send(());
        })));
        heard.recv().expect("the loop runs");
    }

    /// **A request for `amount` of `input` to `output`** in at most
    /// `steps` steps, as the router serves one: the index looks at the
    /// coins (every mint of the ask but the hubs), the pools it opened are
    /// installed, what it asks to read is read from the node and put, at
    /// most `rounds` times, and the search quotes from memory between.
    pub fn request(
        &mut self,
        input: Address,
        output: Address,
        amount: u64,
        steps: u8,
        rounds: u32,
    ) -> Asked {
        let coins: Vec<Address> = [input, output]
            .into_iter()
            .filter(|m| *m != WRAPPED_SOL_MINT && *m != USD)
            .collect();
        let mut read = Vec::new();
        let mut round = 0;
        // What the feed pushed before the ask is in the store.
        self.settle();
        loop {
            let answer = self.quote(input, output, amount, steps);
            let mut look = Look::new();
            self.index.look(&coins, &mut look);
            let complete = coins.iter().all(|c| look.looked(c) == Looked::Complete);
            if (answer.is_ok() && complete) || round == rounds {
                return Asked {
                    answer,
                    rounds: round,
                    read,
                };
            }
            let fetch = look.fetch().to_vec();
            if let Some(work) = look.work(&self.index) {
                self.poster.post(Ask::Opened(work));
            }
            if !fetch.is_empty() {
                round += 1;
                let slot = self.slot;
                let reads = fetch
                    .iter()
                    .map(|key| Read {
                        key: *key,
                        slot,
                        account: (self.node)(key),
                    })
                    .collect();
                read.extend(fetch);
                self.poster.post(Ask::Read(reads));
            } else if answer.is_ok() {
                self.settle();
                return Asked {
                    answer: self.quote(input, output, amount, steps),
                    rounds: round,
                    read,
                };
            } else {
                round += 1;
            }
            self.settle();
        }
    }

    /// **Opens the pools `coins` derive**, many at once, as requests for
    /// them would: the index looks at them, the writer installs what it
    /// opened, what it asks to read is read from the node; twice, the
    /// second for what the first read made openable. A coin whose pools
    /// are not held is read and opened.
    pub fn open(&mut self, coins: &[Address]) {
        self.settle();
        for _ in 0..2 {
            let mut look = Look::new();
            self.index.look(coins, &mut look);
            let fetch = look.fetch().to_vec();
            if let Some(work) = look.work(&self.index) {
                self.poster.post(Ask::Opened(work));
            }
            if !fetch.is_empty() {
                let slot = self.slot;
                let reads = fetch
                    .iter()
                    .map(|key| Read {
                        key: *key,
                        slot,
                        account: (self.node)(key),
                    })
                    .collect();
                self.poster.post(Ask::Read(reads));
            }
            self.settle();
        }
    }

    /// A quote from memory, exact in.
    #[allow(clippy::result_large_err)]
    pub fn quote(
        &self,
        input: Address,
        output: Address,
        amount: u64,
        steps: u8,
    ) -> Result<Answer, NoAnswer> {
        quote(
            &self.index,
            input,
            output,
            amount,
            steps,
            &mut Scratch::new(),
        )
    }

    /// What the store holds at `key`.
    pub fn got(&self, key: &Address) -> Got {
        self.store.get(key)
    }

    /// **A snapshot of the store, saved at `path`** as the router saves
    /// one, with no bound of its own.
    pub fn save(&self, path: &Path) -> std::io::Result<Saved> {
        snapshot::save(
            &self.store,
            &mut std::iter::empty(),
            &Save {
                path,
                max_bytes: None,
                registry: REGISTRY,
                chain: CHAIN,
                unix_s: 0,
            },
        )
    }

    /// The ledger's report.
    pub fn report(&self) -> Report {
        self.ledger.report()
    }

    /// **Stops the loop**, and how it ended.
    pub fn stop(mut self) -> Stopped {
        self.finish()
    }

    fn finish(&mut self) -> Stopped {
        self.stop.stop();
        self.sink.take();
        self.writer
            .take()
            .map(|w| w.join().expect("the loop ended"))
            .unwrap_or_default()
    }
}

impl Drop for Whole {
    fn drop(&mut self) {
        self.finish();
    }
}

/// An exact-in quote of `amount` of `input` for `output` in at most
/// `steps` steps, on `index`.
#[allow(clippy::result_large_err)]
pub fn quote(
    index: &Index,
    input: Address,
    output: Address,
    amount: u64,
    steps: u8,
    scratch: &mut Scratch,
) -> Result<Answer, NoAnswer> {
    let ask = Question {
        input,
        output,
        amount,
        mode: Mode::ExactIn,
        slippage_bps: 50,
        max_steps: steps,
        venues: VenueSet::ALL,
        split: false,
        deposit: None,
        reserve_keys: 0,
        limits: Limits::DEFAULT,
        work: 1_024,
        until: None,
        sample_deep: false,
    };
    route::quote(index, &Builds, &ask, None, scratch)
}

/// **Every part of `report` within its bound**: the names of those past
/// it, and of those that refused.
pub fn past_bounds(report: &Report) -> Vec<String> {
    let mut out = Vec::new();
    for p in &report.parts {
        if p.bytes > p.bound {
            out.push(format!("{} holds {} of {}", p.name, p.bytes, p.bound));
        }
        if p.refused > 0 {
            out.push(format!("{} refused {}", p.name, p.refused));
        }
    }
    out
}

/// A part's line: entries, bytes, bound, evicted, refused.
pub fn part_lines(report: &Report) -> String {
    let mut out = String::new();
    for p in &report.parts {
        let bound = if p.bound == u64::MAX {
            "none".to_string()
        } else {
            mib(p.bound)
        };
        out.push_str(&format!(
            "  {:<16} {:>10} entries {:>11} of {:>11}, {} evicted, {} refused\n",
            p.name,
            p.entries,
            mib(p.bytes),
            bound,
            p.evicted,
            p.refused
        ));
    }
    out
}

pub fn mib(bytes: u64) -> String {
    format!("{:.1} MiB", bytes as f64 / f64::from(1u32 << 20))
}

/// The kernel's words about this process (`/proc/self/status`); empty
/// where there are none.
fn words() -> String {
    std::fs::read_to_string("/proc/self/status").unwrap_or_default()
}

/// **What the process holds**, read as the router reads it
/// (`dad_store::resident_bytes`, the line `VmRSS:`).
pub fn resident() -> Option<u64> {
    dad_store::resident_bytes(&words())
}

/// **The most the process ever held**, the kernel's high-water mark (the
/// line `VmHWM:`), in bytes.
pub fn high_water() -> Option<u64> {
    let text = words();
    let line = text.lines().find_map(|l| l.strip_prefix("VmHWM:"))?;
    let kib: u64 = line.split_whitespace().next()?.parse().ok()?;
    kib.checked_mul(1_024)
}

/// **The kernel's figure fed to the ledger** once a second, as the
/// router feeds it; the most read kept, and the most the ledger cut the
/// state tier's bound by. Stopped when dropped.
pub struct Resident {
    stop: Arc<AtomicBool>,
    most: Arc<AtomicU64>,
    cut: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
}

impl Resident {
    pub fn feed(ledger: Arc<Ledger>) -> Resident {
        let stop = Arc::new(AtomicBool::new(false));
        let most = Arc::new(AtomicU64::new(0));
        let cut = Arc::new(AtomicU64::new(0));
        let thread = {
            let (stop, most, cut) = (stop.clone(), most.clone(), cut.clone());
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    if let Some(bytes) = resident() {
                        ledger.resident(bytes);
                        most.fetch_max(bytes, Ordering::Relaxed);
                        cut.fetch_max(ledger.report().memory.cut, Ordering::Relaxed);
                    }
                    for _ in 0..10 {
                        if stop.load(Ordering::Relaxed) {
                            break;
                        }
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            })
        };
        Resident {
            stop,
            most,
            cut,
            thread: Some(thread),
        }
    }

    /// The most the thread read.
    pub fn most(&self) -> u64 {
        self.most.load(Ordering::Relaxed)
    }

    /// The most the ledger cut the state tier's bound by.
    pub fn cut(&self) -> u64 {
        self.cut.load(Ordering::Relaxed)
    }
}

impl Drop for Resident {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// **A run of [`churn`]**.
#[derive(Debug, Clone)]
pub struct Churn {
    pub limit: Limit,
    pub mix: Vec<(usize, u32)>,
    /// Readers quoting and reading the store beside the writer.
    pub readers: usize,
    /// Pools of vaults and curves opened, of every account.
    pub pools: u64,
    pub curves: u64,
    /// Writes of the turnover, in times what the filled store holds: a
    /// third of them new addresses, the rest writes again of one held.
    pub turns: u64,
}

/// **What a churn saw.**
#[derive(Debug, Clone, Default)]
pub struct Seen {
    /// Accounted bytes (every part), resident, and the kernel's
    /// high-water mark: filled, then after the turnover.
    pub filled: [u64; 3],
    pub churned: [u64; 3],
    /// The most the resident thread read over the run.
    pub most: u64,
    pub accounts: u64,
    pub writes: u64,
    pub quotes: u64,
    /// Of them, those answered.
    pub answered: u64,
    pub reads: u64,
    pub seconds: f64,
    pub report: String,
    pub past: Vec<String>,
    /// The newest coin, quoted on its first request.
    pub newest: bool,
    /// The most the kernel's figure cut the state tier's bound by.
    pub cut: u64,
    /// The pools the index holds at the end, of those opened.
    pub pools_held: u64,
    /// New addresses the turnover wrote, and the rows the store forgot
    /// while it did.
    pub new_addresses: u64,
    pub forgot: u64,
}

/// The accounted bytes of every part.
fn accounted(report: &Report) -> u64 {
    report.parts.iter().map(|p| p.bytes).sum()
}

fn now(ledger: &Ledger) -> [u64; 3] {
    [
        accounted(&ledger.report()),
        resident().unwrap_or(0),
        high_water().unwrap_or(0),
    ]
}

/// **Fills a whole to its limit and turns it over** (see the
/// [module](self)): accounts of `c.mix` until the store forgets, then
/// `c.pools` pools of vaults and `c.curves` curves, each coin opened as
/// a request opens it (the freshest of what is held as the turnover
/// begins); then `c.turns` times what it holds written again, a third of
/// the writes new addresses and a vault moved every 4,096, while
/// `c.readers` threads quote the coins from memory (a quote of a pool the
/// store forgot is not read again: it is not answered, and the pool stays
/// forgotten) and read accounts of the mix. The newest coin is asked
/// last, on its first request.
pub fn churn(c: &Churn) -> Seen {
    let started = Instant::now();
    let mut w = Whole::new(Shape::of(c.limit), None);
    let resident = Resident::feed(w.ledger.clone());
    let mut seen = Seen::default();
    // The mix, until the store forgets.
    let mut next = 0u64;
    let evicted = |w: &Whole| w.report().part("store.rows").map_or(0, |p| p.evicted);
    while evicted(&w) == 0 {
        for _ in 0..4_096 {
            let slot = w.slot();
            w.write(mix_key(next), mix_account(next, slot, &c.mix));
            next += 1;
        }
        w.next_slot();
        if next.is_multiple_of(1 << 16) {
            w.settle();
        }
    }
    // Then the pools, and their coins asked: the states opened, the
    // freshest of what is held as the turnover begins.
    let per_slot = 64;
    for n in 0..c.pools {
        for (key, account) in pool_accounts(&dollar_pool(&coin(n))) {
            w.write(key, account);
        }
        if n.is_multiple_of(per_slot) {
            w.next_slot();
        }
    }
    for n in 0..c.curves {
        let spec = CurveSpec::new(coin(c.pools + n));
        w.write(spec.key(), spec.account());
        if n.is_multiple_of(per_slot) {
            w.next_slot();
        }
    }
    w.settle();
    let coins: Vec<Address> = (0..c.pools + c.curves).map(coin).collect();
    for batch in coins.chunks(1_024) {
        w.open(batch);
    }
    w.settle();
    seen.filled = now(&w.ledger);
    seen.accounts = w.report().part("store.rows").map_or(0, |p| p.entries);
    let forgot_before = w.report().part("store.rows").map_or(0, |p| p.evicted);
    let mut new_addresses = 0u64;

    // The turnover, with the readers.
    let stop = AtomicBool::new(false);
    let quotes = AtomicU64::new(0);
    let answered = AtomicU64::new(0);
    let reads = AtomicU64::new(0);
    let writes = seen.accounts * c.turns;
    let held = seen.accounts.max(1);
    let (index, store) = (w.index.clone(), w.store.clone());
    std::thread::scope(|s| {
        for r in 0..c.readers {
            let (index, store, stop, quotes, answered, reads) =
                (&index, &store, &stop, &quotes, &answered, &reads);
            let (pools, curves, total) = (c.pools, c.curves, next);
            s.spawn(move || {
                let mut scratch = Scratch::new();
                let mut draw = mixed(r as u64);
                while !stop.load(Ordering::Relaxed) {
                    draw = mixed(draw);
                    let n = draw % (pools + curves).max(1);
                    let answer =
                        quote(index, WRAPPED_SOL_MINT, coin(n), 1_000_000, 2, &mut scratch);
                    if answer.is_ok() {
                        answered.fetch_add(1, Ordering::Relaxed);
                    }
                    quotes.fetch_add(1, Ordering::Relaxed);
                    for k in 0..8 {
                        let key = mix_key(mixed(draw ^ k) % total.max(1));
                        black_box(matches!(store.get(&key), Got::Present(..)));
                    }
                    reads.fetch_add(8, Ordering::Relaxed);
                }
            });
        }
        // The writer's side: the feed, on this thread.
        let mut done = 0u64;
        while done < writes {
            for _ in 0..4_096 {
                let slot = w.slot();
                let draw = mixed(done ^ 0x5eed);
                match draw % 3 {
                    0 => {
                        w.write(mix_key(next), mix_account(next, slot, &c.mix));
                        next += 1;
                        new_addresses += 1;
                    }
                    _ => {
                        // One held, of the most recent `held`.
                        let n = next.saturating_sub(1 + (draw >> 8) % held);
                        w.write(mix_key(n), mix_account(n, slot, &c.mix));
                    }
                }
                done += 1;
            }
            // A pool's vault moves: its state is published again.
            let n = mixed(done) % c.pools.max(1);
            let spec = dollar_pool(&coin(n));
            let moved = (1u64 << 40) + (done % 1_000_000);
            let vault = dad_testkit::accounts::token_account(
                &spec.state.base,
                &spec.key,
                moved,
                &dad_token::address::TOKEN_PROGRAM,
            );
            w.write(spec.state.base_vault, vault);
            w.next_slot();
            if done % (1 << 18) < 4_096 {
                w.settle();
            }
        }
        w.settle();
        stop.store(true, Ordering::Relaxed);
    });
    seen.writes = writes;
    seen.quotes = quotes.load(Ordering::Relaxed);
    seen.answered = answered.load(Ordering::Relaxed);
    seen.reads = reads.load(Ordering::Relaxed);

    // The newest coin: its curve written, its first request answered.
    let newest = coin(1 << 40);
    let spec = CurveSpec::new(newest);
    w.write(spec.key(), spec.account());
    w.settle();
    let asked = w.request(WRAPPED_SOL_MINT, newest, 1_000_000, 1, 2);
    seen.newest = asked.answer.is_ok() && !asked.read.contains(&spec.key());

    seen.churned = now(&w.ledger);
    seen.most = resident.most();
    seen.cut = resident.cut();
    let report = w.report();
    seen.new_addresses = new_addresses;
    seen.forgot = report
        .part("store.rows")
        .map_or(0, |p| p.evicted)
        .saturating_sub(forgot_before);
    seen.pools_held = report.part("index.pools").map_or(0, |p| p.entries);
    seen.report = part_lines(&report);
    seen.past = past_bounds(&report);
    seen.seconds = started.elapsed().as_secs_f64();
    drop(resident);
    w.stop();
    seen
}

/// **The area's operations**: a quote of one step through the newest
/// curve of a whole whose store is at its bound, the curve admitted by
/// forgetting and its coin opened on its first request; counted on the
/// thread that quotes, the reader's (the loop's work is its own
/// thread's).
pub fn ops(ops: &mut Vec<Op>) -> Result<(), String> {
    let mut w = Whole::new(
        Shape {
            state: Some(2 << 20),
            shards: 4,
            ..Shape::of(Limit::from_bytes(dad_budget::GIB).ok_or("a limit")?)
        },
        None,
    );
    let mut n = 0u64;
    while w.report().part("store.rows").map_or(0, |p| p.evicted) == 0 {
        for _ in 0..1_024 {
            let spec = CurveSpec::new(coin(n));
            w.write(spec.key(), spec.account());
            n += 1;
            if n.is_multiple_of(16) {
                w.next_slot();
            }
        }
        w.settle();
    }
    let newest = coin(n);
    let spec = CurveSpec::new(newest);
    w.write(spec.key(), spec.account());
    w.open(&[newest]);
    let index = w.index.clone();
    let mut scratch = Scratch::new();
    quote(&index, WRAPPED_SOL_MINT, newest, 1_000_000, 1, &mut scratch)
        .map_err(|e| format!("the newest coin is not quoted: {e:?}"))?;
    ops.push(Op::new(
        "memory.quote.at_bound",
        "one step through the newest curve of a whole at its bound, from memory",
        move |_| {
            let _whole = &w;
            let answer = quote(&index, WRAPPED_SOL_MINT, newest, 1_000_000, 1, &mut scratch);
            black_box(answer.is_ok());
        },
    ));
    Ok(())
}
