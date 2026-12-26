//! **A router's start**: every part made and checked before a thread runs.

use std::fmt;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use dad_budget::{BudgetError, Ledger, PartId, PartSpec};
use dad_cold::Directory;
use dad_index::{Index, IndexSettings, RANK_EVERY};
use dad_ingest::{inbox, queue, QUEUE_BYTES};
use dad_search::route::VenueSet;
use dad_source::{Abilities, Feed, OwnerFilter, Reader, Stop, Want, WantCell};
use dad_store::{RowId, Store};
use dad_token::address::{SYSTEM_PROGRAM, TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_venue::{Address, Registry, RegistryError};

#[cfg(test)]
use crate::ctx::Task;
use crate::ctx::{Ctx, Tasks};
use crate::deploy::Deploy;
use crate::extras::Extras;
use crate::module::{part_of, Module, Tapped};
use crate::profile::Profile;
use crate::ready::{self, Readiness, Warm};
use crate::settings::Settings;
use crate::tasks::{
    chain::Chain, cold::Cold, crew::Crew, fresh::Fresh, repair::Repair, selfcheck::SelfCheck,
    snapshot::Snapshot, stream::Streams, trial::Trial, verify::Verify, Times,
};
use crate::threads::{FeedSink, Following, Running, Threads};
use crate::Router;

/// **The most modules a router registers**: the places of a search's set
/// of venues.
pub const MOST_MODULES: usize = VenueSet::PLACES as usize;

/// The most feeds a router follows: the feed of record and one on standby.
pub const MOST_FEEDS: usize = 2;

/// The owner of the sysvars.
const SYSVAR_OWNER: Address =
    Address::from_str_const("Sysvar1111111111111111111111111111111111111");

/// **Why a router does not start**, named.
#[derive(Debug)]
#[non_exhaustive]
pub enum StartError {
    /// More modules than [`MOST_MODULES`].
    Modules(usize),
    /// Modules that cannot be in one build.
    Registry(RegistryError),
    /// More feeds than [`MOST_FEEDS`].
    Feeds(usize),
    /// A setting this router cannot run with: the key, and why.
    Setting { key: &'static str, why: String },
    /// The ledger's parts do not fit under the limit.
    Budget(BudgetError),
    /// A structure asked for a part of the ledger the router did not
    /// declare: it would count nothing.
    Undeclared(String),
    /// What this router does not do yet.
    Unsupported(&'static str),
    /// The build's dialect writes a label a request does not read as that
    /// venue: it names another, or none. The venue, the label, and the
    /// other venue's name, or "none".
    Label {
        venue: &'static str,
        label: &'static str,
        other: &'static str,
    },
    /// A thread that could not be made.
    Thread(String),
    /// The modules' decoders cannot be in one build, or one reads another
    /// program than its venue's.
    Decoders(String),
}

impl fmt::Display for StartError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            StartError::Modules(n) => write!(
                f,
                "{n} modules, and a router registers {MOST_MODULES} at most"
            ),
            StartError::Registry(e) => write!(f, "the modules cannot be in one build: {e}"),
            StartError::Feeds(n) => write!(
                f,
                "{n} feeds, and a router follows one and one more on standby"
            ),
            StartError::Setting { key, why } => write!(f, "{key}: {why}"),
            StartError::Budget(e) => write!(f, "{e}"),
            StartError::Undeclared(name) => write!(
                f,
                "the part {name} of the ledger is not declared: what it holds would be counted nowhere"
            ),
            StartError::Unsupported(what) => write!(f, "{what}"),
            StartError::Label {
                venue,
                label,
                other,
            } => write!(
                f,
                "the dialect labels {venue} \"{label}\", which names {other} too"
            ),
            StartError::Thread(e) => write!(f, "a thread could not be made: {e}"),
            StartError::Decoders(e) => write!(f, "the modules' decoders: {e}"),
        }
    }
}

impl std::error::Error for StartError {}

