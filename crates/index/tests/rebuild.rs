//! **The index equals its model, write by write.**
//!
//! A made-up chain of pools of the kit's three venues is written into one
//! store as a feed would write it, at random: pools that come, are
//! written again, change fee, stop, are refused, close and come back;
//! vaults written whole or by a transaction's balances; mints written
//! again, closed and back; arrays a walking pool reads; curves that do
//! not name their coin; accounts nobody claims; holes and their repairs,
//! slots the chain left and their writes read again. The index follows
//! the store, and beside it the model ([`dad_index::model::Model`]),
//! which opens every pool again at every boundary and draws its lists
//! again from every state. At every boundary, a thousand and more a run,
//! what the index holds ([`Index::census`]) is the model's: every pool,
//! what it says of it, its slot, its mints and every account of its state
//! with its slot, and every mint's pools in the fixed order. So with the
//! kit's honest walking venue, which opens a pool only once its mints are
//! held, and with its twin that names no pair; and with a made-up venue
//! whose quotes read a config ([`Configured`]), the config written again,
//! closed and back.
//!
//! Each state's accounts answer a moment while none it reads live moved,
//! and its pool then reads none of them; at every boundary of the replays
//! every pool answers through its state what it answers on the same
//! accounts with no moment, read one by one.

#![forbid(unsafe_code)]

use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock};

use dad_budget::Ledger;
use dad_cold::memory::{MemoryDirectory, PART as NOTES};
use dad_index::model::Model;
use dad_index::{Census, Index, IndexFollower, IndexSettings};
use dad_ingest::{
    AccountWrite, BalanceWrite, Evicted, Follower, Freed, Gap, GapCause, Put, Role, SlotSeen,
    SlotStatus, Store, TxSeen, WriteOrder, Writer,
};
use dad_search::market::{Market, Pinned, PoolId, Status};
use dad_store::Origin;
use dad_testkit::accounts::{account, address, Chain, Mint};
use dad_testkit::curve::{CurveSpec, CurveState};
use dad_testkit::vaults::{self, KitVaults, VaultsSpec};
use dad_testkit::walk::{self, array_of, KitWalk, WalkSpec};
use dad_testkit::{Wrong, CLOCK, KIT_CURVE, KIT_VAULTS, KIT_WALK};
use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{
    Account, Accounts, Address, Candidate, Clock, Decline, Held, Info, Leg, LegReq, Mode, Named,
    Pair, Pool, Query, Quoted, Refusal, Registry, Row, Venue, VenueId, Walk, Watch, Worked,
};

/// The kit's walking venue with no pair named from its account.
static WALK_NO_NAMES: KitWalk = KitWalk::twin(Wrong::NoNames);
/// The kit's vaults venue with no pair nor vault named from its account.
static VAULTS_NO_NAMES: KitVaults = KitVaults::twin(Wrong::NoNames);

/// The program of [`Configured`].
const CONFIG_PROGRAM: Address = address("rebuild config program");
/// The config every pool of [`Configured`] reads.
const CONFIG: Address = address("rebuild the config");

/// **A made-up venue whose quotes read a config**: the kit's pools of
/// vaults under a program of its own, each quote and spot answer reading
/// one account the venue calls a config and the supply of the pool's base
/// mint, refused where either is not held or not on chain. Opening a pool
/// reads neither.
struct Configured {
    info: &'static Info,
}

/// The venue, made once.
fn configured() -> &'static dyn Venue {
    static VENUE: OnceLock<&'static Configured> = OnceLock::new();
    *VENUE.get_or_init(|| {
        let kit = *KIT_VAULTS.info();
        let watch: &'static [Watch] = Box::leak(Box::new([
            Watch {
                owner: CONFIG_PROGRAM,
                ..kit.watch[0]
            },
            Watch {
                owner: CONFIG_PROGRAM,
                role: Role::Config,
                prefix: b"CONF",
                len: None,
            },
        ]));
        let info: &'static Info = Box::leak(Box::new(Info {
            id: VenueId(4_001),
            name: "RebuildConfigured",
            label: "Rebuild Configured",
            aliases: &[],
            program: CONFIG_PROGRAM,
            watch,
            ..kit
        }));
        Box::leak(Box::new(Configured { info }))
    })
}

/// The config's account, its bytes `n`.
fn config(n: u8) -> Account {
    account(CONFIG_PROGRAM, vec![b'C', b'O', b'N', b'F', n], 1)
}

/// What a pool of [`Configured`] is opened on: its own account as the
/// kit's program's.
struct AsKit<'a> {
    accounts: &'a dyn Accounts,
    pool: Address,
}

impl Accounts for AsKit<'_> {
    fn get(&self, key: &Address) -> Held {
        match self.accounts.get(key) {
            Held::Present(account) if *key == self.pool => Held::Present(Account {
                owner: vaults::PROGRAM,
                ..account
            }),
            held => held,
        }
    }
}

/// A pool of [`Configured`]: the kit's, and the config as it worked it
/// out.
struct ConfiguredPool {
    inner: Arc<dyn Pool>,
    info: &'static Info,
    worked: Worked<Result<u64, Refusal>>,
}

impl ConfiguredPool {
    fn of(inner: Arc<dyn Pool>, info: &'static Info) -> Arc<dyn Pool> {
        Arc::new(ConfiguredPool {
            inner,
            info,
            worked: Worked::NONE,
        })
    }

