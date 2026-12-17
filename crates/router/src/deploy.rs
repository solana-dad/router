//! **The deploy of the `swap` program** routes are built through
//! (`swap.program`, the reference deploy by default): its config and its
//! program data, each followed by key as the chain writes it, and its
//! executable held to the builds the router accepts.
//!
//! Both accounts are derived from the program's address: the config, the
//! program's `[b"config"]`, and the program data, where the upgradeable
//! loader keeps its code. Neither is the store's: no venue claims them,
//! and a repair of the store never names them. Each is asked of the feed by
//! key and told to the task with every account the writer applies; and
//! both are **read again** from the node at the start, every 60 s, and
//! once a repair of a hole in the feed is done
//! ([`crate::tasks::verify`]'s `reread`), so that a pause, a row or an
//! upgrade written in a hole is not missed for good. A write of the feed is
//! taken at the slot held or a later one, in the stream's order; a read
//! only at a later slot than the one held, as the store takes one: a node
//! may answer for a slot before it ran the write the feed gave of it. A
//! read that fails changes nothing: the last good state stays.
//!
//! **Once per change.** A write of the config whose bytes differ from the
//! last is read once, into one value ([`DeployState`]: the bytes the
//! assembler builds from, what the config says of its rows and its pause),
//! which a cell holds until the next change; a build borrows it, and
//! copies nothing. A write of the program data says how long the image
//! is that a transaction loads for the program, and gives its executable
//! to the guard ([`dad_verify`]).
//!
//! | The deploy | Readiness | A build through the program |
//! |---|---|---|
//! | config not read, not on chain, not the program's, of a length or a layout this build does not read, or whose bump does not derive its address | red `swap_config_unusable`, saying which | 503 `swap_config_unusable` |
//! | config paused | green | 503 `swap_paused`, "swap is paused on chain" |
//! | program data not read yet, not on chain, or holding no build | red `swap_program_unverified`, whatever the setting: there is no image to load | 503 `swap_program_unverified` |
//! | executable not a build the router accepts (the repository's, [`dad_verify::SWAP_BUILDS`], and those `swap.accept_builds` adds), or being hashed | `swap.on_unverified = stop` (the default): red `swap_program_unverified`, and no route goes through it; `warn`: the warning `unverified:swap` | `stop`: 503 `swap_program_unverified` |
//!
//! A venue with no live row in the config is served on its own single
//! steps, never in a route through the program ([`DeployState::rows`]).

use dad_assembler::jit::Sharing;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use dad_api::{Code, ReadyView, Said, Warning};
use dad_assembler::Deploy as Built;
use dad_cells::Cell;
use dad_ingest::{AccountWrite, Writer};
use dad_metrics::Report;
use dad_search::market::VenueIx;
use dad_search::route::VenueSet;
use dad_source::{Read, Want};
use dad_store::Put;
use dad_venue::{Address, Registry};
use dad_verify::{Guard, Origin, Status, Verdict, Why};
use dad_wire::config::ConfigView;
use dad_wire::consts::{CAP_INTRA_CPI_CUSTODY, CONFIG_LAYOUT_VERSION};

use crate::ctx::{Ctx, Task};
use crate::settings::{Builds, OnUnverified, Settings};
use crate::start::StartError;
use crate::tasks::verify::{as_write, reread, said_of, Follow};
use crate::threads::Threads;
use crate::Router;

/// What the config is before anything was read of it.
pub const NOT_READ: &str = "not read yet";

/// **The deploy as the chain last wrote it**: one value a change, held by
/// a cell, never copied by a build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeployState {
    deploy: Built,
    /// The slot of the config's last change, and of its program data's.
    config_slot: Option<u64>,
    data_slot: Option<u64>,
    /// The config's owner, where it is on chain.
    config_owner: Option<Address>,
    usable: Result<(), &'static str>,
    paused: bool,
    rows: VenueSet,
    /// The venues whose program has a live row that carries another
    /// number than the venue's module: its name, its number, the row's.
    misnumbered: Vec<Misnumbered>,
}

/// **A row that is not its venue's**: the row of the venue's program
/// carries another number. The program tags each step it runs with the
/// row's number, so the row is not the venue's: the venue is served on its
/// own single steps, as one with no row, and readiness warns.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Misnumbered {
    pub venue: &'static str,
    pub id: u16,
    pub row: u16,
}

impl DeployState {
    /// The deploy of `program` before anything was read of it.
    fn unread(program: Address, config: Address) -> DeployState {
        DeployState {
            deploy: Built {
                program,
                config,
                config_data: Vec::new(),
                program_bytes: 0,
            },
            config_slot: None,
            data_slot: None,
            config_owner: None,
            usable: Err(NOT_READ),
            paused: false,
            rows: VenueSet::NONE,
            misnumbered: Vec::new(),
        }
    }

    /// **What the assembler builds from**: the program, its config's bytes
    /// as the chain last wrote them, the length of its program data.
    pub fn deploy(&self) -> &Built {
        &self.deploy
    }

    /// Whether the config is one the program and this build read, and why
    /// not.
    pub fn usable(&self) -> Result<(), &'static str> {
        self.usable
    }

    /// Whether the config says the program is paused.
    pub fn paused(&self) -> bool {
        self.paused
    }

    /// **The venues of the registry that have a live row** in the config,
    /// one the program runs: the venues a route through the program may
    /// take. Any other is served on its own single steps.
    pub fn rows(&self) -> VenueSet {
        self.rows
    }

    /// The venues whose program's row carries another number than theirs.
    pub fn misnumbered(&self) -> &[Misnumbered] {
        &self.misnumbered
    }

    /// The slot the config was last changed at, if it was read.
    pub fn config_slot(&self) -> Option<u64> {
        self.config_slot
    }

    /// The slot the program data was last written at, if it was read.
    pub fn data_slot(&self) -> Option<u64> {
        self.data_slot
    }
}