/// **Every part of the ledger a router declares**, but its modules' taps':
/// the store's (its rows and their bytes, and the ring of balances that
/// wait for their row, declared beside them), the index's, the wallets'
/// addresses its threads keep ([`crate::addresses`]), each task's (the
/// directory's where it is in memory among them), then the build's own
/// ([`Extras::parts`]).
pub(crate) fn parts(settings: &Settings, tasks: &Tasks, extras: &Extras) -> Vec<PartSpec> {
    let mut parts = dad_store::PARTS.to_vec();
    parts.push(dad_store::BALANCES);
    parts.extend(dad_index::PARTS.map(|p| kept(settings, p)));
    parts.push(crate::addresses::part());
    for task in tasks.each() {
        parts.extend(task.parts());
    }
    parts.extend(extras.parts.iter().copied());
    parts
}

/// **The index's part `p`, the states kept before trades sized** by
/// `selfcheck.kept_mib`; any other as the index declares it.
fn kept(settings: &Settings, p: PartSpec) -> PartSpec {
    if p.name != dad_index::BEFORE.name {
        return p;
    }
    PartSpec {
        bound: dad_budget::Bound::Bytes(settings.selfcheck.kept_mib << 20),
        ..p
    }
}

/// **What a start takes beside its arguments**: how often readiness is
/// kept, and, in a test of this crate, more tasks.
pub(crate) struct Inside {
    pub every: Duration,
    /// The times the tasks keep.
    pub times: Times,
    #[cfg(test)]
    pub tasks: Vec<Box<dyn Task>>,
    /// The index's bound on the addresses of pools forgotten: a test's
    /// own, lower.
    pub forgot: usize,
}

impl Default for Inside {
    fn default() -> Inside {
        Inside {
            every: ready::EVERY,
            times: Times::default(),
            #[cfg(test)]
            tasks: Vec::new(),
            forgot: dad_index::FORGOT,
        }
    }
}

/// **The owners a router's store numbers**, in its order: the registry's
/// programs and what they load, the token and system programs, the
/// loaders, the sysvars' owner; each once. A tool that fills a store the
/// way a router does numbers it with these.
pub fn store_owners(registry: &Registry) -> Vec<Address> {
    let mut out: Vec<Address> = Vec::new();
    let loaders = [
        dad_wire::consts::BPF_LOADER_UPGRADEABLE,
        dad_wire::consts::BPF_LOADER,
        dad_wire::consts::BPF_LOADER_DEPRECATED,
    ]
    .map(Address::new_from_array);
    let programs = registry.venues().iter().flat_map(|v| {
        let info = v.info();
        std::iter::once(info.program)
            .chain(info.pool_owners())
            .chain(info.also_loads.iter().map(|(p, _)| *p))
    });
    for owner in programs
        .chain([TOKEN_PROGRAM, TOKEN_2022_PROGRAM, SYSTEM_PROGRAM])
        .chain(loaders)
        .chain([SYSVAR_OWNER])
    {
        if !out.contains(&owner) {
            out.push(owner);
        }
    }
    out
}

/// **The structures of a router**: its ledger and each part's number,
/// its store, its directory and its index.
pub(crate) struct Made {
    pub ledger: Arc<Ledger>,
    pub ids: Vec<PartId>,
    pub store: Arc<Store>,
    pub dir: Arc<dyn Directory>,
    pub index: Arc<Index>,
}

/// Makes the ledger of `specs`, then the store, the directory and the
/// index on it; refused where a structure asked for a part `specs` does
/// not declare.
pub(crate) fn make(
    settings: &Settings,
    registry: &Arc<Registry>,
    cold: &mut Cold,
    specs: &[PartSpec],
    forgot: usize,
) -> Result<Made, StartError> {
    let (ledger, ids) = Ledger::new(settings.memory.max_gb, specs).map_err(StartError::Budget)?;
    // The store admits a new pool only with room beside the fixed parts: a
    // state tier under its least is refused here, not at the first account
    // the store could not admit.
    if let Some(rows) = ledger.part(dad_store::ROWS.name) {
        let tier = ledger.bound(rows);
        if tier < dad_store::STATE_LEAST {
            return Err(StartError::Setting {
                key: "memory.max_gb",
                why: format!(
                    "leaves the accounts {tier} bytes beside the other parts, and the store needs {} \
                     to admit a new pool: raise it",
                    dad_store::STATE_LEAST
                ),
            });
        }
    }
    let ledger = Arc::new(ledger);
    let store = Arc::new(Store::new(
        ledger.clone(),
        &store_owners(registry),
        RowId::SHARDS,
    ));
    let dir = cold.directory(&ledger)?;
    let index = Index::new(
        registry.clone(),
        store.clone(),
        ledger.clone(),
        dir.clone(),
        &IndexSettings {
            hubs: settings.route.hubs.clone(),
            stopped_slots: settings.guard.stopped_slots,
            forgot,
            rates: settings.route.between_busy,
            rates_time: dad_index::RATES_TIME,
            ..IndexSettings::default()
        },
    );
    if let Some(name) = ledger.undeclared().into_iter().next() {
        return Err(StartError::Undeclared(name));
    }
    Ok(Made {
        ledger,
        ids,
        store,
        dir,
        index,
    })
}