    /// What the config's last byte and the base mint's supply add to each
    /// answer.
    fn config(&self, accounts: &dyn Accounts) -> Result<u64, Refusal> {
        match self.worked.at(accounts) {
            Some(worked) => worked.clone(),
            None => self.read(accounts),
        }
    }

    fn read(&self, accounts: &dyn Accounts) -> Result<u64, Refusal> {
        let config = accounts.owned(&CONFIG, &CONFIG_PROGRAM)?;
        let mint = accounts.account(&self.pair().base.mint)?;
        let supply = dad_token::mint::supply(&mint.data).unwrap_or(0);
        Ok(u64::from(config.data.last().copied().unwrap_or(0)) + supply % 1_000)
    }
}

impl Venue for Configured {
    fn info(&self) -> &'static Info {
        self.info
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        KIT_VAULTS.names(role, data)
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        KIT_VAULTS.trading(role, data)
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let inner = KIT_VAULTS.open(
            at,
            &AsKit {
                accounts,
                pool: at.pool,
            },
        )?;
        Ok(ConfiguredPool::of(inner, self.info))
    }

    fn row(&self) -> Row {
        KIT_VAULTS.row()
    }
}

impl Pool for ConfiguredPool {
    fn info(&self) -> &'static Info {
        self.info
    }

    fn key(&self) -> Address {
        self.inner.key()
    }

    fn pair(&self) -> Pair {
        self.inner.pair()
    }

    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        let mut reads = self.inner.reads(input, walk, accounts);
        reads.push(CONFIG);
        reads.push(self.pair().base.mint);
        reads
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let adds = self.config(q.accounts)?;
        self.inner.quote(q).map(|quoted| Quoted {
            amount: quoted.amount.saturating_add(adds),
            ..quoted
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let adds = self.config(q.accounts)?;
        Ok(self.inner.at_spot(q)?.saturating_add(adds))
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        self.inner.leg(req, accounts, clock)
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        let again = self.inner.reopen(&AsKit {
            accounts,
            pool: self.key(),
        })?;
        Some(again.map(|inner| ConfiguredPool::of(inner, self.info)))
    }

    fn work_out(&mut self, accounts: &dyn Accounts) {
        if let Some(inner) = Arc::get_mut(&mut self.inner) {
            inner.work_out(accounts);
        }
        self.worked = Worked::out_with_supply(accounts, |accounts| self.read(accounts));
    }
}

/// **The index and the model, told the same.** Only the index wants
/// accounts of the store: the model reads what the store holds.
struct Both {
    index: Arc<Index>,
    real: IndexFollower,
    model: Model,
    /// The boundaries at which the two were compared.
    compared: u64,
    /// The first that differed: the boundary, the index's and the model's.
    differs: Option<(u64, Box<Census>, Box<Census>)>,
    /// How often each thing the index says of a pool was said, at the
    /// boundaries compared: the replay meets them all.
    said: BTreeMap<&'static str, u64>,
    /// The states asked through their moment and read one by one, those
    /// that answered a moment, and the answers that differed.
    states: u64,
    stood: u64,
    /// Of those, the ones a supply of whose mints moved.
    supplied: u64,
    untrue: Vec<String>,
}

/// **A state's accounts, read one by one**: what it answers but for its
/// moment; and the reads counted, with its moment where `moment`.
struct Through<'a> {
    accounts: &'a dyn Accounts,
    moment: bool,
    gets: Cell<u64>,
}

impl Accounts for Through<'_> {
    fn get(&self, key: &Address) -> Held {
        self.gets.set(self.gets.get() + 1);
        self.accounts.get(key)
    }

    fn moment(&self) -> u64 {
        if self.moment {
            self.accounts.moment()
        } else {
            0
        }
    }

    fn supply_moment(&self) -> u64 {
        if self.moment {
            self.accounts.supply_moment()
        } else {
            0
        }
    }
}

impl Both {
    /// Every pool the index holds, asked through its state and through its
    /// accounts read one by one.
    fn ask_every_state(&mut self) {
        for at in 0.. {
            let Some(pin) = self.index.pool(PoolId(at)) else {
                if at >= 64 {
                    break;
                }
                continue;
            };
            let held = pin.held();
            let through = |moment| Through {
                accounts: held.accounts,
                moment,
                gets: Cell::new(0),
            };
            let (state, read) = (through(true), through(false));
            let stands = held.accounts.moment() != 0;
            self.states += 1;
            self.stood += u64::from(stands);
            self.supplied += u64::from(stands && held.accounts.supply_moment() == 0);
            let pair = held.pool.pair();
            for input in [pair.base.mint, pair.quote.mint] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    for amount in [3, 40_000, 900_000] {
                        let ask = |accounts| {
                            let q = Query {
                                accounts,
                                clock: &CLOCK,
                                input,
                                amount,
                                mode,
                                walk: Walk::WIDEST,
                            };
                            (held.pool.quote(&q), held.pool.at_spot(&q))
                        };
                        let (a, b) = (ask(&state), ask(&read));
                        if a != b {
                            self.untrue
                                .push(format!("{}: {a:?}, read {b:?}", held.text));
                        }
                    }
                }
            }
            if held.accounts.supply_moment() != 0 && state.gets.get() > 0 {
                self.untrue
                    .push(format!("{}: {} reads", held.text, state.gets.get()));
            }
        }
    }
}

impl Follower for Both {
    fn role(&self, write: &AccountWrite) -> Option<Role> {
        self.real.role(write)
    }

    fn written(&mut self, w: &mut Writer<'_>, put: &Put, write: &AccountWrite) {
        self.real.written(w, put, write);
        if put.changed() {
            self.model.written(write.key, &write.owner, &write.data);
        }
    }