/// What a config says: whether it is usable, its pause, the venues with a
/// live row, and those whose program's row carries another number.
type ConfigSays = (Result<(), &'static str>, bool, VenueSet, Vec<Misnumbered>);

/// **What a config's bytes say**: whether the program and this build read
/// it, its pause, the registry's venues it has a live row for, and the
/// venues whose program's live row carries another number than theirs,
/// which have none.
fn read_config(
    program: &Address,
    key: &Address,
    write: &AccountWrite,
    registry: &Registry,
) -> ConfigSays {
    let unusable = |why| (Err(why), false, VenueSet::NONE, Vec::new());
    if write.lamports == 0 {
        return unusable("the deploy's config is not on chain");
    }
    if write.owner != *program {
        return unusable("the config is not the deploy's own account");
    }
    let Some(view) = ConfigView::new(&write.data) else {
        return unusable("the config does not have the length this build reads");
    };
    if view.layout_version() != CONFIG_LAYOUT_VERSION {
        return unusable("the config has a layout this build does not read");
    }
    // The program derives its config again at every call, with the bump
    // the config holds.
    let derived = dad_wire::pda::config_address(&program.to_bytes(), view.config_bump());
    if derived != key.to_bytes() {
        return unusable("the config's bump does not derive its address");
    }
    let mut rows = VenueSet::NONE;
    let mut misnumbered = Vec::new();
    for (at, venue) in registry.venues().iter().enumerate() {
        let info = venue.info();
        // A live row, of a program that does not hold funds between two
        // calls, which the program refuses to run: the rows the assembler
        // builds a step through. It is the venue's only at the venue's
        // number, which the program tags each of its steps with.
        let live = view
            .slot_of(&info.program.to_bytes())
            .and_then(|slot| view.row(slot))
            .filter(|row| row.caps() & CAP_INTRA_CPI_CUSTODY == 0);
        match live {
            Some(row) if row.venue_id() == info.id.0 => {
                rows = rows.with(VenueIx(u16::try_from(at).unwrap_or(u16::MAX)));
            }
            Some(row) => misnumbered.push(Misnumbered {
                venue: info.name,
                id: info.id.0,
                row: row.venue_id(),
            }),
            None => {}
        }
    }
    (Ok(()), view.paused(), rows, misnumbered)
}

/// **The deploy, as a request reads it**: its state of the last change,
/// and the verdict on its executable.
#[derive(Debug, Clone)]
pub struct DeployView {
    state: Arc<DeployState>,
    verdict: Verdict,
    /// The program data holds no build to run: not read, not on chain,
    /// or no build in it.
    missing: bool,
    on_unverified: OnUnverified,
    /// How the build the program runs shares a `JIT` group's input; `None`
    /// before its hash is known, or for a build with no `JIT`.
    sharing: Option<Sharing>,
}

impl DeployView {
    pub fn state(&self) -> &Arc<DeployState> {
        &self.state
    }

    /// The verdict on the program's executable.
    pub fn verdict(&self) -> Verdict {
        self.verdict
    }

    /// **How the build the program runs shares a `JIT` group's input**
    /// (`sharing_of`); `None` where the router may not fold.
    pub fn sharing(&self) -> Option<Sharing> {
        self.sharing
    }

    /// **Whether a route may go through the program**: what
    /// [`DeployView::builds`] says, the pause aside (a paused deploy is
    /// quoted).
    pub fn routes(&self) -> bool {
        self.through().is_ok()
    }

    /// Whether a build through the program may be made, the pause aside.
    fn through(&self) -> Result<(), (Code, &'static str)> {
        if let Err(why) = self.state.usable {
            return Err((Code::SwapConfigUnusable, why));
        }
        if self.missing {
            return Err((
                Code::SwapProgramUnverified,
                if self.state.data_slot.is_none() {
                    "the program's data is not read yet"
                } else {
                    "the program's data holds no build: not on chain, or no executable in it"
                },
            ));
        }
        if self.verdict == Verdict::Unverified && self.on_unverified == OnUnverified::Stop {
            return Err((
                Code::SwapProgramUnverified,
                "the program runs a build the router does not accept",
            ));
        }
        Ok(())
    }

    /// **The deploy a build through the program is made from**, or what
    /// that build is answered: 503 `swap_config_unusable` with why;
    /// `swap_program_unverified` where the program data holds no build to
    /// run (never a build that declares no image), or, under `stop`, one
    /// the router does not accept; `swap_paused`.
    pub fn builds(&self) -> Result<&Built, (Code, &'static str)> {
        self.through()?;
        if self.state.paused {
            return Err((Code::SwapPaused, ""));
        }
        Ok(&self.state.deploy)
    }
}

/// The build before `JIT` (`c084aa34…`): no group to fold for it.
const BEFORE_JIT: [u8; 32] =
    hex32("c084aa3437a6f8f5e908e975ac34e5f18c963414fedeae409522dfabab761498");
/// The first build with `JIT` (`f0f88aed…`): the best candidate alone, or
/// the best two at quarters.
const QUARTERS: [u8; 32] =
    hex32("f0f88aed30308e21df51ad2f0fb1716e09d8a90905bca64eeadf03d0ed1af7b9");

const fn hex32(s: &str) -> [u8; 32] {
    let b = s.as_bytes();
    let mut out = [0u8; 32];
    let mut i = 0;
    while i < 32 {
        out[i] = (nibble(b[2 * i]) << 4) | nibble(b[2 * i + 1]);
        i += 1;
    }
    out
}

const fn nibble(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        _ => panic!("not a hex digit"),
    }
}

/// **How the build `sha256` shares a `JIT` group's input**: by quarters
/// for the first build with `JIT`, by sixteenths for the builds after it;
/// `None` for the build before `JIT`, which runs no group.
pub fn sharing_of(sha256: &[u8; 32]) -> Option<Sharing> {
    if *sha256 == BEFORE_JIT {
        None
    } else if *sha256 == QUARTERS {
        Some(Sharing::Quarters)
    } else {
        Some(Sharing::Sixteenths)
    }
}

/// The deploy's task.
pub(crate) struct Deploy {
    program: Address,
    config: Address,
    data: Address,
    registry: Arc<Registry>,
    on_unverified: OnUnverified,
    state: Cell<DeployState>,
    /// The slot of the last write of each account taken, though its bytes
    /// did not change: what an older one is held against.
    config_seen: AtomicU64,
    data_seen: AtomicU64,
    /// How many times the config was read: once a change.
    parsed: AtomicU64,
    follow: Follow,
}