/// How many accounts the index is told of between two looks at the stop.
const TOLD_BETWEEN_LOOKS: usize = 1_024;

/// **What the tasks loaded (a snapshot), told to the index** as the
/// writer's loop would tell it, each account in the order of the
/// addresses, then one boundary: the index opens every pool the store
/// holds and wants what each reads, as a rebuild of the store would
/// (`dad_index::Index::from_store`), before the feed says anything. Told
/// to nobody, a loaded pool was held by no index until the feed or the
/// repair wrote one of its accounts again, and a balance of a vault no
/// pool wanted yet waited two slots and went.
///
/// The index alone is told: a module's tap watches the writes of its
/// accounts as they are applied ([`crate::Tap`]), and a task what the feed
/// and the reads write; what a file held is neither. A stop cuts the pass
/// short, looked at every [`TOLD_BETWEEN_LOOKS`] accounts: on millions of
/// accounts it takes tens of seconds. Whether it was told whole.
fn told_what_was_loaded(
    w: &mut dad_store::Writer<'_>,
    index: &mut dad_index::IndexFollower,
    stop: &Stop,
) -> bool {
    use dad_ingest::Follower as _;
    let store = w.store();
    let keys = store.keys();
    if keys.is_empty() {
        return true;
    }
    for (n, key) in keys.into_iter().enumerate() {
        if n % TOLD_BETWEEN_LOOKS == 0 && stop.is_stopped() {
            return false;
        }
        let dad_store::Got::Present(account, slot, at) = store.get(&key) else {
            continue;
        };
        let write = dad_source::AccountWrite {
            key,
            owner: account.owner,
            lamports: account.lamports,
            data: account.data,
            slot,
            order: dad_source::WriteOrder::UNKNOWN,
            cause: None,
        };
        index.written(w, &dad_store::Put::New(at), &write);
    }
    index.boundary(w);
    true
}

fn thread(e: std::io::Error) -> StartError {
    StartError::Thread(e.to_string())
}

impl Router {
    /// **Starts a router** of `modules`, with `settings`, following the
    /// first of `feeds` (a second is the standby), reading from `reader`,
    /// noting its pools in `dir` (`None`: the router's own, in memory, a
    /// part of its ledger, until a folder is set and the directory on disk
    /// exists), with the extras of its build.
    ///
    /// Before any thread runs: the modules are 256 at most and fit in one
    /// build; the settings and the feeds' abilities are what this router
    /// can run with; the ledger's parts fit under the limit, and every part
    /// a structure asks for is declared. Then the writer loads what each
    /// task keeps (a snapshot), readiness and each task start, and the
    /// router is returned with its first verdict, red until the feed wrote
    /// the store; the writer tells its index what was loaded, which a stop
    /// cuts short, and the feeds start once it did.
    pub fn start(
        modules: Vec<Module>,
        settings: Settings,
        feeds: Vec<Box<dyn Feed>>,
        reader: Arc<dyn Reader>,
        dir: Option<Box<dyn Directory>>,
        extras: Extras,
    ) -> Result<Router, StartError> {
        begin(
            modules,
            settings,
            feeds,
            reader,
            dir,
            extras,
            Inside::default(),
        )
    }
}