    fn transaction(&mut self, w: &mut Writer<'_>, tx: &TxSeen) {
        self.real.transaction(w, tx);
    }

    fn boundary(&mut self, w: &mut Writer<'_>) {
        self.real.boundary(w);
        self.model.publish(w.store());
        self.ask_every_state();
        let (index, model) = (self.index.census(), self.model.census(w.store()));
        for pool in &index.pools {
            let word = match pool.status {
                Status::Trades => "trades",
                Status::Narrowed => "narrowed",
                Status::Stopped(_) => "stopped",
                Status::Missing(_) => "missing",
                Status::Absent(_) => "absent",
                Status::Gated => "gated",
                Status::Refused(_) => "refused",
            };
            *self.said.entry(word).or_default() += 1;
        }
        if index != model && self.differs.is_none() {
            self.differs = Some((self.compared, Box::new(index), Box::new(model)));
        }
        self.compared += 1;
    }

    fn forget(&mut self, store: &Store, victim: Evicted) -> Freed {
        self.real.forget(store, victim)
    }
}

/// A draw: the same numbers for the same seed.
struct Draw(u64);

impl Draw {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn odds(&mut self, percent: u64) -> bool {
        self.next() % 100 < percent
    }
}

/// One pool of the made-up chain.
#[derive(Clone)]
enum Spec {
    Vaults(VaultsSpec),
    Walk(WalkSpec),
    /// A pool of [`Configured`].
    Config(VaultsSpec),
}

impl Spec {
    fn key(&self) -> Address {
        match self {
            Spec::Vaults(s) | Spec::Config(s) => s.key,
            Spec::Walk(s) => s.key,
        }
    }

    fn put(&self, chain: &mut Chain) {
        match self {
            Spec::Vaults(s) => {
                s.put(chain);
            }
            Spec::Walk(s) => {
                s.put(chain);
            }
            Spec::Config(s) => {
                s.put(chain);
                if let Held::Present(own) = Accounts::get(chain, &s.key) {
                    chain.put(
                        s.key,
                        Account {
                            owner: CONFIG_PROGRAM,
                            ..own
                        },
                    );
                }
            }
        }
    }

    /// Its own account, its vaults, its arrays.
    fn accounts(&self) -> Vec<Address> {
        match self {
            Spec::Vaults(s) | Spec::Config(s) => {
                vec![s.key, s.state.base_vault, s.state.quote_vault]
            }
            Spec::Walk(s) => {
                let mut keys = vec![s.key, s.state.base_vault, s.state.quote_vault];
                keys.extend(s.arrays().iter().filter_map(|a| array_of(&s.key, a.index)));
                keys
            }
        }
    }

    fn vaults(&self) -> [(Address, Address); 2] {
        match self {
            Spec::Vaults(s) | Spec::Config(s) => [
                (s.state.base_vault, s.state.base),
                (s.state.quote_vault, s.state.quote),
            ],
            Spec::Walk(s) => [
                (s.state.base_vault, s.state.base),
                (s.state.quote_vault, s.state.quote),
            ],
        }
    }
}

/// The made-up chain, and what it is now.
struct World {
    chain: Chain,
    pools: Vec<Spec>,
    /// Each mint's account, to put back once it went.
    mints: BTreeMap<Address, Account>,
    curves: Vec<CurveSpec>,
}

fn mint(n: usize) -> Address {
    address(&format!("rebuild mint {n:02}"))
}

impl World {
    /// Sixteen pools of vaults between ten mints, a third of them of a
    /// mint of Token-2022 (whose quotes read it, live), three saying their
    /// vaults are shared (read live too, and named by none); four walking
    /// pools; two curves.
    fn new(draw: &mut Draw) -> World {
        let mut world = World {
            chain: Chain::new(),
            pools: Vec::new(),
            mints: BTreeMap::new(),
            curves: Vec::new(),
        };
        for n in 0..16 {
            let a = draw.below(8);
            let b = (a + 1 + draw.below(7)) % 8;
            let key = address(&format!("{:02} rebuild vaults", (n * 37) % 100));
            let spec = if n % 3 == 0 {
                VaultsSpec::new(key, mint(8 + n % 2), mint(b), [1_000_000, 2_000_000])
                    .programs(TOKEN_2022_PROGRAM, TOKEN_PROGRAM)
            } else {
                VaultsSpec::new(key, mint(a), mint(b), [1_000_000, 2_000_000]).shared(n % 4 == 1)
            };
            world.pools.push(Spec::Vaults(spec));
        }
        for n in 0..3 {
            let key = address(&format!("{:02} rebuild configured", (n * 37) % 100));
            world.pools.push(Spec::Config(VaultsSpec::new(
                key,
                mint(n),
                mint(n + 5),
                [3_000_000, 1_000_000],
            )));
        }
        world.chain.put(CONFIG, config(0));
        for n in 0..4 {
            let key = address(&format!("{:02} rebuild walk", (n * 37) % 100));
            world
                .pools
                .push(Spec::Walk(WalkSpec::new(key, mint(n), mint(n + 4))));
        }
        for spec in world.pools.clone() {
            spec.put(&mut world.chain);
        }
        for n in 0..2 {
            let curve = CurveSpec {
                coin: address(&format!("rebuild coin {n}")),
                state: CurveState::LAUNCH,
            };
            curve.put(&mut world.chain);
            world.curves.push(curve);
        }
        for n in 0..10 {
            let key = mint(n);
            let made = world
                .chain
                .iter()
                .find(|(k, _)| **k == key)
                .map(|(_, a)| a.clone())
                .unwrap_or_else(|| Mint::spl(6).account());
            world.mints.insert(key, made);
        }
        world
    }