impl Deploy {
    pub fn new(settings: &Settings, registry: &Arc<Registry>) -> Result<Deploy, StartError> {
        let program = settings.swap.program;
        let derived = dad_wire::pda::find_program_address(
            &[dad_wire::consts::CONFIG_SEED],
            &program.to_bytes(),
        )
        .ok_or(StartError::Setting {
            key: "swap.program",
            why: "no address derives its config".to_string(),
        })?;
        let config = Address::new_from_array(derived.0);
        // The repository's builds, and those the operator adds.
        let mut builds: Vec<[u8; 32]> = dad_verify::SWAP_BUILDS.iter().map(|b| b.sha256).collect();
        if let Builds::These(these) = &settings.swap.accept_builds {
            builds.extend(
                these
                    .iter()
                    .filter(|b| !builds.contains(b))
                    .copied()
                    .collect::<Vec<_>>(),
            );
        }
        let guard = Guard::new(vec![dad_verify::swap(program, builds)], &[]);
        let data = guard.programs()[0].key;
        Ok(Deploy {
            program,
            config,
            data,
            registry: registry.clone(),
            on_unverified: settings.swap.on_unverified,
            state: Cell::new(Some(Arc::new(DeployState::unread(program, config)))),
            config_seen: AtomicU64::new(0),
            data_seen: AtomicU64::new(0),
            parsed: AtomicU64::new(0),
            follow: Follow::new(guard, Box::new(|_| {})),
        })
    }

    fn state(&self) -> Arc<DeployState> {
        self.state
            .load()
            .unwrap_or_else(|| Arc::new(DeployState::unread(self.program, self.config)))
    }

    /// **The deploy as a request reads it.**
    pub fn view(&self) -> DeployView {
        let guard = self.follow.guard();
        let (verdict, missing) = guard.judged(0);
        let sharing = guard
            .running(0)
            .first()
            .and_then(|(_, running)| match running {
                dad_verify::Running::Build { executable, .. } => sharing_of(&executable.sha256),
                _ => None,
            });
        DeployView {
            state: self.state(),
            verdict,
            missing,
            on_unverified: self.on_unverified,
            sharing,
        }
    }

    /// Whether `key` is one of the deploy's two accounts.
    pub fn follows(&self, key: &Address) -> bool {
        *key == self.config || *key == self.data
    }

    /// **A read of the node**, applied by the writer: taken only at a
    /// later slot than the one held.
    pub fn read(&self, read: &Read) {
        let write = as_write(read);
        if read.key == self.config {
            self.config_written(&write, Origin::Read);
        } else if read.key == self.data {
            self.data_written(&write, Origin::Read);
        }
    }

    /// How many times the config was read since the start.
    pub fn parsed(&self) -> u64 {
        self.parsed.load(Ordering::Relaxed)
    }

    /// Whether a write of `origin` at `slot` is taken against the one
    /// `seen` holds (0: none yet), and if so holds it: the feed's at the
    /// slot held or a later one, a read only at a later one.
    fn newer(seen: &AtomicU64, slot: u64, origin: Origin) -> bool {
        let held = seen.load(Ordering::Relaxed);
        let taken = held == 0
            || match origin {
                Origin::Feed => slot >= held,
                Origin::Read => slot > held,
            };
        if taken {
            seen.store(slot, Ordering::Relaxed);
        }
        taken
    }

    /// A write of the config: read again where it changed, its owner,
    /// its presence or its bytes.
    fn config_written(&self, write: &AccountWrite, origin: Origin) {
        if !Deploy::newer(&self.config_seen, write.slot, origin) {
            return;
        }
        let held = self.state();
        let present = write.lamports > 0;
        let same = held.config_slot.is_some()
            && held.config_owner == (present.then_some(write.owner))
            && (!present || held.deploy.config_data[..] == write.data[..]);
        if same {
            return;
        }
        self.parsed.fetch_add(1, Ordering::Relaxed);
        let (usable, paused, rows, misnumbered) =
            read_config(&self.program, &self.config, write, &self.registry);
        let mut next = (*held).clone();
        next.deploy.config_data = if present {
            write.data.to_vec()
        } else {
            Vec::new()
        };
        next.config_owner = present.then_some(write.owner);
        next.config_slot = Some(write.slot);
        next.usable = usable;
        next.paused = paused;
        next.rows = rows;
        next.misnumbered = misnumbered;
        self.state.replace(Some(Arc::new(next)));
        self.follow.signal();
    }

    /// A write of the program data: the image's length, and its build to
    /// the guard.
    fn data_written(&self, write: &AccountWrite, origin: Origin) {
        if !Deploy::newer(&self.data_seen, write.slot, origin) {
            return;
        }
        self.follow.written(write, origin);
        let held = self.state();
        let bytes = if write.lamports == 0 {
            0
        } else {
            u32::try_from(write.data.len()).unwrap_or(u32::MAX)
        };
        if held.data_slot.is_some() && held.deploy.program_bytes == bytes {
            return;
        }
        let mut next = (*held).clone();
        next.deploy.program_bytes = bytes;
        next.data_slot = Some(write.slot);
        self.state.replace(Some(Arc::new(next)));
    }
}

impl Deploy {
    /// Its reds and warnings.
    fn say(&self, view: &mut ReadyView) {
        let state = self.state();
        for m in &state.misnumbered {
            view.warnings.push(Said {
                code: Warning::RowMisnumbered,
                name: Some(m.venue.to_string()),
                detail: format!("the module is number {}, the row {}", m.id, m.row),
            });
        }
        if let Err(why) = state.usable {
            view.reds.push(Said {
                code: Code::SwapConfigUnusable,
                name: None,
                detail: why.to_string(),
            });
        }
        if let Status::Unverified(u) = self.follow.guard().status(0) {
            let detail = said_of(&u, "the program data");
            // No build to run is red whatever the setting: `warn` lets an
            // unproved build through, never a missing image.
            let missing = matches!(u.why, Why::Unread | Why::Absent | Why::Unreadable(_));
            let red = missing || self.on_unverified == OnUnverified::Stop;
            if red {
                view.reds.push(Said {
                    code: Code::SwapProgramUnverified,
                    name: None,
                    detail,
                });
            } else {
                view.warnings.push(Said {
                    code: Warning::Unverified,
                    name: Some("swap".to_string()),
                    detail,
                });
            }
        }
    }

    /// Its metrics.
    fn tell(&self, out: &mut dyn Report) {
        let state = self.state();
        let gauge = |b: bool| i64::from(b);
        out.gauge(
            "swap_config_usable",
            "1 where the deploy's config is read and usable.",
            &[],
            gauge(state.usable.is_ok()),
        );
        out.gauge(
            "swap_paused",
            "1 where the deploy's config is paused.",
            &[],
            gauge(state.paused),
        );
        out.gauge(
            "swap_rows",
            "The venues of this build with a live row in the deploy's config.",
            &[],
            (0..self.registry.len())
                .filter(|at| state.rows.has(VenueIx(*at as u16)))
                .count() as i64,
        );
        out.gauge(
            "swap_program_unverified",
            "1 where the deploy's executable is not a build the router accepts, or not read yet.",
            &[],
            gauge(self.follow.guard().verdict(0) == Verdict::Unverified),
        );
        out.counter(
            "swap_config_read_total",
            "Changes of the deploy's config read: once a change.",
            &[],
            self.parsed(),
        );
    }
}