/// **Each label the build's dialect writes names its own venue**: what a
/// request reads that label as ([`dad_api::labels::Venues::named`]) is
/// that venue. A label that names another, or names none, stops the start.
fn labels_are_their_own(
    registry: &Registry,
    dialect: Option<&dyn dad_api::Dialect>,
) -> Result<(), StartError> {
    let Some(dialect) = dialect else {
        return Ok(());
    };
    let infos: Vec<&'static dad_venue::Info> =
        registry.venues().iter().map(|venue| venue.info()).collect();
    let named = dad_api::labels::Venues::new(&infos, dialect);
    if let Some((info, label, other)) = named.mislabelled() {
        return Err(StartError::Label {
            venue: info.name,
            label,
            other: other.map(|venue| venue.name).unwrap_or("none"),
        });
    }
    Ok(())
}

/// [`Router::start`], with what a test of this crate sets.
pub(crate) fn begin(
    modules: Vec<Module>,
    settings: Settings,
    mut feeds: Vec<Box<dyn Feed>>,
    reader: Arc<dyn Reader>,
    dir: Option<Box<dyn Directory>>,
    extras: Extras,
    inside: Inside,
) -> Result<Router, StartError> {
    if modules.len() > MOST_MODULES {
        return Err(StartError::Modules(modules.len()));
    }
    if feeds.len() > MOST_FEEDS {
        return Err(StartError::Feeds(feeds.len()));
    }
    // The venues the instance chooses, each held to its allowlists.
    let modules = crate::allow::chosen(modules, &settings.profile)?;
    let modules = match crate::allow::Allow::of(&settings.profile) {
        Some(allow) => crate::allow::allowed(modules, &allow),
        None => modules,
    };
    let registry =
        Arc::new(Registry::new(modules.iter().map(Module::venue)).map_err(StartError::Registry)?);
    labels_are_their_own(&registry, extras.dialect.as_deref())?;
    let mut tasks = Tasks {
        profile: Profile::new(&settings, &registry)?,
        deploy: Deploy::new(&settings, &registry)?,
        chain: Chain::new(),
        fresh: Fresh::new(),
        repair: Repair::new(),
        snapshot: Snapshot::new(&settings, &registry),
        cold: Cold::new(&settings, dir),
        crew: Crew,
        selfcheck: SelfCheck::new(&settings, &registry, &modules)?,
        verify: Verify::new(&settings, &registry)?,
        trial: Trial::new(&settings, &registry),
        streams: Streams::new(&settings),
        #[cfg(test)]
        more: inside.tasks,
    };
    let abilities: Vec<Abilities> = feeds.iter().map(|f| f.abilities()).collect();
    for task in tasks.each() {
        task.feeds(&abilities)?;
    }
    let standby = (feeds.len() == MOST_FEEDS).then(|| feeds.remove(1));
    tasks.chain.standby(standby)?;

    // One ledger: every structure's parts, the tasks' and the build's,
    // then each tap's.
    let mut specs = parts(&settings, &tasks, &extras);
    let tapped: Vec<_> = modules
        .iter()
        .filter_map(|m| m.tapped().map(|t| (m.venue(), t)))
        .collect();
    specs.extend(tapped.iter().map(|(_, t)| part_of(&***t)));
    let Made {
        ledger,
        ids,
        store,
        dir,
        index,
    } = make(&settings, &registry, &mut tasks.cold, &specs, inside.forgot)?;
    crate::addresses::charge(&ledger);
    let first_tap = specs.len() - tapped.len();
    let taps: Vec<(&'static dyn dad_venue::Venue, Arc<Tapped>)> = tapped
        .iter()
        .zip(&ids[first_tap..])
        .map(|((venue, tap), id)| (*venue, Arc::new(Tapped::new(Arc::clone(tap), *id))))
        .collect();
    let follower = index
        .follower()
        .ok_or(StartError::Unsupported("an index whose follower was taken"))?;

    let mut want = Want::default();
    for task in tasks.each() {
        task.watch(&mut want);
    }
    let mints = ask_mints(&mut want, &abilities);
    if mints {
        ask_vaults(&mut want, &abilities, &registry);
    }
    // The router holds the queue's sending side as long as it lives: a
    // feed that ends does not end the writer, which applies what other
    // threads post until it is told to stop.
    // The writer's loop as dad-ingest gives it: a change to its face (how
    // its queue is made and counted, a second input) is made here too.
    // The writer plans a hole's repair by its blocks where the node gives
    // them: whether it does is the reader's to say.
    let record = abilities.first().cloned().unwrap_or_default();
    let (queue, sink) = queue(QUEUE_BYTES);
    let queue = queue
        .abilities(Abilities {
            blocks: reader.abilities().blocks,
            ..record
        })
        .mints(mints);
    let (inbox, poster) = inbox();
    let repairs = inbox.repairs();
    let panics = Arc::new(AtomicU64::new(0));
    let threads = Threads::new(panics.clone()).map_err(thread)?;
    // From here, a start that fails or unwinds stops what it started.
    let mut running = Running {
        threads: threads.clone(),
        stop: Stop::new(),
        writer: None,
        feeds: Vec::new(),
    };
    let calls = crate::quote::Calls::new(&settings, &modules);
    let ctx = Arc::new(Ctx {
        settings,
        registry,
        modules,
        taps: taps.iter().map(|(_, t)| t.clone()).collect(),
        ledger,
        store,
        index,
        dir,
        reader,
        poster,
        repairs,
        queue: Arc::new(Mutex::new(sink)),
        want: Arc::new(WantCell::new(want)),
        extras,
        warm: Arc::new(Warm::default()),
        ready: Readiness::new(inside.every),
        times: inside.times,
        panics,
        threads,
        stop: running.stop.clone(),
        tasks,
        calls,
    });
    let following = Following {
        index: follower,
        taps,
        atas: dad_token::pda::Atas::default(),
        ctx: ctx.clone(),
    };
    let (store, stop) = (ctx.store.clone(), ctx.stop.clone());
    // What each task gives the store first, on the writer's thread before
    // its loop; the router is returned once it is done. The index is then
    // told what was loaded, which a stop cuts short, and the feed starts
    // once it was.
    let (loaded, load) = std::sync::mpsc::channel::<()>();
    let (told, tell) = std::sync::mpsc::channel::<()>();
    let writer = running
        .threads
        .spawn("dad-writer", move || match store.writer() {
            Some(mut writer) => {
                let ctx = following.ctx.clone();
                for task in ctx.tasks.each() {
                    task.load(&ctx, &mut writer);
                }
                drop(loaded);
                let mut following = following;
                // The rates of every busy mint are worked out whole here,
                // where no slot waits for the writer yet.
                following.ctx.index.settle();
                told_what_was_loaded(&mut writer, &mut following.index, &stop);
                drop((ctx, told));
                dad_ingest::run(queue, inbox, writer, following, stop)
            }
            None => dad_ingest::Stopped::default(),
        });
    match writer {
        Ok(writer) => running.writer = Some(writer),
        Err(e) => return Err(running.fail(thread(e))),
    }
    // Ends when the writer let its side go: loaded, or gone.
    let _ = load.recv();
    if let Some(feed) = feeds.pop() {
        let sink = FeedSink {
            queue: ctx.queue.clone(),
            warm: ctx.warm.clone(),
            ctx: ctx.clone(),
            refused: false,
        };
        let (want, stop, told) = (ctx.want.clone(), ctx.stop.clone(), ctx.clone());
        let spawned = running.threads.spawn("dad-feed", move || {
            // Ends when the writer let its side go: the index told what
            // was loaded, or a stop cut it short, or the writer gone.
            let _ = tell.recv();
            for task in told.tasks.each() {
                task.feed_started();
            }
            let ended = feed.run(want, Box::new(sink), stop);
            for task in told.tasks.each() {
                task.feed_ended(&ended);
            }
            ended
        });
        match spawned {
            Ok(feed) => running.feeds.push(feed),
            Err(e) => return Err(running.fail(thread(e))),
        }
    }
    ready::start(&ctx);
    ranks(&ctx);
    for task in ctx.tasks.each() {
        if let Err(e) = task.spawn(&ctx, &ctx.threads) {
            return Err(running.fail(e));
        }
    }
    Ok(Router {
        ctx,
        running: Some(running),
    })
}

/// **The index's ranker** ([`dad_index::Ranker`]): a pass every
/// [`RANK_EVERY`] on blocking work, never on a thread that answers a
/// quote, until the router stops.
fn ranks(ctx: &Arc<Ctx>) {
    let Some(ranker) = ctx.index.ranker() else {
        return;
    };
    let (task, timer) = (ctx.clone(), ctx.threads.timer());
    ctx.threads.task(async move {
        let ctx = task;
        let mut ranker = Some(ranker);
        while let Some(mut r) = ranker.take() {
            ranker = ctx
                .threads
                .blocking(move || {
                    r.pass(Instant::now());
                    r
                })
                .await;
            if ctx.stop.is_stopped() {
                return;
            }
            timer.sleep(RANK_EVERY).await;
        }
    });
}

/// **Asks the feeds for every mint** ([`dad_ingest::lost::mint_filters`]),
/// so that a supply a transaction the feed does not stream moved (a burn)
/// comes as the mint's write, where the router follows the venues'
/// accounts by owner and every feed takes each filter as it is. Past a
/// feed's owner filters they are merged to their owners whole, and a
/// token program's whole is every token account: no mint is asked there,
/// and a mint held long is read again where a transaction moves its
/// tokens, as before. Whether it asked.
fn ask_mints(want: &mut Want, abilities: &[Abilities]) -> bool {
    let mints = dad_ingest::lost::mint_filters();
    let needed = want.owners.len() + mints.len();
    let ask = !want.owners.is_empty()
        && !abilities.is_empty()
        && abilities
            .iter()
            .all(|a| usize::try_from(a.max_owner_filters).is_ok_and(|most| needed <= most));
    if ask {
        want.owners.extend(mints);
    }
    ask
}

/// **Asks the feeds for the vaults the venues' pools share an owner of**
/// ([`dad_venue::Venue::vaults_owner`]), under both token programs: tokens
/// sent straight to a vault move its pool's price in a transaction that
/// names no program followed, and came with the pool's next trade alone.
/// Asked where every mint is ([`ask_mints`]) and each feed takes these
/// filters too as they are. Whether it asked.
fn ask_vaults(want: &mut Want, abilities: &[Abilities], registry: &Registry) -> bool {
    let of = |program, owner: Address| OwnerFilter {
        owner: program,
        prefix: Vec::new(),
        len: None,
        // A token account's owner, after its mint.
        at: Some((32, owner.to_bytes().to_vec())),
    };
    let vaults: Vec<OwnerFilter> = registry
        .venues()
        .iter()
        .filter_map(|v| v.vaults_owner())
        .flat_map(|owner| [TOKEN_PROGRAM, TOKEN_2022_PROGRAM].map(|p| of(p, owner)))
        .collect();
    let needed = want.owners.len() + vaults.len();
    let ask = abilities
        .iter()
        .all(|a| usize::try_from(a.max_owner_filters).is_ok_and(|most| needed <= most));
    if ask {
        want.owners.extend(vaults);
    }
    ask
}

#[cfg(test)]
mod tests {
    use super::*;

    use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};

    /// **Every mint is asked of the feeds only where each takes every
    /// filter as it is**: one more than they take, and a standby that takes
    /// fewer, ask none (red: the filters merged into every token account);
    /// a light profile, with no filter by owner, none either.
    #[test]
    fn every_mint_is_asked_only_where_each_feed_takes_every_filter() {
        let venue = OwnerFilter {
            owner: SYSTEM_PROGRAM,
            prefix: vec![1],
            len: None,
            at: None,
        };
        let full = Want {
            owners: vec![venue],
            ..Want::default()
        };
        let taking = |n: u32| Abilities {
            max_owner_filters: n,
            ..Abilities::baseline()
        };
        let mut want = full.clone();
        assert!(ask_mints(&mut want, &[taking(4)]));
        assert_eq!(want.owners.len(), 4);
        assert_eq!(want.owners[1..], dad_ingest::lost::mint_filters());
        for feeds in [vec![taking(3)], vec![taking(64), taking(3)], vec![]] {
            let mut want = full.clone();
            assert!(!ask_mints(&mut want, &feeds), "{feeds:?}");
            assert_eq!(want, full);
        }
        let mut light = Want::default();
        assert!(!ask_mints(&mut light, &[taking(64)]));
        assert!(light.owners.is_empty());
    }

    /// The kit's venue, the vaults of its pools one address's.
    struct Shared;

    const OWNER: Address = Address::new_from_array([7; 32]);

    impl dad_venue::Venue for Shared {
        fn info(&self) -> &'static dad_venue::Info {
            KIT_VAULTS.info()
        }
        fn open(
            &self,
            at: &dad_venue::Candidate,
            accounts: &dyn dad_venue::Accounts,
        ) -> Result<Arc<dyn dad_venue::Pool>, dad_venue::Refusal> {
            KIT_VAULTS.open(at, accounts)
        }
        fn row(&self) -> dad_venue::Row {
            KIT_VAULTS.row()
        }
        fn vaults_owner(&self) -> Option<Address> {
            Some(OWNER)
        }
    }

    /// **The vaults of a venue whose pools share their owner are asked by
    /// it**, under both token programs, and no other token account; only
    /// where each feed takes the filters as they are; nothing of a venue
    /// that shares none. Red (not asked): tokens sent to a vault are seen
    /// with the pool's next trade.
    #[test]
    fn the_vaults_of_one_owner_are_asked_by_it() {
        let of = |venue: &'static dyn dad_venue::Venue| Registry::new([venue]).unwrap();
        let taking = |n: u32| Abilities {
            max_owner_filters: n,
            ..Abilities::baseline()
        };
        let mut want = Want::default();
        assert!(ask_vaults(&mut want, &[taking(2)], &of(&Shared)));
        let account = |owner: Address| {
            let mut data = vec![0u8; dad_token::account::TOKEN_ACCOUNT_LEN];
            data[32..64].copy_from_slice(&owner.to_bytes());
            data
        };
        for program in [TOKEN_PROGRAM, TOKEN_2022_PROGRAM] {
            let taken = |owner| {
                want.owners
                    .iter()
                    .any(|f| f.takes(&program, &account(owner)))
            };
            assert!(taken(OWNER));
            assert!(!taken(Address::new_from_array([8; 32])));
        }
        let mut full = Want::default();
        assert!(!ask_vaults(
            &mut full,
            &[taking(2), taking(1)],
            &of(&Shared)
        ));
        assert!(full.owners.is_empty());
        assert!(ask_vaults(&mut full, &[taking(2)], &of(&KIT_VAULTS)));
        assert!(full.owners.is_empty(), "a venue that shares none");
    }

    fn registry() -> Arc<Registry> {
        let venues: [&'static dyn dad_venue::Venue; 3] = [&KIT_CURVE, &KIT_VAULTS, &KIT_WALK];
        Arc::new(Registry::new(venues).expect("the kit is one build"))
    }

    /// **`selfcheck.kept_mib` sizes the states kept before trades**: the
    /// ledger's part `index.before` is bound at it, by default the index's
    /// own 8 MiB, and the index's other parts are as it declares them.
    /// Red (the setting not read): 8 MiB at 512.
    #[test]
    fn the_states_kept_before_trades_take_what_the_setting_says() {
        let registry = registry();
        for mib in [8u64, 512] {
            let mut settings = Settings::default();
            settings.selfcheck.kept_mib = mib;
            let index: Vec<PartSpec> = dad_index::PARTS.map(|p| kept(&settings, p)).to_vec();
            for (got, declared) in index.iter().zip(dad_index::PARTS) {
                if got.name == dad_index::BEFORE.name {
                    assert_eq!(got.bound, dad_budget::Bound::Bytes(mib << 20));
                } else {
                    assert_eq!(*got, declared);
                }
            }
            let mut cold = Cold::new(&settings, None);
            let mut specs = dad_store::PARTS.to_vec();
            specs.push(dad_store::BALANCES);
            specs.extend(index);
            specs.extend(cold.parts());
            let made = make(&settings, &registry, &mut cold, &specs, dad_index::FORGOT)
                .expect("every part declared");
            let part = made.ledger.part(dad_index::BEFORE.name).expect("declared");
            assert_eq!(made.ledger.bound(part), mib << 20, "{mib} MiB");
        }
        assert_eq!(dad_index::BEFORE.bound, dad_budget::Bound::Bytes(8 << 20));
    }

    /// Every part a structure asks for is declared: with each left out in
    /// turn, the start is refused and names it.
    #[test]
    fn a_part_a_structure_asks_for_and_the_router_did_not_declare_stops_the_start() {
        let (settings, registry) = (Settings::default(), registry());
        let mut cold = Cold::new(&settings, None);
        let mut specs = dad_store::PARTS.to_vec();
        specs.push(dad_store::BALANCES);
        specs.extend(dad_index::PARTS);
        specs.extend(cold.parts());
        let made = make(&settings, &registry, &mut cold, &specs, dad_index::FORGOT)
            .expect("every part declared");
        assert!(made.ledger.undeclared().is_empty());
        let declared: Vec<&str> = made.ledger.report().parts.iter().map(|p| p.name).collect();
        assert_eq!(declared, specs.iter().map(|p| p.name).collect::<Vec<_>>());
        for (i, left_out) in specs.iter().enumerate() {
            let mut fewer = specs.clone();
            fewer.remove(i);
            let mut cold = Cold::new(&settings, None);
            match make(&settings, &registry, &mut cold, &fewer, dad_index::FORGOT) {
                Err(StartError::Undeclared(name)) => assert_eq!(name, left_out.name),
                Err(e) => panic!("{} left out: {e}", left_out.name),
                Ok(_) => panic!("{} left out, and the start went on", left_out.name),
            }
        }
    }

    /// **A limit that leaves the accounts less than the store's least is
    /// refused at start**, naming the setting: with the limit of 1 GiB and
    /// a part of the build's own sized to leave the state tier one byte
    /// under [`dad_store::STATE_LEAST`], the start stops on
    /// `memory.max_gb`; sized to leave it exactly, the router is made, its
    /// state tier that least (red: made, its store to refuse the first
    /// accounts it could not admit).
    #[test]
    fn a_limit_that_leaves_the_accounts_less_than_the_stores_least_is_refused() {
        let registry = registry();
        let mut settings = Settings::default();
        settings.memory.max_gb = dad_budget::Limit::from_bytes(dad_budget::GIB);
        let budget = settings.memory.max_gb.map(|l| l.budget()).unwrap();
        let mut specs = dad_store::PARTS.to_vec();
        specs.push(dad_store::BALANCES);
        specs.extend(dad_index::PARTS);
        specs.extend(Cold::new(&settings, None).parts());
        let others: u64 = (specs.iter())
            .map(|p| match p.bound {
                dad_budget::Bound::Bytes(bytes) => bytes,
                dad_budget::Bound::Share { bps, max } => {
                    let share = (u128::from(budget) * u128::from(bps) / 10_000) as u64;
                    max.map_or(share, |max| share.min(max))
                }
                dad_budget::Bound::Rest => 0,
            })
            .sum();
        for (tier, made) in [
            (dad_store::STATE_LEAST - 1, false),
            (dad_store::STATE_LEAST, true),
        ] {
            let mut specs = specs.clone();
            specs.push(PartSpec {
                name: "build.own",
                tier: dad_budget::Tier::Fixed,
                bound: dad_budget::Bound::Bytes(budget - others - tier),
            });
            let mut cold = Cold::new(&settings, None);
            match make(&settings, &registry, &mut cold, &specs, dad_index::FORGOT) {
                Ok(m) => {
                    assert!(
                        made,
                        "a state tier of {tier} bytes, and the router was made"
                    );
                    assert_eq!(
                        m.ledger.bound(m.ledger.part(dad_store::ROWS.name).unwrap()),
                        tier
                    );
                }
                Err(StartError::Setting { key, why }) => {
                    assert!(!made, "{why}");
                    assert_eq!(key, "memory.max_gb");
                    assert!(why.contains(&format!("{tier} bytes")), "{why}");
                }
                Err(e) => panic!("a state tier of {tier} bytes: {e}"),
            }
        }
    }
}