    fn account(&self, key: &Address) -> Account {
        match Accounts::get(&self.chain, key) {
            Held::Present(account) => account,
            _ => Account {
                data: Vec::new().into(),
                owner: Address::default(),
                lamports: 0,
            },
        }
    }
}

fn write(key: Address, account: &Account, slot: u64) -> AccountWrite {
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

/// Writes `keys` of the world at `slot`, as the loop does.
fn put(w: &mut Writer<'_>, f: &mut Both, world: &World, keys: &[Address], slot: u64) {
    for key in keys {
        let write = write(*key, &world.account(key), slot);
        let role = f.role(&write);
        let put = w.put(write.clone(), role, Origin::Feed);
        f.written(w, &put, &write);
    }
}

/// **One slot of the replay**: one to three transactions, each a few
/// things written, so that a pool is written again within one slot as a
/// hot pool is; the slot's last has its boundary, and each of the others
/// its own or, as a writer late passes it over, none.
fn step(w: &mut Writer<'_>, f: &mut Both, world: &mut World, draw: &mut Draw, slot: u64) {
    w.slot(&SlotSeen {
        slot,
        parent: None,
        status: SlotStatus::Processed,
    });
    let last = draw.below(3);
    for tx in 0..=last {
        transaction(w, f, world, draw, slot, tx as u32);
        if tx == last || draw.odds(50) {
            f.boundary(w);
        }
    }
}

/// **One transaction of the replay**: a few things written.
fn transaction(
    w: &mut Writer<'_>,
    f: &mut Both,
    world: &mut World,
    draw: &mut Draw,
    slot: u64,
    tx: u32,
) {
    for _ in 0..1 + draw.below(3) {
        let at = draw.below(world.pools.len());
        let spec = world.pools[at].clone();
        let key = spec.key();
        match draw.below(13) {
            // A pool's own account: as it is, at another fee, stopped or
            // trading again, bytes its module refuses, closed.
            0 => put(w, f, world, &[key], slot),
            1 => {
                let spec = match spec {
                    Spec::Vaults(s) => Spec::Vaults(s.fee(draw.below(100) as u16)),
                    Spec::Config(s) => Spec::Config(s.fee(draw.below(100) as u16)),
                    Spec::Walk(s) => Spec::Walk(s.fee(draw.below(100) as u16)),
                };
                spec.put(&mut world.chain);
                world.pools[at] = spec;
                put(w, f, world, &[key], slot);
            }
            2 => {
                let stopped = draw.odds(50);
                let spec = match spec {
                    Spec::Vaults(s) => Spec::Vaults(s.stopped(stopped)),
                    Spec::Config(s) => Spec::Config(s.stopped(stopped)),
                    Spec::Walk(s) => Spec::Walk(s.stopped(stopped)),
                };
                spec.put(&mut world.chain);
                world.pools[at] = spec;
                put(w, f, world, &[key], slot);
            }
            3 => {
                let (program, len) = match spec {
                    Spec::Vaults(_) => (vaults::PROGRAM, vaults::LEN),
                    Spec::Config(_) => (CONFIG_PROGRAM, vaults::LEN),
                    Spec::Walk(_) => (walk::PROGRAM, walk::POOL_LEN),
                };
                world.chain.put(key, account(program, vec![9; len], 1));
                put(w, f, world, &[key], slot);
            }
            4 => {
                world.chain.gone(key);
                put(w, f, world, &[key], slot);
            }
            // The pool whole again: its own account and every account of it.
            5 => {
                spec.put(&mut world.chain);
                let mut keys = spec.accounts();
                keys.extend(spec.vaults().iter().map(|(_, m)| *m));
                put(w, f, world, &keys, slot);
            }
            // A vault whole, at another balance.
            6 => {
                if let Spec::Vaults(s) | Spec::Config(s) = spec {
                    let s = VaultsSpec {
                        reserves: [1 + draw.next() % 1_000_000, 1 + draw.next() % 1_000_000],
                        ..s
                    };
                    let respec = match spec {
                        Spec::Config(_) => Spec::Config(s),
                        _ => Spec::Vaults(s),
                    };
                    respec.put(&mut world.chain);
                    world.pools[at] = respec;
                    let vault = if draw.odds(50) {
                        s.state.base_vault
                    } else {
                        s.state.quote_vault
                    };
                    put(w, f, world, &[vault], slot);
                } else {
                    let keys = spec.accounts();
                    let one = keys[draw.below(keys.len())];
                    put(w, f, world, &[one], slot);
                }
            }
            // A vault's balance, as a transaction left it.
            7 => {
                let (vault, mint) = spec.vaults()[draw.below(2)];
                let program = world.mints.get(&mint).map_or(TOKEN_PROGRAM, |a| a.owner);
                let b = BalanceWrite {
                    account: vault,
                    mint,
                    wallet: key,
                    token_program: program,
                    amount: draw.next() % 1_000_000,
                    before: None,
                    slot,
                    tx_index: tx,
                };
                w.put_balance(&b);
                let tx = TxSeen {
                    signature: [(slot as u8) ^ (tx as u8).wrapping_mul(0x5B); 64],
                    slot,
                    index: tx,
                    ok: true,
                    keys: Vec::new(),
                    writable: Vec::new(),
                    signers: None,
                    instructions: Vec::new(),
                    balances: vec![b],
                };
                f.transaction(w, &tx);
            }
            // A mint: written again, closed, or back; at another supply;
            // of Token-2022, with a fee, another one, or paused.
            8 => {
                let m = mint(draw.below(10));
                match draw.below(5) {
                    0 => {
                        world.chain.gone(m);
                    }
                    1 | 2 => {
                        if let Some(a) = world.mints.get(&m).cloned() {
                            let mut made = if a.owner == TOKEN_2022_PROGRAM {
                                Mint::token_2022(6)
                                    .with_fee((draw.below(4) * 100) as u16, u64::MAX)
                                    .pausable(draw.odds(10))
                            } else {
                                Mint::spl(6)
                            };
                            made.supply = draw.next();
                            world.mints.insert(m, made.account());
                            world.chain.put(m, made.account());
                        }
                    }
                    3 => {
                        // Its supply alone.
                        if let Some(a) = world.mints.get_mut(&m) {
                            let mut data = a.data.to_vec();
                            data[36..44].copy_from_slice(&draw.next().to_le_bytes());
                            a.data = data.into();
                            world.chain.put(m, a.clone());
                        }
                    }
                    _ => {
                        if let Some(a) = world.mints.get(&m) {
                            world.chain.put(m, a.clone());
                        }
                    }
                }
                put(w, f, world, &[m], slot);
            }
            // An array of a walking pool, or a vault of one: as it is, or
            // closed.
            9 => {
                if let Spec::Walk(s) = &spec {
                    let keys = spec.accounts();
                    let one = keys[1 + draw.below(keys.len() - 1)];
                    if draw.odds(20) {
                        world.chain.gone(one);
                    } else {
                        s.put(&mut world.chain);
                    }
                    put(w, f, world, &[one], slot);
                }
            }
            // A curve that does not name its coin, and an account nobody
            // claims.
            10 => {
                let curve = world.curves[draw.below(2)];
                let key = curve.put(&mut world.chain);
                put(w, f, world, &[key, curve.coin], slot);
                let nobody = address(&format!("nobody {}", draw.below(5)));
                world
                    .chain
                    .put(nobody, account(address("nobody's"), vec![1; 9], 1));
                put(w, f, world, &[nobody], slot);
            }
            // The config: written again with other bytes, closed, or back.
            12 => {
                match draw.below(3) {
                    0 => {
                        world.chain.gone(CONFIG);
                    }
                    _ => {
                        world.chain.put(CONFIG, config(draw.below(4) as u8));
                    }
                }
                put(w, f, world, &[CONFIG], slot);
            }
            // A hole in what the feed gave, and its repair done; a slot
            // the chain left, and its writes read again.
            _ => match draw.below(4) {
                0 => w.gap(&Gap {
                    last: slot,
                    resume: slot + 1,
                    cause: GapCause::Detached,
                }),
                1 => {
                    let covered = w.store().coverage().covered_since;
                    w.repaired(covered);
                }
                2 => {
                    w.dead(slot.saturating_sub(draw.below(4) as u64));
                }
                _ => {
                    let dead = w.store().dead_slots();
                    if let Some(at) = (!dead.is_empty()).then(|| dead[draw.below(dead.len())]) {
                        w.alive(at);
                    }
                }
            },
        }
    }
}

/// One replay of `steps` boundaries on the venues of `venues`, from
/// `seed`: the boundaries compared, and the first that differed.
fn replay(venues: [&'static dyn Venue; 4], seed: u64, steps: u64) -> Both {
    let registry = Arc::new(Registry::new(venues).unwrap());
    let ledger = Arc::new(Ledger::new(None, &dad_store::PARTS).unwrap().0);
    let (notes, ids) = Ledger::new(None, &[NOTES]).unwrap();
    let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
    let store = Arc::new(Store::new(ledger.clone(), &[], 8));
    let index = Index::new(
        registry.clone(),
        store.clone(),
        ledger,
        dir,
        &IndexSettings {
            hubs: vec![mint(0)],
            ..IndexSettings::default()
        },
    );
    let mut both = Both {
        real: index.follower().unwrap(),
        index,
        model: Model::new(registry),
        compared: 0,
        differs: None,
        said: BTreeMap::new(),
        states: 0,
        stood: 0,
        supplied: 0,
        untrue: Vec::new(),
    };
    let mut draw = Draw(seed);
    let mut world = World::new(&mut draw);
    let mut w = store.writer().unwrap();
    for slot in 1..=steps {
        step(&mut w, &mut both, &mut world, &mut draw, slot);
        if both.differs.is_some() || !both.untrue.is_empty() {
            break;
        }
    }
    both
}

/// What differs between two censuses, briefly.
fn difference(index: &Census, model: &Census) -> String {
    for (a, b) in index.pools.iter().zip(&model.pools) {
        if a != b {
            return format!("index {a:#?}\nmodel {b:#?}");
        }
    }
    if index.pools.len() != model.pools.len() {
        let keys = |c: &Census| c.pools.iter().map(|p| p.key).collect::<Vec<_>>();
        return format!("pools: index {:?}\nmodel {:?}", keys(index), keys(model));
    }
    for (a, b) in index.mints.iter().zip(&model.mints) {
        if a != b {
            return format!("index {a:#?}\nmodel {b:#?}");
        }
    }
    format!(
        "mints: index {:?}\nmodel {:?}",
        index.mints.iter().map(|m| m.key).collect::<Vec<_>>(),
        model.mints.iter().map(|m| m.key).collect::<Vec<_>>()
    )
}

/// **At every boundary of a replay the index is its model**, on four
/// draws of each set of venues, 1,200 boundaries each; and every pool
/// answers through its state as on its accounts read one by one, with none
/// read where its state stands.
#[test]
fn at_every_boundary_the_index_is_its_model() {
    let honest: [&'static dyn Venue; 4] = [&KIT_CURVE, &KIT_VAULTS, &KIT_WALK, configured()];
    let no_names: [&'static dyn Venue; 4] =
        [&KIT_CURVE, &VAULTS_NO_NAMES, &WALK_NO_NAMES, configured()];
    let mut compared = 0;
    let mut held = 0;
    let (mut states, mut stood, mut supplied) = (0, 0, 0);
    let mut said: BTreeMap<&'static str, u64> = BTreeMap::new();
    for (name, venues) in [("honest", honest), ("no names", no_names)] {
        for seed in [0x9E37_79B9_7F4A_7C15, 7, 1_000_003, 0xDEAD_BEEF] {
            let both = replay(venues, seed, 1_200);
            if let Some((at, index, model)) = &both.differs {
                panic!(
                    "{name}, seed {seed}: boundary {at} differs\n{}",
                    difference(index, model)
                );
            }
            if let Some(untrue) = both.untrue.first() {
                panic!(
                    "{name}, seed {seed}: at boundary {}, {untrue}",
                    both.compared
                );
            }
            states += both.states;
            stood += both.stood;
            supplied += both.supplied;
            compared += both.compared;
            held += both.index.census().pools.len();
            for (word, n) in &both.said {
                *said.entry(word).or_default() += n;
            }
        }
    }
    assert!(compared >= 8 * 1_200, "{compared} boundaries compared");
    assert!(held > 0, "the replays hold pools at their end");
    // Most states stand; those whose mint or config moved do not until
    // they are published again.
    println!("{stood} of {states} states stood, {supplied} through a supply");
    assert!(supplied > 1_000, "{supplied}");
    assert!(stood * 2 > states && stood < states, "{stood} of {states}");
    println!("{compared} boundaries; what the index said of its pools: {said:?}");
    for word in ["trades", "stopped", "missing", "absent", "gated", "refused"] {
        assert!(said.get(word).is_some_and(|n| *n > 100), "{word}: {said:?}");
    }
}

/// An index of the kit's venues and [`Configured`], on a store of no
/// limit: the index, the store.
fn configured_index() -> (Arc<Index>, Arc<Store>) {
    let venues: [&'static dyn Venue; 4] = [&KIT_CURVE, &KIT_VAULTS, &KIT_WALK, configured()];
    let registry = Arc::new(Registry::new(venues).unwrap());
    let ledger = Arc::new(Ledger::new(None, &dad_store::PARTS).unwrap().0);
    let (notes, ids) = Ledger::new(None, &[NOTES]).unwrap();
    let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
    let store = Arc::new(Store::new(ledger.clone(), &[], 8));
    let index = Index::new(
        registry,
        store.clone(),
        ledger,
        dir,
        &IndexSettings::default(),
    );
    (index, store)
}

/// Writes `keys` of `chain` at `slot` into the store and tells `f`, then
/// the slot and a boundary.
fn feed_index(
    w: &mut Writer<'_>,
    f: &mut IndexFollower,
    chain: &Chain,
    keys: &[Address],
    slot: u64,
) {
    for key in keys {
        let account = match Accounts::get(chain, key) {
            Held::Present(account) => account,
            _ => Account {
                data: Vec::new().into(),
                owner: Address::default(),
                lamports: 0,
            },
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

/// How many pools the index holds, by what it says of them.
fn said(index: &Index) -> BTreeMap<String, usize> {
    let mut said = BTreeMap::new();
    for pool in index.census().pools {
        *said.entry(format!("{:?}", pool.status)).or_default() += 1;
    }
    said
}

/// **A hundred thousand pools wait for it, and
/// all open when it comes.** Every pool of a venue whose quotes read a
/// config is held, its vaults and mints too, and the config is not: every
/// one misses it. It is written once: at the next boundary every one
/// trades.
#[test]
fn a_hundred_thousand_pools_waiting_for_a_config_all_trade_when_it_comes() {
    const POOLS: usize = 100_000;
    let (index, store) = configured_index();
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let (m, n) = (mint(1), mint(2));
    let mut chain = Chain::new();
    // Each pool's vaults at made-up addresses: no address derived.
    let made = VaultsSpec::new(address("rebuild configured pool"), m, n, [1_000, 1_000]);
    let mut keys = Vec::with_capacity(3 * POOLS + 2);
    for at in 0..POOLS {
        let mut bytes = [0u8; 32];
        bytes[..8].copy_from_slice(&(at as u64).to_le_bytes());
        bytes[31] = 0xC0;
        let mut spec = made;
        spec.key = Address::new_from_array(bytes);
        bytes[30] = 1;
        spec.state.base_vault = Address::new_from_array(bytes);
        bytes[30] = 2;
        spec.state.quote_vault = Address::new_from_array(bytes);
        Spec::Config(spec).put(&mut chain);
        keys.extend([spec.key, spec.state.base_vault, spec.state.quote_vault]);
    }
    keys.extend([m, n]);
    feed_index(&mut w, &mut f, &chain, &keys, 10);
    let missing = format!("{:?}", Status::Missing(CONFIG));
    assert_eq!(said(&index), BTreeMap::from([(missing, POOLS)]));
    chain.put(CONFIG, config(1));
    feed_index(&mut w, &mut f, &chain, &[CONFIG], 11);
    let trades = format!("{:?}", Status::Trades);
    assert_eq!(said(&index), BTreeMap::from([(trades, POOLS)]));
}

/// **A config that goes and comes back**: the pools that read it trade;
/// once it is closed its absence is held, which their module reads: they
/// trade on, each quote refused `absent` with the config, and price once
/// it is back; written again with other bytes, they trade on, and price
/// as the config is now.
#[test]
fn a_config_that_goes_and_comes_back_is_missed_then_read() {
    let (index, store) = configured_index();
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let specs: Vec<VaultsSpec> = (0..3)
        .map(|n| {
            VaultsSpec::new(
                address(&format!("rebuild goes and comes {n}")),
                mint(n),
                mint(n + 3),
                [1_000_000, 1_000_000],
            )
        })
        .collect();
    let mut keys = vec![CONFIG];
    chain.put(CONFIG, config(0));
    for spec in &specs {
        Spec::Config(*spec).put(&mut chain);
        keys.extend([
            spec.key,
            spec.state.base_vault,
            spec.state.quote_vault,
            spec.state.base,
            spec.state.quote,
        ]);
    }
    feed_index(&mut w, &mut f, &chain, &keys, 10);
    let trades = format!("{:?}", Status::Trades);
    assert_eq!(said(&index), BTreeMap::from([(trades.clone(), 3)]));
    chain.gone(CONFIG);
    feed_index(&mut w, &mut f, &chain, &[CONFIG], 11);
    assert_eq!(said(&index), BTreeMap::from([(trades.clone(), 3)]));
    for spec in &specs {
        let ids = [spec.state.base, spec.state.quote].map(|m| index.mint(&m).unwrap());
        let mut edges = dad_search::market::Edges::new();
        assert_eq!(index.pair(ids[0], ids[1], &mut edges), 1);
        let pin = index.pool(edges[0].pool).unwrap();
        let held = pin.held();
        let q = Query {
            accounts: held.accounts,
            clock: &CLOCK,
            input: spec.state.base,
            amount: 40_000,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        };
        assert_eq!(held.pool.quote(&q), Err(Refusal::Absent(CONFIG)));
    }
    chain.put(CONFIG, config(1));
    feed_index(&mut w, &mut f, &chain, &[CONFIG], 12);
    assert_eq!(said(&index), BTreeMap::from([(trades.clone(), 3)]));
    // Read live: written again, every state reads the new bytes.
    chain.put(CONFIG, config(2));
    feed_index(&mut w, &mut f, &chain, &[CONFIG], 13);
    assert_eq!(said(&index), BTreeMap::from([(trades, 3)]));
    let fingerprint = dad_index::fingerprint(&Held::Present(config(2)));
    for pool in index.census().pools {
        let read = pool.reads.iter().find(|(k, ..)| *k == CONFIG).unwrap();
        assert_eq!(
            (read.1, read.2),
            (dad_index::Read::Present(13), fingerprint)
        );
    }
}

/// A venue whose pools name no mint and whose open reads [`CONFIG`], as a
/// curve whose config says its quote mint.
struct Nameless {
    info: &'static Info,
}

fn nameless() -> &'static dyn Venue {
    static VENUE: OnceLock<&'static Nameless> = OnceLock::new();
    *VENUE.get_or_init(|| {
        let info: &'static Info = Box::leak(Box::new(Info {
            id: VenueId(4_002),
            name: "RebuildNameless",
            label: "Rebuild Nameless",
            ..*configured().info()
        }));
        Box::leak(Box::new(Nameless { info }))
    })
}

impl Venue for Nameless {
    fn info(&self) -> &'static Info {
        self.info
    }

    fn names(&self, _role: Role, _data: &[u8]) -> Option<Named> {
        None
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        accounts.owned(&CONFIG, &CONFIG_PROGRAM)?;
        configured().open(at, accounts)
    }

    fn row(&self) -> Row {
        KIT_VAULTS.row()
    }
}

/// **A config whose ask was let go for room is asked again**: a pool that
/// names no mint waits for the config its open reads, and asks for it. More
/// asks than [`dad_index::ASKED`] come before a caller takes it, and it is
/// let go unread. The pool is written again, then another of the same
/// config: the config is asked for (red: never again, both unpublished).
#[test]
fn a_config_whose_ask_was_let_go_is_asked_again() {
    let venues: [&'static dyn Venue; 2] = [&KIT_VAULTS, nameless()];
    let registry = Arc::new(Registry::new(venues).unwrap());
    let ledger = Arc::new(Ledger::new(None, &dad_store::PARTS).unwrap().0);
    let (notes, ids) = Ledger::new(None, &[NOTES]).unwrap();
    let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
    let store = Arc::new(Store::new(ledger.clone(), &[], 8));
    let index = Index::new(
        registry,
        store.clone(),
        ledger,
        dir,
        &IndexSettings::default(),
    );
    let mut w = store.writer().unwrap();
    let mut f = index.follower().unwrap();
    let mut chain = Chain::new();
    let pool = |n: u8| {
        VaultsSpec::new(
            address(&format!("nameless {n}")),
            mint(1),
            mint(2),
            [1_000, 1_000],
        )
    };
    for n in 0..2 {
        Spec::Config(pool(n)).put(&mut chain);
    }
    let first = pool(0).key;
    feed_index(&mut w, &mut f, &chain, &[first], 10);
    assert!(index.fetch_asked(&CONFIG), "asked once");
    let mut keys = Vec::new();
    for n in 0..dad_index::ASKED {
        let own = VaultsSpec::new(
            address(&format!("nameless crowd {n}")),
            address(&format!("nameless crowd base {n}")),
            address(&format!("nameless crowd quote {n}")),
            [1_000, 1_000],
        );
        Spec::Vaults(own).put(&mut chain);
        keys.push(own.key);
    }
    feed_index(&mut w, &mut f, &chain, &keys, 11);
    assert!(index.fetch_dropped() > 0);
    assert!(!index.fetch_asked(&CONFIG), "let go for room");
    index.fetch_some(dad_index::ASKED, &mut Vec::new());
    assert_eq!(index.fetch_waiting(), 0);
    feed_index(&mut w, &mut f, &chain, &[first], 12);
    let again = index.fetch_asked(&CONFIG);
    feed_index(&mut w, &mut f, &chain, &[pool(1).key], 13);
    let other = index.fetch_asked(&CONFIG);
    assert_eq!(
        (again, other),
        (true, true),
        "asked again by its pool, by another"
    );
}

/// The index a [`Watching`] venue reads while it is opened.
static WATCHED: OnceLock<Arc<Index>> = OnceLock::new();
/// What it read: each pool opened, with the epoch and the list's length
/// of [`WATCHED_MINT`] at that moment.
static READ: std::sync::Mutex<Vec<(Address, u32, usize)>> = std::sync::Mutex::new(Vec::new());
const WATCHED_MINT: Address = address("rebuild watched mint");

/// **The kit's pools of vaults, read by a reader in the middle of a
/// boundary**: each time a pool is opened, what the index answers of
/// [`WATCHED_MINT`] (its epoch, and how many pools its list holds) is
/// noted, as a reader on another thread could see it.
struct Watching;

static WATCHING: Watching = Watching;

impl Venue for Watching {
    fn info(&self) -> &'static Info {
        KIT_VAULTS.info()
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        KIT_VAULTS.names(role, data)
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        KIT_VAULTS.trading(role, data)
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        use dad_search::market::{Edges, Market};
        if let Some(index) = WATCHED.get() {
            if let Some(mint) = index.mint(&WATCHED_MINT) {
                let n = index.edges(mint, &mut Edges::new());
                let mut read = READ.lock().unwrap_or_else(|e| e.into_inner());
                read.push((at.pool, index.epoch(mint), n));
            }
        }
        KIT_VAULTS.open(at, accounts)
    }

    fn row(&self) -> Row {
        KIT_VAULTS.row()
    }
}

/// **A reader in the middle of a boundary never holds a mint's new epoch
/// with its old list**: in one boundary a pool comes to the mint's list
/// and another pool is opened after it; what a reader saw then is the
/// old epoch with the old list, and after the boundary the new epoch
/// comes with the new list.
#[test]
fn a_mints_epoch_moves_after_its_list() {
    use dad_search::market::{Edges, Market};
    let venues: [&'static dyn Venue; 3] = [&KIT_CURVE, &WATCHING, &KIT_WALK];
    let registry = Arc::new(Registry::new(venues).unwrap());
    let ledger = Arc::new(Ledger::new(None, &dad_store::PARTS).unwrap().0);
    let (notes, ids) = Ledger::new(None, &[NOTES]).unwrap();
    let dir = Arc::new(MemoryDirectory::new(Arc::new(notes), ids[0]));
    let store = Arc::new(Store::new(ledger.clone(), &[], 8));
    let index = Index::new(
        registry,
        store.clone(),
        ledger,
        dir,
        &IndexSettings::default(),
    );
    assert!(WATCHED.set(index.clone()).is_ok());
    let mut f = index.follower().unwrap();
    let mut w = store.writer().unwrap();
    let mut chain = Chain::new();
    let b = address("rebuild watched b");
    let first = VaultsSpec::new(
        address("rebuild watched p"),
        WATCHED_MINT,
        b,
        [1_000, 2_000],
    );
    let comes = VaultsSpec::new(
        address("rebuild watched q"),
        WATCHED_MINT,
        b,
        [3_000, 4_000],
    );
    let after = VaultsSpec::new(
        address("rebuild watched o"),
        address("rebuild watched c"),
        address("rebuild watched d"),
        [5, 6],
    );
    for spec in [&first, &comes, &after] {
        spec.put(&mut chain);
    }
    let all = |s: &VaultsSpec| {
        vec![
            s.key,
            s.state.base_vault,
            s.state.quote_vault,
            s.state.base,
            s.state.quote,
        ]
    };
    feed_index(&mut w, &mut f, &chain, &all(&first), 10);
    let mint = index.mint(&WATCHED_MINT).unwrap();
    let before = (index.epoch(mint), index.edges(mint, &mut Edges::new()));
    // One boundary: `comes` (numbered first) into the mint's list, then
    // `after` opened.
    let mut keys = all(&comes);
    keys.extend(all(&after));
    READ.lock().unwrap_or_else(|e| e.into_inner()).clear();
    feed_index(&mut w, &mut f, &chain, &keys, 11);
    let now = (index.epoch(mint), index.edges(mint, &mut Edges::new()));
    let read = READ.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let between = read
        .iter()
        .find(|(k, ..)| *k == after.key)
        .map(|(_, epoch, n)| (*epoch, *n))
        .unwrap();
    assert_eq!(before.1, 1);
    assert_eq!(now.1, 2);
    assert_ne!(before.0, now.0, "the list changed: the epoch moved");
    assert_eq!(
        between, before,
        "in the middle of the boundary, the old epoch and the old list"
    );
}