impl Task for Deploy {
    fn watch(&self, want: &mut Want) {
        for key in [self.config, self.data] {
            if !want.keys.contains(&key) {
                want.keys.push(key);
            }
        }
    }

    fn spawn(&self, ctx: &Arc<Ctx>, _threads: &Threads) -> Result<(), StartError> {
        self.follow.spawn(ctx);
        reread(
            ctx,
            vec![self.config, self.data],
            Some(ctx.times.deploy_every),
        );
        Ok(())
    }

    fn written(&self, _w: &mut Writer<'_>, _put: &Put, write: &AccountWrite) {
        if write.key == self.config {
            self.config_written(write, Origin::Feed);
        } else if write.key == self.data {
            self.data_written(write, Origin::Feed);
        }
    }

    fn said(&self, _ctx: &Ctx, view: &mut ReadyView) {
        self.say(view);
    }

    fn report(&self, _ctx: &Ctx, out: &mut dyn Report) {
        self.tell(out);
    }
}

impl Router {
    /// **The deploy of the `swap` program** as the chain last wrote it,
    /// and the verdict on its executable: one load of a cell, and the
    /// value a build borrows its config from.
    pub fn deploy(&self) -> DeployView {
        self.ctx.tasks.deploy.view()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;
    use std::sync::atomic::AtomicBool;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use dad_api::English;
    use dad_ingest::{Event, Sink, WriteOrder};
    use dad_source::{
        Abilities, Blockhash, Head, Lane, PoolNote, Read, ReadError, Reader, Reading, ScanFilter,
    };
    use dad_testkit::deploy::{self, executable, Deploy as Made};
    use dad_testkit::{KIT_CURVE, KIT_VAULTS, KIT_WALK};
    use dad_venue::{Account, Venue};

    use super::*;
    use crate::start::{begin, Inside};
    use crate::{Extras, Module};

    /// **A node** that holds what a test puts in it, answers every read at
    /// the slot it is set to, or fails every read.
    #[derive(Default)]
    pub(crate) struct Node {
        held: Mutex<BTreeMap<Address, Account>>,
        slot: AtomicU64,
        pub failing: AtomicBool,
        /// Accounts it never answers for: a call that names one fails.
        pub refuses: Mutex<Vec<Address>>,
        /// How many reads were asked of it.
        pub asked: AtomicU64,
        /// Every account asked, in order.
        pub keys: Mutex<Vec<Address>>,
        /// Whether it offers the first bytes of accounts, and every one
        /// asked for so.
        pub offers_heads: AtomicBool,
        pub headed: Mutex<Vec<Address>>,
    }

    impl Node {
        pub fn put(&self, key: Address, account: Account) {
            self.held.lock().unwrap().insert(key, account);
        }

        pub fn at(&self, slot: u64) {
            self.slot.store(slot, Ordering::Relaxed);
        }
    }

    fn none<'a, T: Send + 'a>() -> Reading<'a, T> {
        Box::pin(async { Err(ReadError::Failed("not in this test".to_string())) })
    }

    impl Reader for Node {
        fn abilities(&self) -> Abilities {
            Abilities::baseline()
        }
        fn accounts<'a>(&'a self, keys: &'a [Address], _lane: Lane) -> Reading<'a, Vec<Read>> {
            self.asked.fetch_add(1, Ordering::Relaxed);
            self.keys.lock().unwrap().extend_from_slice(keys);
            let refused = self
                .refuses
                .lock()
                .unwrap()
                .iter()
                .any(|k| keys.contains(k));
            if self.failing.load(Ordering::Relaxed) || refused {
                return Box::pin(async { Err(ReadError::Timeout) });
            }
            let held = self.held.lock().unwrap();
            let slot = self.slot.load(Ordering::Relaxed);
            let reads: Vec<Read> = keys
                .iter()
                .map(|key| Read {
                    key: *key,
                    slot,
                    account: held.get(key).cloned(),
                })
                .collect();
            Box::pin(async move { Ok(reads) })
        }
        fn heads<'a>(&'a self, keys: &'a [Address], most: usize) -> Reading<'a, Vec<Head>> {
            if !self.offers_heads.load(Ordering::Relaxed) {
                return Box::pin(async { Err(ReadError::NotOffered) });
            }
            self.headed.lock().unwrap().extend_from_slice(keys);
            let held = self.held.lock().unwrap();
            let slot = self.slot.load(Ordering::Relaxed);
            let head = |key: &Address| {
                let account = held.get(key).cloned();
                let len = account.as_ref().map(|a| a.data.len());
                let account = account.map(|mut a| {
                    a.data = a.data[..most.min(a.data.len())].into();
                    a
                });
                Head {
                    read: Read {
                        key: *key,
                        slot,
                        account,
                    },
                    len,
                }
            };
            let heads: Vec<Head> = keys.iter().map(head).collect();
            Box::pin(async move { Ok(heads) })
        }
        fn block_writes<'a>(&'a self, _slot: u64) -> Reading<'a, Option<Vec<Address>>> {
            none()
        }
        fn scan<'a>(&'a self, _f: &'a ScanFilter) -> Reading<'a, Vec<Address>> {
            none()
        }
        fn pools_of<'a>(&'a self, _mint: &'a Address) -> Reading<'a, Option<Vec<PoolNote>>> {
            none()
        }
        fn blockhash<'a>(&'a self) -> Reading<'a, Blockhash> {
            none()
        }
        fn priority_fees<'a>(&'a self, _accounts: &'a [Address]) -> Reading<'a, Vec<u64>> {
            none()
        }
    }

    pub(crate) fn kit() -> Vec<Module> {
        vec![
            Module::new(&KIT_CURVE),
            Module::new(&KIT_VAULTS),
            Module::new(&KIT_WALK),
        ]
    }

    fn registry() -> Arc<Registry> {
        Arc::new(Registry::new(kit().iter().map(Module::venue)).unwrap())
    }

    /// The settings of a router that accepts the kit's build of the
    /// `swap` program.
    pub(crate) fn settings() -> Settings {
        let mut settings = Settings::default();
        settings.swap.accept_builds = Builds::These(vec![deploy::build()]);
        // The kit's modules name no build of their programs: unverified
        // for good, they are quoted as an operator's `warn` has them.
        settings.verify.on_unverified = OnUnverified::Warn;
        settings
    }

    /// A router of `modules` on `node`, with no feed.
    pub(crate) fn router(modules: Vec<Module>, settings: Settings, node: &Arc<Node>) -> Router {
        begin(
            modules,
            settings,
            Vec::new(),
            node.clone(),
            None,
            Extras::default(),
            Inside::default(),
        )
        .expect("starts")
    }

    /// What the feed writes of `key`: `account`, or its absence.
    pub(crate) fn write(key: Address, account: Option<&Account>, slot: u64) -> AccountWrite {
        let (owner, lamports, data) = match account {
            Some(a) => (a.owner, a.lamports, a.data.clone()),
            None => (Address::default(), 0, Arc::from(Vec::new())),
        };
        AccountWrite {
            key,
            owner,
            lamports,
            data,
            slot,
            order: WriteOrder::UNKNOWN,
            cause: None,
        }
    }

    /// Pushes `w` into the writer's queue, as a feed would.
    pub(crate) fn push(router: &Router, w: AccountWrite) {
        let _ = router.ctx.queue.lock().unwrap().push(Event::Account(w));
    }

    /// `until` of the router, waited for 5 s at most.
    pub(crate) fn wait(router: &Router, until: impl Fn(&Router) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !until(router) {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        true
    }

    /// The reds the deploy and the guard say: the store's and the chain's
    /// facts' are other tasks'.
    pub(crate) fn ours(code: Code) -> bool {
        matches!(
            code,
            Code::SwapConfigUnusable | Code::SwapProgramUnverified | Code::ProgramsUnread
        )
    }

    fn reds(view: &ReadyView) -> Vec<(Code, String)> {
        view.reds
            .iter()
            .filter(|r| ours(r.code))
            .map(|r| (r.code, r.detail.clone()))
            .collect()
    }

    /// The deploy's task alone, never started: its marks wait, unhashed.
    fn task(settings: &Settings) -> (Deploy, Made) {
        (
            Deploy::new(settings, &registry()).unwrap(),
            Made::of(settings.swap.program),
        )
    }

    /// **The config is read once a change, and a build copies
    /// nothing.** A thousand loads of the deploy read the one value the
    /// last change made, its bytes where they were; a write of the same
    /// bytes at a later slot reads nothing again; a changed config is read
    /// once, into a new value, with its rows (red: the config read, or
    /// its bytes cloned, at each load).
    #[test]
    fn the_config_is_read_once_a_change_and_a_build_copies_nothing() {
        let (task, made) = task(&settings());
        task.config_written(
            &write(made.config, Some(&made.config_account(&[], false)), 5),
            Origin::Feed,
        );
        task.data_written(&write(made.data, Some(&made.kit_data(5)), 5), Origin::Feed);
        assert_eq!(task.follow.hash_waiting(), 1);
        let first = task.view();
        let at = first.state().deploy().config_data.as_ptr();
        for _ in 0..1_000 {
            let view = task.view();
            let built = view.builds().expect("builds");
            assert!(Arc::ptr_eq(view.state(), first.state()));
            assert_eq!(built.config_data.as_ptr(), at);
        }
        assert_eq!(task.parsed(), 1);
        // The same bytes, written again later: nothing read again.
        task.config_written(
            &write(made.config, Some(&made.config_account(&[], false)), 9),
            Origin::Feed,
        );
        assert_eq!(task.parsed(), 1);
        assert!(Arc::ptr_eq(task.view().state(), first.state()));
        // A row for the kit's pool of two vaults: read once, a new value.
        let row = KIT_VAULTS.row().of(KIT_VAULTS.info()).unwrap();
        task.config_written(
            &write(made.config, Some(&made.config_account(&[row], false)), 10),
            Origin::Feed,
        );
        assert_eq!(task.parsed(), 2);
        let changed = task.view();
        assert!(!Arc::ptr_eq(changed.state(), first.state()));
        assert_eq!(changed.state().rows(), VenueSet::NONE.with(VenueIx(1)));
        assert_eq!(changed.state().config_slot(), Some(10));
        assert_eq!(changed.state().deploy().program_bytes, 45 + 4_096);
    }

    /// **A row is its venue's only at the venue's number.** The row of
    /// the kit's vaults' program, written at another number, is no row of
    /// the venue: it is served on its own single steps, and readiness
    /// warns `row_misnumbered:KitVaults` with both numbers, never red. At
    /// its own number the row is live and nothing is said (red: a row
    /// found by its program alone).
    #[test]
    fn a_row_at_another_number_than_its_modules_is_not_its_venues() {
        let (task, made) = task(&settings());
        task.data_written(&write(made.data, Some(&made.kit_data(5)), 5), Origin::Feed);
        task.follow.hash_waiting();
        let other = dad_venue::Info {
            id: dad_venue::VenueId(200),
            ..*KIT_VAULTS.info()
        };
        let wrong = KIT_VAULTS.row().of(&other).unwrap();
        task.config_written(
            &write(made.config, Some(&made.config_account(&[wrong], false)), 6),
            Origin::Feed,
        );
        let state = task.view().state().clone();
        assert_eq!(state.rows(), VenueSet::NONE);
        assert_eq!(
            state.misnumbered(),
            [Misnumbered {
                venue: "KitVaults",
                id: KIT_VAULTS.info().id.0,
                row: 200,
            }]
        );
        let mut view = ReadyView::default();
        task.say(&mut view);
        assert!(view.reds.is_empty(), "{:?}", view.reds);
        let warned: Vec<_> = view
            .warnings
            .iter()
            .map(|w| (w.code, w.name.clone(), w.detail.clone()))
            .collect();
        assert_eq!(
            warned,
            [(
                Warning::RowMisnumbered,
                Some("KitVaults".to_string()),
                format!(
                    "the module is number {}, the row 200",
                    KIT_VAULTS.info().id.0
                ),
            )]
        );
        let right = KIT_VAULTS.row().of(KIT_VAULTS.info()).unwrap();
        task.config_written(
            &write(made.config, Some(&made.config_account(&[right], false)), 7),
            Origin::Feed,
        );
        let state = task.view().state().clone();
        assert_eq!(state.rows(), VenueSet::NONE.with(VenueIx(1)));
        assert!(state.misnumbered().is_empty());
        let mut view = ReadyView::default();
        task.say(&mut view);
        assert!(view.warnings.is_empty(), "{:?}", view.warnings);
    }

    /// **A config the program or this build does not read is red**, and
    /// says why: not read, not on chain, another owner's, another length,
    /// another layout, a bump that does not derive its address; a build
    /// through it is answered 503 `swap_config_unusable` with the same
    /// words. A usable one is not red.
    #[test]
    fn an_unusable_config_is_red_and_says_why() {
        let (task, made) = task(&settings());
        task.data_written(&write(made.data, Some(&made.kit_data(5)), 5), Origin::Feed);
        task.follow.hash_waiting();
        let said = |task: &Deploy| {
            let mut view = ReadyView::default();
            task.say(&mut view);
            reds(&view)
        };
        let unusable = |why: &str| vec![(Code::SwapConfigUnusable, why.to_string())];
        assert_eq!(said(&task), unusable(NOT_READ));
        assert_eq!(
            task.view().builds(),
            Err((Code::SwapConfigUnusable, NOT_READ))
        );
        let good = made.config_account(&[], false);
        let mut other_owner = good.clone();
        other_owner.owner = Address::new_from_array([7; 32]);
        let mut short = good.clone();
        short.data = Arc::from(&good.data[..good.data.len() - 1]);
        let mut layout = good.data.to_vec();
        layout[dad_wire::config::OFF_LAYOUT_VERSION] = 9;
        let mut bump = good.data.to_vec();
        bump[dad_wire::config::OFF_CONFIG_BUMP] ^= 1;
        let with = |data: Vec<u8>| Account {
            data: data.into(),
            ..good.clone()
        };
        let cases = [
            (None, "the deploy's config is not on chain"),
            (
                Some(other_owner),
                "the config is not the deploy's own account",
            ),
            (
                Some(short),
                "the config does not have the length this build reads",
            ),
            (
                Some(with(layout)),
                "the config has a layout this build does not read",
            ),
            (
                Some(with(bump)),
                "the config's bump does not derive its address",
            ),
        ];
        for (slot, (account, why)) in (10..).zip(cases) {
            task.config_written(&write(made.config, account.as_ref(), slot), Origin::Feed);
            assert_eq!(said(&task), unusable(why), "{why}");
            assert_eq!(task.view().builds(), Err((Code::SwapConfigUnusable, why)));
            assert!(!task.view().routes());
        }
        task.config_written(&write(made.config, Some(&good), 20), Origin::Feed);
        assert_eq!(said(&task), []);
        assert!(task.view().builds().is_ok() && task.view().routes());
    }

    /// **A paused config is green, and a build through it is answered 503
    /// `swap is paused on chain`.** Unpaused, it builds again.
    #[test]
    fn a_paused_config_is_green_and_a_build_through_it_is_503() {
        let (task, made) = task(&settings());
        task.data_written(&write(made.data, Some(&made.kit_data(5)), 5), Origin::Feed);
        task.follow.hash_waiting();
        task.config_written(
            &write(made.config, Some(&made.config_account(&[], true)), 6),
            Origin::Feed,
        );
        let mut view = ReadyView::default();
        task.say(&mut view);
        assert!(view.ready(), "{:?}", view.reds);
        let refused = task.view().builds().unwrap_err();
        assert_eq!(refused, (Code::SwapPaused, ""));
        let row = Code::SwapPaused.row();
        assert_eq!(row.status, 503);
        assert_eq!(
            dad_api::Dialect::sentence(&English, refused.0, refused.1),
            "swap is paused on chain"
        );
        assert!(task.view().state().paused());
        task.config_written(
            &write(made.config, Some(&made.config_account(&[], false)), 7),
            Origin::Feed,
        );
        assert!(task.view().builds().is_ok());
    }

    /// **A newer write is kept**: a read of an older slot does not replace
    /// what the feed wrote, of the config or of the program data, and a
    /// read that fails changes nothing; a read of a later slot does.
    #[test]
    fn a_read_never_replaces_a_newer_write() {
        let node = Arc::new(Node::default());
        let made = Made::reference();
        node.put(made.config, made.config_account(&[], false));
        node.put(made.data, made.kit_data(1));
        node.at(10);
        node.failing.store(true, Ordering::Relaxed);
        let router = router(kit(), settings(), &node);
        // The router's own read fails: nothing changes.
        assert!(wait(&router, |_| node.asked.load(Ordering::Relaxed) >= 1));
        assert_eq!(router.deploy().state().config_slot(), None);
        // The feed writes it paused at slot 20; a read at slot 10 comes
        // after it and is not taken.
        push(
            &router,
            write(made.config, Some(&made.config_account(&[], true)), 20),
        );
        assert!(wait(&router, |r| r.deploy().state().paused()));
        router.post_reads(vec![Read {
            key: made.config,
            slot: 10,
            account: Some(made.config_account(&[], false)),
        }]);
        let after = Arc::new(AtomicBool::new(false));
        let told = after.clone();
        router
            .ctx
            .poster
            .post(dad_ingest::Ask::Opened(Box::new(move |_, _| {
                told.store(true, Ordering::Relaxed);
            })));
        assert!(wait(&router, |_| after.load(Ordering::Relaxed)));
        let state = router.deploy();
        assert!(state.state().paused());
        assert_eq!(state.state().config_slot(), Some(20));
        // A read of a later slot is taken.
        router.post_reads(vec![Read {
            key: made.config,
            slot: 30,
            account: Some(made.config_account(&[], false)),
        }]);
        assert!(wait(&router, |r| !r.deploy().state().paused()));
        assert_eq!(router.deploy().state().config_slot(), Some(30));
        router.stop();
    }

    /// **The `swap` executable is followed.** Its program data
    /// written with a build the router does not accept makes the deploy
    /// unverified in that slot, before the build is hashed: routes stop,
    /// readiness is red `swap_program_unverified`, a build is answered
    /// 503; the hash then names the build. An accepted build written later
    /// lifts it; the image's length is the program data's (red: the
    /// program data not followed).
    #[test]
    fn the_swap_executable_is_unverified_in_the_slot_it_is_written_and_routes_stop() {
        let (task, made) = task(&settings());
        task.config_written(
            &write(made.config, Some(&made.config_account(&[], false)), 5),
            Origin::Feed,
        );
        task.data_written(&write(made.data, Some(&made.kit_data(5)), 5), Origin::Feed);
        task.follow.hash_waiting();
        assert!(task.view().routes());
        assert_eq!(task.view().verdict(), Verdict::Verified);
        let other = made.data_account(&executable(8_000, 0x5a), 40);
        task.data_written(&write(made.data, Some(&other), 40), Origin::Feed);
        // Marked in the slot, before the hash.
        assert_eq!(task.view().verdict(), Verdict::Unverified);
        assert!(!task.view().routes());
        assert_eq!(
            task.view().builds(),
            Err((
                Code::SwapProgramUnverified,
                "the program runs a build the router does not accept"
            ))
        );
        let mut view = ReadyView::default();
        task.say(&mut view);
        assert_eq!(
            reds(&view),
            [(
                Code::SwapProgramUnverified,
                format!(
                    "the program data of {} written at slot 40, being hashed",
                    made.program
                )
            )]
        );
        assert_eq!(task.view().state().deploy().program_bytes, 45 + 8_000);
        assert_eq!(task.follow.hash_waiting(), 1);
        let mut view = ReadyView::default();
        task.say(&mut view);
        let hash = crate::tasks::verify::hex(&deploy::sha256(&executable(8_000, 0x5a)));
        assert_eq!(
            reds(&view),
            [(
                Code::SwapProgramUnverified,
                format!(
                    "{} runs the build {hash} since slot 40, which no list accepts",
                    made.program
                )
            )]
        );
        // The accepted build again.
        task.data_written(
            &write(made.data, Some(&made.kit_data(50)), 50),
            Origin::Feed,
        );
        task.follow.hash_waiting();
        assert!(task.view().routes() && task.view().builds().is_ok());
        assert_eq!(task.view().state().deploy().program_bytes, 45 + 4_096);
    }

    /// Under `warn` the deploy's unverified build is a warning, never red,
    /// and routes go on; the repository's builds are what a router
    /// accepts by default, and the kit's is not one of them.
    #[test]
    fn under_warn_the_deploys_unverified_build_is_warned_of_and_routes_go_on() {
        let mut settings = Settings::default();
        settings.swap.on_unverified = OnUnverified::Warn;
        let (task, made) = task(&settings);
        task.config_written(
            &write(made.config, Some(&made.config_account(&[], false)), 5),
            Origin::Feed,
        );
        task.data_written(&write(made.data, Some(&made.kit_data(5)), 5), Origin::Feed);
        task.follow.hash_waiting();
        assert_eq!(task.view().verdict(), Verdict::Unverified);
        let mut view = ReadyView::default();
        task.say(&mut view);
        assert!(view.ready(), "{:?}", view.reds);
        assert_eq!(view.warnings.len(), 1);
        assert_eq!(
            (view.warnings[0].code, view.warnings[0].name.as_deref()),
            (Warning::Unverified, Some("swap"))
        );
        assert!(task.view().routes() && task.view().builds().is_ok());
    }

    /// **End to end**: a router reads its deploy from the node at its
    /// start and is not red for it; the feed then writes another build
    /// into its program data, and it is red, named, with the build's hash,
    /// and says so in its metrics.
    #[test]
    fn a_router_reads_its_deploy_at_its_start_and_follows_its_program_data() {
        let node = Arc::new(Node::default());
        let made = Made::reference();
        node.put(made.config, made.config_account(&[], false));
        node.put(made.data, made.kit_data(3));
        node.at(3);
        let router = router(kit(), settings(), &node);
        let read = |r: &Router| reds(&r.ready()).is_empty();
        assert!(wait(&router, read), "{:?}", router.ready().reds);
        push(
            &router,
            write(
                made.data,
                Some(&made.data_account(&executable(300, 1), 7)),
                7,
            ),
        );
        let red = |r: &Router| {
            reds(&r.ready())
                .iter()
                .any(|(c, d)| *c == Code::SwapProgramUnverified && d.contains("since slot 7"))
        };
        assert!(wait(&router, red), "{:?}", router.ready().reds);
        let mut text = dad_metrics::Text::new("dad_router_");
        router.report(&mut text);
        let text = text.finish().unwrap();
        assert!(
            text.contains("\ndad_router_swap_program_unverified 1\n"),
            "{text}"
        );
        assert!(
            text.contains("\ndad_router_swap_config_read_total 1\n"),
            "{text}"
        );
        router.stop();
    }

    /// Applies what was posted to the writer before it: the inbox is in
    /// order.
    fn applied(router: &Router) -> bool {
        let done = Arc::new(AtomicBool::new(false));
        let told = done.clone();
        router
            .ctx
            .poster
            .post(dad_ingest::Ask::Opened(Box::new(move |_, _| {
                told.store(true, Ordering::Relaxed);
            })));
        wait(router, |_| done.load(Ordering::Relaxed))
    }

    /// **A read of the slot held does not replace the feed's write of it**
    /// (M1): the feed writes the config paused at slot 20; a read of slot
    /// 20 says it is not, as a node that had not run the feed's write yet
    /// may; the router stays paused. A read of slot 21 is taken (red: a
    /// read taken at the slot held).
    #[test]
    fn a_read_of_the_slot_held_does_not_replace_the_feeds_write_of_it() {
        let node = Arc::new(Node::default());
        let made = Made::reference();
        node.put(made.config, made.config_account(&[], false));
        node.put(made.data, made.kit_data(1));
        node.at(1);
        let router = router(kit(), settings(), &node);
        assert!(wait(&router, |r| r.deploy().state().config_slot() == Some(1)));
        push(
            &router,
            write(made.config, Some(&made.config_account(&[], true)), 20),
        );
        assert!(wait(&router, |r| r.deploy().state().paused()));
        let unpaused = |slot| Read {
            key: made.config,
            slot,
            account: Some(made.config_account(&[], false)),
        };
        router.post_reads(vec![unpaused(20)]);
        assert!(applied(&router));
        assert!(router.deploy().state().paused());
        assert_eq!(router.deploy().state().config_slot(), Some(20));
        router.post_reads(vec![unpaused(21)]);
        assert!(wait(&router, |r| !r.deploy().state().paused()));
        router.stop();
    }

    /// **No build to run is red whatever the setting** (M3): under `warn`,
    /// the program data not read yet, then not on chain, then holding no
    /// executable, is red `swap_program_unverified` with its words, no
    /// route goes through the program and a build is refused, never made
    /// with an image of no bytes; a build `warn` lets through, being hashed
    /// or not accepted, is a warning, and builds (red: the program data's
    /// absence read as a build under `warn`).
    #[test]
    fn under_warn_program_data_that_holds_no_build_is_red_and_builds_nothing() {
        let mut settings = Settings::default();
        settings.swap.on_unverified = OnUnverified::Warn;
        let (task, made) = task(&settings);
        task.config_written(
            &write(made.config, Some(&made.config_account(&[], false)), 5),
            Origin::Feed,
        );
        let said = |task: &Deploy| {
            let mut view = ReadyView::default();
            task.say(&mut view);
            (reds(&view), view.warnings.len())
        };
        let refused = |why: &'static str| Err((Code::SwapProgramUnverified, why));
        let not_read = format!("the program data of {} not read yet", made.program);
        assert_eq!(
            said(&task),
            (vec![(Code::SwapProgramUnverified, not_read)], 0)
        );
        assert!(!task.view().routes());
        assert_eq!(
            task.view().builds().map(|b| b.program_bytes),
            refused("the program's data is not read yet")
        );
        let no_build = "the program's data holds no build: not on chain, or no executable in it";
        task.data_written(&write(made.data, None, 6), Origin::Feed);
        assert_eq!(said(&task).0[0].0, Code::SwapProgramUnverified);
        assert!(!task.view().routes());
        assert_eq!(
            task.view().builds().map(|b| b.program_bytes),
            refused(no_build)
        );
        let header = made.data_account(&[], 7);
        task.data_written(&write(made.data, Some(&header), 7), Origin::Feed);
        task.follow.hash_waiting();
        assert_eq!(said(&task).0[0].0, Code::SwapProgramUnverified);
        assert_eq!(
            task.view().builds().map(|b| b.program_bytes),
            refused(no_build)
        );
        // A build: being hashed, then not accepted, a warning.
        let other = made.data_account(&executable(500, 3), 8);
        task.data_written(&write(made.data, Some(&other), 8), Origin::Feed);
        assert_eq!(said(&task), (vec![], 1));
        assert!(task.view().routes());
        task.follow.hash_waiting();
        assert_eq!(said(&task), (vec![], 1));
        assert_eq!(task.view().builds().map(|b| b.program_bytes), Ok(45 + 500));
    }

    /// **A row whose program holds funds between two calls is no live
    /// row**: the program refuses to run it, and the router routes no step
    /// through it (red: such a row counted live).
    #[test]
    fn a_row_whose_program_holds_funds_between_calls_is_no_live_row() {
        let (task, made) = task(&settings());
        let row = KIT_VAULTS.row().of(KIT_VAULTS.info()).unwrap();
        let mut custody = row;
        custody.caps |= CAP_INTRA_CPI_CUSTODY;
        task.config_written(
            &write(
                made.config,
                Some(&made.config_account(&[custody], false)),
                5,
            ),
            Origin::Feed,
        );
        assert_eq!(task.view().state().rows(), VenueSet::NONE);
        task.config_written(
            &write(made.config, Some(&made.config_account(&[row], false)), 6),
            Origin::Feed,
        );
        assert_eq!(task.view().state().rows(), VenueSet::NONE.with(VenueIx(1)));
    }

    /// **A change of the config's owner alone is read** (its bytes the
    /// same): the account is no longer the deploy's (red: only the bytes
    /// compared).
    #[test]
    fn a_change_of_the_configs_owner_alone_is_read() {
        let (task, made) = task(&settings());
        let good = made.config_account(&[], false);
        task.config_written(&write(made.config, Some(&good), 5), Origin::Feed);
        assert!(task.view().state().usable().is_ok());
        let mut other = good;
        other.owner = Address::new_from_array([7; 32]);
        task.config_written(&write(made.config, Some(&other), 6), Origin::Feed);
        assert_eq!(task.parsed(), 2);
        assert_eq!(
            task.view().state().usable(),
            Err("the config is not the deploy's own account")
        );
    }

    /// **`swap.accept_builds` adds to the repository's builds**: a list
    /// leaves the repository's accepted beside it (red: the list replacing
    /// them).
    #[test]
    fn the_builds_an_operator_lists_are_accepted_beside_the_repositorys() {
        let (listed, made) = task(&settings());
        let accepted = listed.follow.guard().builds(0, &made.program);
        assert_eq!(
            accepted,
            [dad_verify::SWAP_BUILDS[0].sha256, deploy::build()]
        );
        let (alone, _) = task(&Settings::default());
        assert_eq!(
            alone.follow.guard().builds(0, &made.program),
            [dad_verify::SWAP_BUILDS[0].sha256]
        );
    }

    /// **R1-M2: the deploy is read again on its period, with no hole; the
    /// venues' programs are not.** A router whose deploy is read again
    /// every 100 ms (`Times::deploy_every`, a minute outside tests) asks
    /// the node for the deploy's two accounts again and again, and for
    /// each venue's program data once, at its start (red: no period given
    /// for the deploy).
    #[test]
    fn the_deploy_is_read_again_on_its_period_and_the_venues_programs_are_not() {
        let node = Arc::new(Node::default());
        let made = Made::reference();
        node.put(made.config, made.config_account(&[], false));
        node.put(made.data, made.kit_data(1));
        node.at(3);
        let times = crate::tasks::Times {
            deploy_every: Duration::from_millis(100),
            ..crate::tasks::Times::default()
        };
        let router = begin(
            kit(),
            settings(),
            Vec::new(),
            node.clone(),
            None,
            Extras::default(),
            Inside {
                times,
                ..Inside::default()
            },
        )
        .expect("starts");
        let asked = |key: &Address| {
            node.keys
                .lock()
                .unwrap()
                .iter()
                .filter(|k| *k == key)
                .count()
        };
        let again = |_: &Router| asked(&made.config) >= 4 && asked(&made.data) >= 4;
        assert!(
            wait(&router, again),
            "{} {}",
            asked(&made.config),
            asked(&made.data)
        );
        for venue in kit() {
            let key = dad_verify::image::program_data(&venue.venue().info().program).unwrap();
            assert_eq!(asked(&key), 1, "{}", venue.venue().info().name);
        }
        router.stop();
    }
}

#[cfg(test)]
mod sharing_tests {
    use super::*;

    /// The build before `JIT` folds nothing, the first with it shares by
    /// quarters, any later one by sixteenths.
    #[test]
    fn each_build_shares_as_it_runs() {
        assert_eq!(sharing_of(&BEFORE_JIT), None);
        assert_eq!(sharing_of(&QUARTERS), Some(Sharing::Quarters));
        assert_eq!(sharing_of(&[7; 32]), Some(Sharing::Sixteenths));
        assert_eq!(
            hex32("c084aa3437a6f8f5e908e975ac34e5f18c963414fedeae409522dfabab761498")[..4],
            [0xc0, 0x84, 0xaa, 0x34]
        );
    }
}
