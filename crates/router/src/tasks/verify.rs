//! **The guard on programs**: the build each venue's program runs, followed
//! as the chain writes it, and a venue whose program runs a build its
//! module was not proved on warned of or held out of routes.
//!
//! Each venue's programs (its module's program, and each other program it
//! loads that the module names a build of) are followed by the account an
//! upgrade writes, their data account under the upgradeable loader
//! ([`dad_verify::guard`]). These accounts are not the store's: no venue
//! claims them, and a repair of the store never names them. They are asked
//! of the feed by key and told to the guard with every account the writer
//! applies; and they are **read again** from the node ([`reread`]): at the
//! start, and once a repair of a hole in the feed is done, the one way a
//! write of them can be missed, so that a write the feed lost in a hole is
//! not lost for good. A program's data is up to 10 MiB, and the first 45
//! bytes of it say the slot of its deploy: **the headers are read first**,
//! one call for all of them, where the provider offers it
//! ([`Reader::heads`](dad_source::Reader::heads)), and a program whose
//! deploy a module names, or the guard holds already, is known by it
//! ([`dad_verify::Guard::headed`]). The code of any other is read whole and
//! hashed. A read is many accounts a call; where it fails, each account is
//! read alone and asked again on its own every [`READ_AGAIN`], holding back
//! no other. A read is told to the guard as a read: taken only at a later
//! slot than the one held, and, where it finds the deploy the guard holds,
//! marking nothing ([`dad_verify::Origin`]).
//!
//! A write makes the venue **unverified at once, in its slot**; the
//! executable is hashed on a blocking thread, about ten milliseconds a
//! megabyte, and a hash the module names lifts it, or one
//! `verify.accept` lists, said so.
//!
//! **At the start.** Until every program was read once, or [`WARM_UP`]
//! passed since the start, readiness is red `programs_unread`: a router
//! does not turn green on venues it knows nothing of yet. A program still
//! not read then leaves its venue unverified, as any other; but under
//! `stop`, while every venue is held out for want of a read (none of its
//! programs read), readiness stays red `programs_unread`: a router does not
//! turn green on a market it holds wholly out. A venue held out for a
//! build its module was not proved on does not count. The token programs
//! are judged apart from the venues: under `stop`, while every one of them
//! was never read, readiness stays red the same way. A known upgrade of one
//! does not, and the routes of a program still proved stay.
//!
//! What an unverified venue does is `verify.on_unverified`:
//!
//! - `stop` (the default): it is left out of every route
//!   ([`Router::held_out`]), a plan pinned through it is answered 409
//!   `venue_unverified` ([`Router::pinned_through`], and again from the
//!   load of the verdicts a build's instructions are made in), and
//!   readiness warns `held_out:<venue>` beside `unverified:<venue>`;
//! - `warn`, an operator's choice: it is quoted and built as before, on a
//!   program the router has not proved, each of its steps said
//!   `unverified` ([`Router::mark_unverified`]), `venue_unverified{venue}`
//!   is 1, and readiness warns `unverified:<venue>`, never red.
//!
//! A request reads which venues are unverified and held out in one load
//! of a cell, which the guard replaces when a verdict changes.
//!
//! **The token programs are held to their builds too.** SPL Token and
//! Token-2022, which mainnet runs under the upgradeable loader (the image
//! `dad-tx` declares for each), are followed as a venue's programs are,
//! at the builds [`dad_verify::TOKEN_BUILDS`] names. While one runs a
//! build no list accepts, under `stop` every route whose legs move a
//! token of it is held out: a quote that would serve one is answered 409
//! `token_program_unverified` naming the program, and so is a build
//! through one, from the same load of the guard's verdicts its
//! instructions are made in. Readiness warns `held_out:<program>` and
//! `unverified:<program>` (`SplToken`, `Token2022`). A known upgrade (a
//! build no list accepts) is never red, and neither is one program never
//! read while another was read: the routes that do not move the held
//! program's tokens stay. While every token program was never read, past
//! the warm-up, under `stop`, readiness is red `programs_unread`.
//! `token_program_unverified{program}` is 1 and
//! `routes_held_token_program_total` counts the answers it took. Under
//! `warn` it is warned of alone. A program under a loader that cannot
//! upgrade (the associated token program) is not followed.
//!
//! **The builds an operator accepts change without a restart.** Beside
//! `verify.accept`, `verify.accept_file` names a file of them, one a line,
//! read at the start and read again every [`ACCEPT_EVERY`]: where what it
//! holds changed, the guard takes the new list and judges every venue
//! again on it ([`dad_verify::Guard::accept`]), and the cell a request
//! loads is replaced. A file that no longer reads keeps the list it last
//! gave, and readiness warns `accept_unread` until it reads again.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use dad_api::{Code, PinnedRoutes, ReadyView, Said, Warning};
use dad_cells::Cell;
use dad_ingest::{AccountWrite, Ask, Writer};
use dad_metrics::Report;
use dad_search::market::{Market, VenueIx};
use dad_search::route::{Answer, NoAnswer, Route, VenueSet};
use dad_source::{Head, Lane, Read, ReadError, Want};
use dad_store::Put;
use dad_venue::{Address, ProgramBuild, Registry};
use dad_verify::{
    Guard, Mark, Origin, Running, Status, Subject, Unverified, Verdict, Why, PROGRAM_DATA_HEADER,
};

use crate::ctx::{Ctx, Task};
use crate::settings::{accepted_builds, OnUnverified, Settings};
use crate::start::StartError;
use crate::threads::{Signal, Threads};
use crate::Router;

/// How long a read of an account that failed waits to be asked again.
pub const READ_AGAIN: Duration = Duration::from_secs(10);

/// **How often the deploy's two accounts are read again**, whatever the
/// feed said. The venues' program data is not read on a timer.
pub const REREAD_EVERY: Duration = Duration::from_secs(60);

/// How often the end of a hole's repair is looked for.
pub const LOOK_EVERY: Duration = Duration::from_millis(250);

/// **The longest the start waits for the venues' programs**: past it, a
/// program not read yet leaves its venue unverified and readiness no
/// longer waits for it.
pub const WARM_UP: Duration = Duration::from_secs(60);

/// **How often the file of accepted builds is read again**
/// (`verify.accept_file`): a build an operator writes into it is accepted
/// within this.
pub const ACCEPT_EVERY: Duration = Duration::from_secs(2);

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What a guard's follower keeps once the router runs.
struct Kept {
    threads: Threads,
    signal: Arc<Signal>,
}

struct Inner {
    guard: Guard,
    kept: Mutex<Option<Kept>>,
    /// Marks of writes applied before the router's threads were kept.
    waiting: Mutex<Vec<Mark>>,
    /// Run after each change of a verdict, with the guard: on the writer's
    /// thread after a mark, on a blocking thread after a hash.
    after: Box<dyn Fn(&Guard) + Send + Sync>,
}

/// **A guard followed**: told of each write and read on the writer's
/// thread, its marks hashed on the router's blocking threads. The deploy
/// of the `swap` program has one, the venues another.
#[derive(Clone)]
pub(crate) struct Follow(Arc<Inner>);

impl Follow {
    pub fn new(guard: Guard, after: Box<dyn Fn(&Guard) + Send + Sync>) -> Follow {
        Follow(Arc::new(Inner {
            guard,
            kept: Mutex::new(None),
            waiting: Mutex::new(Vec::new()),
            after,
        }))
    }

    pub fn guard(&self) -> &Guard {
        &self.0.guard
    }

    /// The accounts its programs' code is in, each once.
    pub fn keys(&self) -> Vec<Address> {
        self.0.guard.programs().iter().map(|p| p.key).collect()
    }

    /// Whether `key` is the code of a program it follows.
    pub fn follows(&self, key: &Address) -> bool {
        self.0.guard.followed(key).is_some()
    }

    /// **An account the writer applied**, from the feed, or read: a write
    /// of a followed program's code taken marks its subjects at once, and
    /// its build is given to a blocking thread. Whether it was taken.
    pub fn written(&self, write: &AccountWrite, origin: Origin) -> bool {
        if !self.follows(&write.key) {
            return false;
        }
        let data = (write.lamports > 0).then(|| write.data.clone());
        match self.0.guard.written(&write.key, write.slot, data, origin) {
            dad_verify::Written::NotFollowed
            | dad_verify::Written::Older
            | dad_verify::Written::Same => false,
            dad_verify::Written::Marked(mark) => {
                (self.0.after)(&self.0.guard);
                if let Some(mark) = mark {
                    self.hash(mark);
                }
                self.signal();
                true
            }
        }
    }

    /// **A program's data account read by its header** ([`Guard::headed`]):
    /// whether that was enough, and its code is not to be read.
    fn headed(&self, head: &Head, named: &[ProgramBuild]) -> bool {
        let (Some(account), Some(len)) = (&head.read.account, head.len) else {
            return false;
        };
        let (guard, read) = (&self.0.guard, &head.read);
        let known = guard.headed(&read.key, read.slot, &account.data, len, named);
        if known == Some(true) {
            (self.0.after)(guard);
            self.signal();
        }
        known.is_some()
    }

    /// **Replaces the builds an operator accepts**: every subject judged
    /// again, and what runs after a change of a verdict run. Whether the
    /// list changed.
    pub fn accept(&self, accept: &[[u8; 32]]) -> bool {
        if !self.0.guard.accept(accept) {
            return false;
        }
        (self.0.after)(&self.0.guard);
        self.signal();
        true
    }

    /// **`builds` proved for the subject at `place`, or no longer**
    /// ([`Guard::proved`]), and what runs after a change of a verdict run.
    pub fn proved(&self, place: usize, builds: &[[u8; 32]], proved: bool) {
        if self.0.guard.proved(place, builds, proved) {
            (self.0.after)(&self.0.guard);
            self.signal();
        }
    }

    /// Wakes the task that keeps readiness, once the router runs.
    pub fn signal(&self) {
        if let Some(kept) = lock(&self.0.kept).as_ref() {
            kept.signal.give();
        }
    }

    /// Gives `mark` to a blocking thread, or keeps it until the router's
    /// threads are.
    fn hash(&self, mark: Mark) {
        let mut waiting = lock(&self.0.waiting);
        let kept = lock(&self.0.kept);
        let Some(kept) = kept.as_ref() else {
            waiting.push(mark);
            return;
        };
        let (me, signal) = (self.clone(), kept.signal.clone());
        // Its future is let go: the work runs all the same.
        drop(kept.threads.blocking(move || {
            if me.0.guard.hashed(mark.hash()) {
                (me.0.after)(&me.0.guard);
                signal.give();
            }
        }));
    }

    /// Hashes, here and now, the marks that wait for the router's
    /// threads: a test of a task that was never started.
    #[cfg(test)]
    pub fn hash_waiting(&self) -> usize {
        let marks = std::mem::take(&mut *lock(&self.0.waiting));
        let n = marks.len();
        for mark in marks {
            if self.0.guard.hashed(mark.hash()) {
                (self.0.after)(&self.0.guard);
            }
        }
        n
    }

    /// **Starts following**: the router's threads kept, and the marks
    /// that waited for them hashed.
    pub fn spawn(&self, ctx: &Arc<Ctx>) {
        let waiting = {
            let mut waiting = lock(&self.0.waiting);
            *lock(&self.0.kept) = Some(Kept {
                threads: ctx.threads.clone(),
                signal: ctx.ready.signal.clone(),
            });
            std::mem::take(&mut *waiting)
        };
        for mark in waiting {
            self.hash(mark);
        }
    }
}

/// **A read of the node as the writer applies it**: what a feed's write
/// of the same account is.
pub(crate) fn as_write(read: &Read) -> AccountWrite {
    let (owner, lamports, data) = match &read.account {
        Some(a) => (a.owner, a.lamports, a.data.clone()),
        None => (Address::default(), 0, Arc::from(Vec::new())),
    };
    AccountWrite {
        key: read.key,
        owner,
        lamports,
        data,
        slot: read.slot,
        order: dad_source::WriteOrder::UNKNOWN,
        cause: None,
    }
}

/// Whether `key` is an account the deploy or the guard follows outside
/// the store.
fn followed(ctx: &Ctx, key: &Address) -> bool {
    ctx.tasks.deploy.follows(key) || ctx.tasks.verify.follow.follows(key)
}

/// **Reads of the node, posted to the writer.** Those of the accounts the
/// deploy and the guard follow are told to them as reads, on the writer's
/// thread in the order of everything it applies, and to nothing else (no
/// venue claims them: the store would drop them); the others go to the
/// store as any read.
pub(crate) fn post_reads(ctx: &Arc<Ctx>, reads: Vec<Read>) {
    let (ours, rest): (Vec<Read>, Vec<Read>) =
        reads.into_iter().partition(|r| followed(ctx, &r.key));
    if !rest.is_empty() {
        ctx.poster.post(Ask::Read(rest));
    }
    if ours.is_empty() {
        return;
    }
    // Weak: a read posted and never applied holds nothing of the router.
    let weak = Arc::downgrade(ctx);
    ctx.poster.post(Ask::Opened(Box::new(move |_w, _f| {
        if let Some(ctx) = weak.upgrade() {
            for read in &ours {
                ctx.tasks.deploy.read(read);
                ctx.tasks.verify.read(read);
            }
        }
    })));
}

/// **The programs' code among `keys` read by its header**, one call for all
/// of them: the keys that answered enough ([`Follow::headed`]), each with
/// the slot it was read at. The others are to be read whole, all of them
/// where the provider does not offer the call or it failed.
async fn headers(ctx: &Arc<Ctx>, keys: &[Address]) -> Vec<(Address, u64)> {
    let verify = &ctx.tasks.verify;
    let programs: Vec<Address> = (keys.iter().copied())
        .filter(|key| verify.follow.follows(key))
        .collect();
    if programs.is_empty() {
        return Vec::new();
    }
    let heads = ctx.reader.heads(&programs, PROGRAM_DATA_HEADER).await;
    (heads.unwrap_or_default().iter())
        .filter(|head| verify.follow.headed(head, &verify.named))
        .map(|head| (head.read.key, head.read.slot))
        .collect()
}

/// The keys of `keys` that are not among `known`.
fn left(keys: &[Address], known: &[(Address, u64)]) -> Vec<Address> {
    (keys.iter().copied())
        .filter(|key| known.iter().all(|(of, _)| of != key))
        .collect()
}

/// **The programs the guard follows, read again**: by their headers
/// ([`headers`]), then whole where that was not enough, and told to it.
/// The slot each was read at.
pub(crate) async fn programs(
    ctx: &Arc<Ctx>,
    keys: &[Address],
) -> Result<Vec<(Address, u64)>, ReadError> {
    let mut slots = headers(ctx, keys).await;
    let whole = left(keys, &slots);
    if !whole.is_empty() {
        let reads = ctx.reader.accounts(&whole, Lane::Background).await?;
        slots.extend(reads.iter().map(|read| (read.key, read.slot)));
        post_reads(ctx, reads);
    }
    Ok(slots)
}

/// **Reads `keys` again and again**: at once, then every `every` where
/// one is given, and as soon as the repair of a hole in the feed is done
/// (the store's `reread_done_to` moved). A round is one call for the
/// headers of the programs among them ([`headers`]) and one for the
/// others; where that one fails, each key of it is read alone, asked again
/// on its own every [`READ_AGAIN`] until it answers, holding back no other.
pub(crate) fn reread(ctx: &Arc<Ctx>, keys: Vec<Address>, every: Option<Duration>) {
    if keys.is_empty() {
        return;
    }
    let flying: Arc<Vec<AtomicBool>> =
        Arc::new(keys.iter().map(|_| AtomicBool::new(false)).collect());
    let (task, timer) = (ctx.clone(), ctx.threads.timer());
    ctx.threads.task(async move {
        let ctx = task;
        loop {
            if ctx.stop.is_stopped() {
                return;
            }
            let repaired = ctx.store.coverage().reread_done_to;
            let round = Instant::now();
            let whole = left(&keys, &headers(&ctx, &keys).await);
            let read = match whole.is_empty() {
                true => Ok(Vec::new()),
                false => ctx.reader.accounts(&whole, Lane::Background).await,
            };
            match read {
                Ok(reads) => post_reads(&ctx, reads),
                Err(e) => {
                    // A provider that asked to wait is asked again no
                    // sooner, each key alone.
                    let wait = limited(&e);
                    let asked = |(_, key): &(usize, &Address)| whole.contains(key);
                    for (at, key) in keys.iter().enumerate().filter(asked) {
                        if !flying[at].swap(true, Ordering::AcqRel) {
                            alone(&ctx, *key, flying.clone(), at, wait);
                        }
                    }
                }
            }
            loop {
                if ctx.stop.is_stopped() {
                    return;
                }
                timer.sleep(LOOK_EVERY).await;
                let due = every.is_some_and(|every| round.elapsed() >= every);
                if due || ctx.store.coverage().reread_done_to > repaired {
                    break;
                }
            }
        }
    });
}

/// How long a provider that answered `e` asked to be left alone.
fn limited(e: &ReadError) -> Duration {
    match e {
        ReadError::Limited { wait_ms } => Duration::from_millis(*wait_ms),
        _ => Duration::ZERO,
    }
}

/// Reads `key` alone, after `first`, until it answers: again every
/// [`READ_AGAIN`], or later where the provider asked to wait longer.
fn alone(ctx: &Arc<Ctx>, key: Address, flying: Arc<Vec<AtomicBool>>, at: usize, first: Duration) {
    let (task, timer) = (ctx.clone(), ctx.threads.timer());
    ctx.threads.task(async move {
        let ctx = task;
        if !first.is_zero() {
            timer.sleep(first).await;
        }
        loop {
            if ctx.stop.is_stopped() {
                return;
            }
            let asked = [key];
            match ctx.reader.accounts(&asked, Lane::Background).await {
                Ok(reads) => {
                    post_reads(&ctx, reads);
                    flying[at].store(false, Ordering::Release);
                    return;
                }
                Err(e) => timer.sleep(READ_AGAIN.max(limited(&e))).await,
            }
        }
    });
}

/// A build by its hash, as everybody writes it.
pub(crate) fn hex(hash: &[u8; 32]) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

/// **What an unverified subject is**, in a sentence: `what` names the
/// account its code is in.
pub(crate) fn said_of(u: &Unverified, what: &str) -> String {
    match u.why {
        Why::Unread => format!("{what} of {} not read yet", u.program),
        Why::Hashing => format!(
            "{what} of {} written at slot {}, being hashed",
            u.program, u.slot
        ),
        Why::Build => format!(
            "{} runs the build {} since slot {}, which no list accepts",
            u.program,
            u.sha256.as_ref().map_or_else(String::new, hex),
            u.slot
        ),
        Why::Unreadable(why) => format!(
            "{what} of {} holds no build at slot {}: {}",
            u.program,
            u.slot,
            why.words()
        ),
        Why::Absent => format!("{what} of {} is not on chain at slot {}", u.program, u.slot),
    }
}

/// **The venues a request leaves out**: those unverified, and of them
/// those held out of routes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Held {
    pub unverified: VenueSet,
    pub held_out: VenueSet,
}

/// **What a request loads of the guard, in one load**: the venues it
/// leaves out, and the length of the account each program's code is in
/// for the build it runs ([`dad_verify::Guard::lengths`]), which a build
/// counts the program at, at no less than the image its module declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Guarded {
    pub held: Held,
    pub images: Vec<(Address, u32)>,
    /// The token programs that run a build no list accepts, and of them
    /// those whose tokens' routes are held out (none under `warn`).
    pub unverified_tokens: Vec<Address>,
    pub held_tokens: Vec<Address>,
}

/// **The file of accepted builds** (`verify.accept_file`), as it was last
/// read.
struct AcceptFile {
    path: PathBuf,
    /// The builds of `verify.accept`, accepted beside the file's.
    listed: Vec<[u8; 32]>,
    /// What the file held when it was last read, and why it did not read
    /// where it did not.
    last: Mutex<(Option<Vec<u8>>, Option<String>)>,
}

impl AcceptFile {
    /// The builds accepted where the file holds `bytes`: those of
    /// `verify.accept`, then the file's, each once.
    fn builds(&self, bytes: &[u8]) -> Result<Vec<[u8; 32]>, String> {
        let text = std::str::from_utf8(bytes).map_err(|_| "is not text".to_string())?;
        let mut all = self.listed.clone();
        for build in accepted_builds(text)? {
            if !all.contains(&build) {
                all.push(build);
            }
        }
        Ok(all)
    }

    /// **The file read now**: the builds it accepts where it changed
    /// since it was last read and reads, `None` where it did not change
    /// or does not read (why kept for readiness).
    fn read_again(&self) -> Option<Vec<[u8; 32]>> {
        let read = std::fs::read(&self.path).map_err(|e| format!("cannot be read: {e}"));
        let mut last = lock(&self.last);
        let bytes = match read {
            Ok(bytes) => bytes,
            Err(why) => {
                last.1 = Some(why);
                return None;
            }
        };
        if last.0.as_deref() == Some(bytes.as_slice()) {
            return None;
        }
        match self.builds(&bytes) {
            Ok(builds) => {
                *last = (Some(bytes), None);
                Some(builds)
            }
            Err(why) => {
                last.1 = Some(why);
                None
            }
        }
    }

    /// Why the file does not read now, where it does not.
    fn unread(&self) -> Option<String> {
        lock(&self.last).1.clone()
    }
}

/// The guard's task.
pub(crate) struct Verify {
    follow: Follow,
    /// The builds the venues' modules and the repository name, each with
    /// the slot of its deploy.
    named: Vec<ProgramBuild>,
    /// When the router's start began following: the warm-up's start.
    born: OnceLock<Instant>,
    on_unverified: OnUnverified,
    /// Each venue's identifier, in the registry's order.
    names: Vec<&'static str>,
    /// The token programs followed, the guard's subjects after the
    /// venues'.
    tokens: Vec<Address>,
    held: Arc<Cell<Guarded>>,
    accept_file: Option<Arc<AcceptFile>>,
    /// The answers a held token program took.
    held_routes: std::sync::atomic::AtomicU64,
}

/// **The token programs the guard follows**: those `dad-tx` declares under
/// the upgradeable loader, of which [`dad_verify::TOKEN_BUILDS`] names a
/// build. A program under a loader that cannot upgrade is not followed.
pub fn token_programs() -> Vec<Address> {
    dad_tx::budget::IMAGES
        .iter()
        .filter(|(program, image)| {
            matches!(image, dad_venue::Image::Upgradeable(_))
                && dad_verify::TOKEN_BUILDS
                    .iter()
                    .any(|b| b.program == *program)
        })
        .map(|(program, _)| *program)
        .collect()
}

/// A token program's name, as readiness and the metrics write it.
pub fn token_name(program: &Address) -> &'static str {
    if *program == dad_token::address::TOKEN_PROGRAM {
        "SplToken"
    } else if *program == dad_token::address::TOKEN_2022_PROGRAM {
        "Token2022"
    } else {
        "TokenProgram"
    }
}

impl Verify {
    pub fn new(settings: &Settings, registry: &Arc<Registry>) -> Result<Verify, StartError> {
        let tokens = token_programs();
        let subjects = registry
            .venues()
            .iter()
            .map(|v| Subject::of_venue(v.info()))
            .chain(tokens.iter().map(|program| dad_verify::token(*program)))
            .collect();
        let venues = registry.venues().len();
        let accept_file = match &settings.verify.accept_file {
            None => None,
            Some(path) => {
                let file = AcceptFile {
                    path: path.clone(),
                    listed: settings.verify.accept.clone(),
                    last: Mutex::new((None, None)),
                };
                // At the start a file that does not read stops it, named,
                // as a setting that does not read does.
                let refused = |why: String| StartError::Setting {
                    key: "verify.accept_file",
                    why: format!("{}: {why}", path.display()),
                };
                let bytes =
                    std::fs::read(path).map_err(|e| refused(format!("cannot be read: {e}")))?;
                let builds = file.builds(&bytes).map_err(refused)?;
                *lock(&file.last) = (Some(bytes), None);
                Some((Arc::new(file), builds))
            }
        };
        let accept = accept_file
            .as_ref()
            .map_or_else(|| settings.verify.accept.clone(), |(_, b)| b.clone());
        let guard = Guard::new(subjects, &accept);
        let stop = settings.verify.on_unverified == OnUnverified::Stop;
        let held = Arc::new(Cell::new(None));
        let publish = Mutex::new(());
        let cell = held.clone();
        let followed = tokens.clone();
        let after = Box::new(move |guard: &Guard| {
            // One at a time: the cell is replaced from the writer's thread
            // and from the blocking threads, each time with every verdict
            // as it stands.
            let _one = lock(&publish);
            cell.replace(Some(Arc::new(sets(guard, venues, &followed, stop))));
        });
        let follow = Follow::new(guard, after);
        held.replace(Some(Arc::new(sets(follow.guard(), venues, &tokens, stop))));
        let named = (registry.venues().iter())
            .flat_map(|v| v.info().proved)
            .chain(dad_verify::TOKEN_BUILDS)
            .copied()
            .collect();
        Ok(Verify {
            follow,
            named,
            born: OnceLock::new(),
            on_unverified: settings.verify.on_unverified,
            names: registry.venues().iter().map(|v| v.info().name).collect(),
            tokens,
            held,
            accept_file: accept_file.map(|(file, _)| file),
            held_routes: std::sync::atomic::AtomicU64::new(0),
        })
    }

    /// The guard and what follows it: what the router's own proof of a
    /// build asks and tells ([`super::trial`]).
    pub fn follow(&self) -> &Follow {
        &self.follow
    }

    /// What a request loads of the guard: the programs' lengths a build
    /// counts.
    pub fn images(&self) -> Vec<(Address, u32)> {
        self.guarded().images.clone()
    }

    /// Whether `key` holds the code of a program the guard follows.
    pub fn follows(&self, key: &Address) -> bool {
        self.follow.follows(key)
    }

    /// **Reads the file of accepted builds again** every [`ACCEPT_EVERY`]
    /// while the router runs, and gives the guard what it lists where it
    /// changed.
    fn follow_accept_file(&self, ctx: &Arc<Ctx>) {
        let Some(file) = self.accept_file.clone() else {
            return;
        };
        let (task, timer, follow) = (ctx.clone(), ctx.threads.timer(), self.follow.clone());
        ctx.threads.task(async move {
            let ctx = task;
            loop {
                timer.sleep(ACCEPT_EVERY).await;
                if ctx.stop.is_stopped() {
                    return;
                }
                // A small file of the operator's, read off the workers.
                let read = file.clone();
                let builds = ctx.threads.blocking(move || read.read_again()).await;
                match builds {
                    Some(Some(builds)) => {
                        follow.accept(&builds);
                    }
                    // Unchanged, or not read: readiness says which.
                    _ => follow.signal(),
                }
            }
        });
    }

    /// A read of the node, applied by the writer.
    pub fn read(&self, read: &Read) {
        self.follow.written(&as_write(read), Origin::Read);
    }

    /// **Red `programs_unread`** while a program was never read and the
    /// warm-up is not over; and past it, under `stop`, while every venue is
    /// held out for want of a read, or every token program was never read.
    /// A venue or a token program held out for a build its list does not
    /// name is not held out for want of a read: a known upgrade stays a
    /// warning, and one program read leaves the others warned of on their
    /// own.
    fn programs_unread(&self) -> Option<Said<Code>> {
        let guard = self.follow.guard();
        let unread = guard.unread();
        let over = self.born.get().is_some_and(|b| b.elapsed() >= WARM_UP);
        if unread > 0 && !over {
            return Some(Said {
                code: Code::ProgramsUnread,
                name: None,
                detail: format!(
                    "{unread} of the {} programs the venues run not read yet",
                    guard.programs().len()
                ),
            });
        }
        let unread_at = |at| {
            matches!(
                guard.status(at),
                Status::Unverified(Unverified {
                    why: Why::Unread,
                    ..
                })
            )
        };
        let stop = self.on_unverified == OnUnverified::Stop;
        let venues = stop && !self.names.is_empty() && (0..self.names.len()).all(&unread_at);
        if venues {
            return Some(Said {
                code: Code::ProgramsUnread,
                name: None,
                detail: "no venue's program was read: every venue is held out".to_string(),
            });
        }
        let tokens = stop
            && !self.tokens.is_empty()
            && (0..self.tokens.len()).all(|at| unread_at(self.names.len() + at));
        tokens.then(|| Said {
            code: Code::ProgramsUnread,
            name: None,
            detail: "no token program was read: every token route is held out".to_string(),
        })
    }

    fn held(&self) -> Held {
        self.held
            .with(|g| g.map(|g| g.held))
            .unwrap_or_else(|| self.nothing_known().held)
    }

    fn guarded(&self) -> Arc<Guarded> {
        self.held
            .load()
            .unwrap_or_else(|| Arc::new(self.nothing_known()))
    }

    /// The cell is filled when the task is made; were it not, nothing
    /// would be known of any venue.
    fn nothing_known(&self) -> Guarded {
        Guarded {
            held: Held {
                unverified: VenueSet::ALL,
                held_out: match self.on_unverified {
                    OnUnverified::Stop => VenueSet::ALL,
                    OnUnverified::Warn => VenueSet::NONE,
                },
            },
            images: Vec::new(),
            unverified_tokens: self.tokens.clone(),
            held_tokens: match self.on_unverified {
                OnUnverified::Stop => self.tokens.clone(),
                OnUnverified::Warn => Vec::new(),
            },
        }
    }
}

/// The venues of `guard` unverified and held out, the first `venues` of
/// its subjects, and the token programs after them, `stop` holding out
/// those unverified; and the length of each program's account.
fn sets(guard: &Guard, venues: usize, tokens: &[Address], stop: bool) -> Guarded {
    let mut unverified = VenueSet::NONE;
    for at in 0..venues {
        if guard.verdict(at) == Verdict::Unverified {
            unverified = unverified.with(VenueIx(u16::try_from(at).unwrap_or(u16::MAX)));
        }
    }
    let unverified_tokens: Vec<Address> = tokens
        .iter()
        .enumerate()
        .filter(|(at, _)| guard.verdict(venues + at) == Verdict::Unverified)
        .map(|(_, program)| *program)
        .collect();
    Guarded {
        held: Held {
            unverified,
            held_out: if stop { unverified } else { VenueSet::NONE },
        },
        images: guard
            .lengths()
            .into_iter()
            .map(|(program, len)| (program, u32::try_from(len).unwrap_or(u32::MAX)))
            .collect(),
        unverified_tokens: unverified_tokens.clone(),
        held_tokens: if stop { unverified_tokens } else { Vec::new() },
    }
}

impl Verify {
    /// Its reds and warnings; `lacks` says why the venue at a place is not
    /// back on this router's own proof, where one is looked for.
    fn say(&self, view: &mut ReadyView, lacks: impl Fn(usize) -> Option<String>) {
        view.reds.extend(self.programs_unread());
        if let Some(why) = self.accept_file.as_ref().and_then(|f| f.unread()) {
            view.warnings.push(Said {
                code: Warning::AcceptUnread,
                name: None,
                detail: format!(
                    "verify.accept_file {why}: the {} builds it accepted when it last read are kept",
                    self.follow.guard().accepted().len()
                ),
            });
        }
        let held = self.held();
        for (at, name) in self.names.iter().enumerate() {
            let ix = VenueIx(u16::try_from(at).unwrap_or(u16::MAX));
            if !held.unverified.has(ix) {
                continue;
            }
            let Status::Unverified(u) = self.follow.guard().status(at) else {
                continue;
            };
            let detail = said_of(&u, "the code");
            if held.held_out.has(ix) {
                let lacks = lacks(at).map_or(String::new(), |why| format!("; {why}"));
                view.warnings.push(Said {
                    code: Warning::HeldOut,
                    name: Some(name.to_string()),
                    detail: format!("held out of routes: {detail}{lacks}"),
                });
            }
            view.warnings.push(Said {
                code: Warning::Unverified,
                name: Some(name.to_string()),
                detail,
            });
        }
        let guarded = self.guarded();
        for (at, program) in self.tokens.iter().enumerate() {
            if !guarded.unverified_tokens.contains(program) {
                continue;
            }
            let Status::Unverified(u) = self.follow.guard().status(self.names.len() + at) else {
                continue;
            };
            let detail = said_of(&u, "the code");
            let name = token_name(program);
            if guarded.held_tokens.contains(program) {
                view.warnings.push(Said {
                    code: Warning::HeldOut,
                    name: Some(name.to_string()),
                    detail: format!("the routes that move its tokens held out: {detail}"),
                });
            }
            view.warnings.push(Said {
                code: Warning::Unverified,
                name: Some(name.to_string()),
                detail,
            });
        }
    }

    /// Its metrics.
    fn tell(&self, out: &mut dyn Report) {
        let held = self.held();
        for (at, name) in self.names.iter().enumerate() {
            let ix = VenueIx(u16::try_from(at).unwrap_or(u16::MAX));
            out.gauge(
                "venue_unverified",
                "1 where a venue's program runs a build its module was not proved on, or one not read yet.",
                &[("venue", name)],
                i64::from(held.unverified.has(ix)),
            );
        }
        out.gauge(
            "venue_programs_unread",
            "The programs the venues run that were never read since the start.",
            &[],
            i64::try_from(self.follow.guard().unread()).unwrap_or(i64::MAX),
        );
        out.gauge(
            "venue_unverified_stop",
            "1 where an unverified venue is held out of routes, 0 where it is warned of.",
            &[],
            i64::from(self.on_unverified == OnUnverified::Stop),
        );
        let guarded = self.guarded();
        for program in &self.tokens {
            out.gauge(
                "token_program_unverified",
                "1 where a token program runs a build the router does not accept, or one not read yet.",
                &[("program", token_name(program))],
                i64::from(guarded.unverified_tokens.contains(program)),
            );
        }
        out.counter(
            "routes_held_token_program_total",
            "Answers a token program held out: a route that moves a token of it, not served or built.",
            &[],
            self.held_routes.load(Ordering::Relaxed),
        );
        out.gauge(
            "verify_accepted_builds",
            "The builds an operator accepts now, of verify.accept and verify.accept_file.",
            &[],
            i64::try_from(self.follow.guard().accepted().len()).unwrap_or(i64::MAX),
        );
        out.gauge(
            "verify_accept_file_unread",
            "1 while the file of accepted builds does not read and its last list is kept.",
            &[],
            i64::from(
                self.accept_file
                    .as_ref()
                    .is_some_and(|f| f.unread().is_some()),
            ),
        );
    }
}

impl Task for Verify {
    fn watch(&self, want: &mut Want) {
        for key in self.follow.keys() {
            if !want.keys.contains(&key) {
                want.keys.push(key);
            }
        }
    }

    fn spawn(&self, ctx: &Arc<Ctx>, _threads: &Threads) -> Result<(), StartError> {
        let _ = self.born.set(Instant::now());
        self.follow.spawn(ctx);
        reread(ctx, self.follow.keys(), None);
        self.follow_accept_file(ctx);
        Ok(())
    }

    fn written(&self, _w: &mut Writer<'_>, _put: &Put, write: &AccountWrite) {
        self.follow.written(write, Origin::Feed);
    }

    fn said(&self, ctx: &Ctx, view: &mut ReadyView) {
        self.say(view, |place| ctx.tasks.trial.lacks(ctx, place));
    }

    fn report(&self, _ctx: &Ctx, out: &mut dyn Report) {
        self.tell(out);
    }
}

/// [`Router::held_out`], for a task.
pub(crate) fn held_out(ctx: &Ctx) -> VenueSet {
    let mut out = ctx.tasks.verify.held().held_out;
    let red = ctx.tasks.selfcheck.held_out();
    if !red.is_empty() {
        for place in 0..VenueSet::PLACES {
            if red.has(VenueIx(place)) {
                out = out.with(VenueIx(place));
            }
        }
    }
    out
}

/// **What the guard knows of a venue's programs**: the builds its module
/// names, and the build each runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VenueBuilds {
    pub status: Status,
    /// Each program followed for the venue, the builds its module was
    /// proved on, and what it runs.
    pub programs: Vec<(Address, Vec<[u8; 32]>, Running)>,
}

impl Router {
    fn verify(&self) -> &Verify {
        &self.ctx.tasks.verify
    }

    /// **The venues unverified**, and of them those **held out** of
    /// routes (none under `warn`): one load. A search leaves the held out
    /// out of the venues it is asked for; the self-check holds an
    /// unverified venue to its first measured mismatch.
    pub fn held(&self) -> Held {
        self.verify().held()
    }

    /// **The token program held out that a step of `routes` moves a token
    /// of**, as `guarded` holds them out: the first, by the mint's token
    /// program as the index holds the mint. `None` where none is held
    /// out, under `warn` always.
    pub(crate) fn token_held_in(&self, guarded: &Guarded, routes: &[Route]) -> Option<Address> {
        if guarded.held_tokens.is_empty() {
            return None;
        }
        let index = &*self.ctx.index;
        routes
            .iter()
            .flat_map(|r| r.steps.iter())
            .flat_map(|s| [s.input, s.output])
            .find_map(|mint| {
                let program = index
                    .mint(&mint)
                    .and_then(|id| index.mint_info(id).mint.ok())
                    .map(|m| m.program)?;
                guarded.held_tokens.contains(&program).then_some(program)
            })
    }

    /// **An answer that moves a token of a token program held out** is
    /// answered `token_program_unverified`, naming the program, and
    /// counted. Nothing is loaded but the cell where no program is held.
    pub(crate) fn hold_tokens(&self, answer: &mut Result<Answer, NoAnswer>) {
        let Ok(found) = answer else {
            return;
        };
        let held = self
            .verify()
            .held
            .with(|g| g.is_some_and(|g| !g.held_tokens.is_empty()));
        if !held {
            return;
        }
        let guarded = self.guarded();
        if let Some(program) = self.token_held_in(&guarded, &found.routes) {
            self.verify().held_routes.fetch_add(1, Ordering::Relaxed);
            *answer = Err(NoAnswer::TokenProgramUnverified(program));
        }
    }

    /// **What a build loads of the guard, in one load**: the venues held
    /// out, and the length of the account each program's code is in for
    /// the build it runs, which the build counts the program at, at no
    /// less than its declared image.
    pub(crate) fn guarded(&self) -> Arc<Guarded> {
        self.verify().guarded()
    }

    /// **The venues held out of routes**: unverified under
    /// `verify.on_unverified = stop`, and red for their fills under
    /// `selfcheck.stop_on_red`.
    pub fn held_out(&self) -> VenueSet {
        held_out(&self.ctx)
    }

    /// **Venue `venue`'s status**: verified, accepted by the operator, or
    /// unverified and why.
    pub fn verified(&self, venue: VenueIx) -> Status {
        self.verify().follow.guard().status(usize::from(venue.0))
    }

    /// **What the guard knows of venue `venue`'s programs**, for a page
    /// that lists the venues.
    pub fn venue_builds(&self, venue: VenueIx) -> VenueBuilds {
        let guard = self.verify().follow.guard();
        let at = usize::from(venue.0);
        VenueBuilds {
            status: guard.status(at),
            programs: guard
                .running(at)
                .into_iter()
                .map(|(program, running)| (program, guard.builds(at, &program).to_vec(), running))
                .collect(),
        }
    }

    /// **Says `unverified` on every step of `routes`** (an answer's)
    /// whose venue is: a route served through a venue whose program changed,
    /// under `warn` or on this router's own proof of its build
    /// (`verify.own_proof`). A build declares such a step more compute than
    /// its model says.
    pub fn mark_unverified(&self, routes: &mut [Route]) {
        let unverified = self.held().unverified;
        let own = self.ctx.tasks.trial.own();
        let own = own.map_or(VenueSet::NONE, |own| own.venues);
        if unverified.is_empty() && own.is_empty() {
            return;
        }
        for route in routes.iter_mut() {
            for step in route.steps.iter_mut() {
                step.unverified |= unverified.has(step.venue) || own.has(step.venue);
            }
        }
    }

    /// **Whether a pinned plan may be built** as the guard and the
    /// self-check stand: the first step through a venue the guard holds
    /// out answers 409 `venue_unverified`, with the venue's identifier;
    /// through a venue held out for its fills, 409 `venue_red`, with the
    /// bar it passed.
    pub fn pinned_through(&self, plan: &PinnedRoutes) -> Result<(), (Code, String)> {
        let held_out = self.held().held_out;
        let red = self.ctx.tasks.selfcheck.held_out();
        let own = self.ctx.tasks.trial.own();
        if held_out.is_empty() && red.is_empty() && own.is_none() {
            return Ok(());
        }
        let venues = self.ctx.registry.venues();
        for step in plan.routes.iter().flat_map(|r| r.steps.iter()) {
            let at = venues.iter().position(|v| v.info().id == step.venue);
            if let Some(at) = at {
                let ix = VenueIx(u16::try_from(at).unwrap_or(u16::MAX));
                let own = own.as_ref().is_some_and(|own| !own.serves(ix, &step.pool));
                if held_out.has(ix) || own {
                    return Err((Code::VenueUnverified, venues[at].info().name.to_string()));
                }
                if red.has(ix) {
                    let label = self.dialect().venue_label(venues[at].info());
                    let breach = self.ctx.tasks.selfcheck.oracle(at, label).breach;
                    return Err((Code::VenueRed, breach.unwrap_or_default()));
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, LazyLock};
    use std::time::{Duration, Instant};

    use dad_api::{PinnedRoute, PinnedStep};
    use dad_search::route::Step;
    use dad_testkit::deploy::{self, executable, Deploy as Made};
    use dad_testkit::{KIT_CURVE, KIT_VAULTS};
    use dad_venue::{
        Account, Accounts, Candidate, Image, Info, Mode, Pool, ProgramBuild, Refusal, Row, Venue,
        VenueId,
    };

    use super::*;
    use crate::deploy::tests::{push, router, settings, wait, write, Node};
    use crate::Module;

    /// The program of a made-up venue its module was proved on: the kit's
    /// build is the one it names.
    const PROGRAM: Address = Address::new_from_array([0x51; 32]);

    /// **A made-up venue proved on a build**: the kit's pool of two vaults,
    /// as far as anything but its programs goes, at a program of its own
    /// whose builds its module names.
    struct Proved;

    static INFO: LazyLock<Info> = LazyLock::new(|| {
        let proved: &'static [ProgramBuild] = Box::leak(Box::new([ProgramBuild {
            program: PROGRAM,
            sha256: deploy::build(),
            deployed_slot: 1,
        }]));
        Info {
            id: VenueId(250),
            name: "KitProved",
            label: "Kit Proved",
            aliases: &[],
            program: PROGRAM,
            image: Image::Upgradeable(10_000),
            also_loads: &[],
            watch: &[],
            proved,
            ..*KIT_VAULTS.info()
        }
    });

    impl Venue for Proved {
        fn info(&self) -> &'static Info {
            &INFO
        }
        fn open(&self, _at: &Candidate, _a: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
            Err(Refusal::Inactive("a made-up venue opens no pool"))
        }
        fn row(&self) -> Row {
            KIT_VAULTS.row()
        }
    }

    static PROVED: Proved = Proved;

    /// **More made-up venues proved on the kit's build**: one at a program
    /// of its own, and one whose swap loads a second program it names a
    /// build of.
    struct Made2(&'static LazyLock<Info>);

    const SECOND: Address = Address::new_from_array([0x52; 32]);
    const LOADS: Address = Address::new_from_array([0x53; 32]);
    const LOADED: Address = Address::new_from_array([0x54; 32]);

    fn proved_info(
        id: u16,
        name: &'static str,
        program: Address,
        loads: &'static [(Address, Image)],
    ) -> Info {
        let mut builds = vec![ProgramBuild {
            program,
            sha256: deploy::build(),
            deployed_slot: 1,
        }];
        builds.extend(loads.iter().map(|(p, _)| ProgramBuild {
            program: *p,
            sha256: deploy::build(),
            deployed_slot: 1,
        }));
        Info {
            id: VenueId(id),
            name,
            label: name,
            aliases: &[],
            program,
            image: Image::Upgradeable(10_000),
            also_loads: loads,
            watch: &[],
            proved: Box::leak(builds.into_boxed_slice()),
            ..*KIT_VAULTS.info()
        }
    }

    static SECOND_INFO: LazyLock<Info> =
        LazyLock::new(|| proved_info(249, "KitSecond", SECOND, &[]));
    static LOADS_INFO: LazyLock<Info> = LazyLock::new(|| {
        proved_info(
            248,
            "KitLoads",
            LOADS,
            &[(LOADED, Image::Upgradeable(20_000))],
        )
    });

    impl Venue for Made2 {
        fn info(&self) -> &'static Info {
            self.0
        }
        fn open(&self, _at: &Candidate, _a: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
            Err(Refusal::Inactive("a made-up venue opens no pool"))
        }
        fn row(&self) -> Row {
            KIT_VAULTS.row()
        }
    }

    static SECOND_VENUE: Made2 = Made2(&SECOND_INFO);
    static LOADS_VENUE: Made2 = Made2(&LOADS_INFO);

    /// The program data of `program`: the kit's build (`None`) or build
    /// `fill`, deployed at `slot`.
    fn code_of(program: Address, fill: Option<u8>, slot: u64) -> Account {
        let made = Made::of(program);
        match fill {
            None => made.kit_data(slot),
            Some(fill) => made.data_account(&executable(2_000, fill), slot),
        }
    }

    fn data_of(program: &Address) -> Address {
        dad_verify::image::program_data(program).unwrap()
    }

    fn modules() -> Vec<Module> {
        vec![Module::new(&PROVED), Module::new(&KIT_VAULTS)]
    }

    fn registry() -> Arc<Registry> {
        Arc::new(Registry::new(modules().iter().map(Module::venue)).unwrap())
    }

    fn data() -> Address {
        dad_verify::image::program_data(&PROGRAM).unwrap()
    }

    /// The program data of the made-up venue: build `fill` (`None`: the
    /// kit's, the one proved) deployed at `slot`.
    fn code(fill: Option<u8>, slot: u64) -> Account {
        let made = Made::of(PROGRAM);
        match fill {
            None => made.kit_data(slot),
            Some(fill) => made.data_account(&executable(2_000, fill), slot),
        }
    }

    /// A build of the token programs the tests' operator accepts.
    fn token_build() -> Vec<u8> {
        executable(2_000, 0x31)
    }

    /// `settings`, with the tests' build of the token programs accepted.
    fn tokens_accepted(mut settings: Settings) -> Settings {
        settings.verify.accept = vec![deploy::sha256(&token_build())];
        settings
    }

    /// Each token program's code written with the tests' build, and hashed.
    fn tokens_written(task: &Verify) {
        for program in token_programs() {
            let made = Made::of(program);
            let code = made.data_account(&token_build(), 5);
            task.follow
                .written(&write(made.data, Some(&code), 5), Origin::Feed);
        }
        task.follow.hash_waiting();
    }

    fn on(stop: bool) -> Settings {
        let mut settings = settings();
        settings.verify.on_unverified = if stop {
            OnUnverified::Stop
        } else {
            OnUnverified::Warn
        };
        settings
    }

    const ME: VenueIx = VenueIx(0);
    const KIT: VenueIx = VenueIx(1);

    /// **A venue's program is followed as it runs.** A write of
    /// its program data makes the venue unverified in that slot, before the
    /// hash; the hash of the build its module was proved on lifts it, that
    /// of another keeps it, naming it; the proved build written again
    /// lifts it again. A venue whose module names no build is never
    /// verified (red: the write ignored).
    #[test]
    fn a_venues_program_written_is_unverified_in_its_slot_and_verified_on_a_proved_hash() {
        let task = Verify::new(&settings(), &registry()).unwrap();
        let mut keys = vec![
            data(),
            dad_verify::image::program_data(&KIT_VAULTS.info().program).unwrap(),
        ];
        keys.extend(token_programs().iter().map(data_of));
        assert_eq!(task.follow.keys(), keys);
        assert!(task.held().unverified.has(ME) && task.held().unverified.has(KIT));
        assert!(task
            .follow
            .written(&write(data(), Some(&code(None, 5)), 5), Origin::Feed));
        // In the slot, before the hash.
        assert!(matches!(
            task.follow.guard().status(0),
            Status::Unverified(Unverified {
                why: Why::Hashing,
                slot: 5,
                ..
            })
        ));
        assert!(task.held().unverified.has(ME));
        assert_eq!(task.follow.hash_waiting(), 1);
        assert_eq!(task.follow.guard().status(0), Status::Verified);
        assert!(!task.held().unverified.has(ME));
        // Another build at slot 9: unverified at once, then named.
        task.follow
            .written(&write(data(), Some(&code(Some(3), 9)), 9), Origin::Feed);
        assert!(task.held().unverified.has(ME));
        task.follow.hash_waiting();
        assert_eq!(
            task.follow.guard().status(0),
            Status::Unverified(Unverified {
                program: PROGRAM,
                sha256: Some(deploy::sha256(&executable(2_000, 3))),
                slot: 9,
                why: Why::Build,
            })
        );
        task.follow
            .written(&write(data(), Some(&code(None, 12)), 12), Origin::Feed);
        task.follow.hash_waiting();
        assert!(!task.held().unverified.has(ME));
        // The kit's module names no build: written, it stays unverified.
        let kit = Made::of(KIT_VAULTS.info().program);
        task.follow
            .written(&write(kit.data, Some(&kit.kit_data(5)), 5), Origin::Feed);
        task.follow.hash_waiting();
        assert!(task.held().unverified.has(KIT));
    }

    /// **`warn`**: an unverified venue is not held out; its steps are said
    /// `unverified`, the other venue's are not; readiness warns
    /// `unverified:<venue>` and is never red for it; `venue_unverified` is 1
    /// for it, 0 for a verified one.
    #[test]
    fn under_warn_an_unverified_venue_is_quoted_marked_and_warned_of_never_red() {
        let task = Verify::new(&tokens_accepted(on(false)), &registry()).unwrap();
        tokens_written(&task);
        task.follow
            .written(&write(data(), Some(&code(None, 5)), 5), Origin::Feed);
        // The kit's program read too: no program is unread.
        let kit = Made::of(KIT_VAULTS.info().program);
        task.follow
            .written(&write(kit.data, Some(&kit.kit_data(5)), 5), Origin::Feed);
        task.follow.hash_waiting();
        let held = task.held();
        assert_eq!(held.held_out, VenueSet::NONE);
        assert_eq!(held.unverified, VenueSet::NONE.with(KIT));
        let mut view = ReadyView::default();
        task.say(&mut view, |_| None);
        assert!(view.ready());
        let warned: Vec<_> = view
            .warnings
            .iter()
            .map(|w| (w.code, w.name.as_deref()))
            .collect();
        assert_eq!(warned, [(Warning::Unverified, Some("KitVaults"))]);
        let mut text = dad_metrics::Text::new("dad_router_");
        task.tell(&mut text);
        let text = text.finish().unwrap();
        assert!(
            text.contains("dad_router_venue_unverified{venue=\"KitProved\"} 0\n"),
            "{text}"
        );
        assert!(
            text.contains("dad_router_venue_unverified{venue=\"KitVaults\"} 1\n"),
            "{text}"
        );
    }

    /// **`stop`**: the unverified venue is held out, and warned of as such,
    /// still never red.
    #[test]
    fn under_stop_an_unverified_venue_is_held_out_and_never_red() {
        let task = Verify::new(&tokens_accepted(on(true)), &registry()).unwrap();
        tokens_written(&task);
        task.follow
            .written(&write(data(), Some(&code(None, 5)), 5), Origin::Feed);
        // The kit's program read too: no program is unread.
        let kit = Made::of(KIT_VAULTS.info().program);
        task.follow
            .written(&write(kit.data, Some(&kit.kit_data(5)), 5), Origin::Feed);
        task.follow.hash_waiting();
        assert_eq!(task.held().held_out, VenueSet::NONE.with(KIT));
        let mut view = ReadyView::default();
        task.say(&mut view, |_| None);
        assert!(view.ready());
        let warned: Vec<_> = view
            .warnings
            .iter()
            .map(|w| (w.code, w.name.as_deref()))
            .collect();
        assert_eq!(
            warned,
            [
                (Warning::HeldOut, Some("KitVaults")),
                (Warning::Unverified, Some("KitVaults"))
            ]
        );
    }

    fn step(venue: VenueIx) -> Step {
        Step {
            venue,
            ..Step::default()
        }
    }

    fn pinned(venue: VenueId) -> PinnedRoutes {
        PinnedRoutes {
            input: Address::new_from_array([1; 32]),
            output: Address::new_from_array([2; 32]),
            mode: Mode::ExactIn,
            amount_in: 10,
            amount_out: 9,
            slippage_bps: 50,
            min_profit: None,
            routes: vec![PinnedRoute {
                steps: vec![PinnedStep {
                    pool: Address::new_from_array([3; 32]),
                    venue,
                    input: Address::new_from_array([1; 32]),
                    output: Address::new_from_array([2; 32]),
                    amount_in: 10,
                    amount_out: 9,
                    walk_steps: None,
                }],
                share_bps: 10_000,
            }],
            fee: None,
            requested: None,
            quote_id: None,
        }
    }

    /// **Through a running router, both settings**: the venues' code read
    /// from the node at the start; under `warn` a route's step through the
    /// unverified venue is said so and a plan pinned through it builds;
    /// under `stop` it is held out and the plan is answered 409
    /// `venue_unverified`, naming it; a write of another build into the
    /// proved venue's program data holds it out in turn.
    #[test]
    fn a_router_warns_of_or_holds_out_an_unverified_venue_as_its_setting_says() {
        for stop in [false, true] {
            let node = Arc::new(Node::default());
            let made = Made::reference();
            node.put(made.config, made.config_account(&[], false));
            node.put(made.data, made.kit_data(3));
            node.put(data(), code(None, 3));
            node.at(3);
            let router = router(modules(), on(stop), &node);
            // Its deploy and its venues' programs read: nothing of theirs
            // is red.
            let read = |r: &Router| {
                !r.held().unverified.has(ME)
                    && !r
                        .ready()
                        .reds
                        .iter()
                        .any(|red| crate::deploy::tests::ours(red.code))
            };
            assert!(wait(&router, read), "{:?}", router.verified(ME));
            let mut routes = [Route::default()];
            routes[0].steps.push(step(ME)).unwrap();
            routes[0].steps.push(step(KIT)).unwrap();
            router.mark_unverified(&mut routes);
            assert_eq!(
                routes[0]
                    .steps
                    .iter()
                    .map(|s| s.unverified)
                    .collect::<Vec<_>>(),
                [false, true]
            );
            let through_kit = router.pinned_through(&pinned(KIT_VAULTS.info().id));
            let through_me = router.pinned_through(&pinned(PROVED.info().id));
            if stop {
                assert_eq!(router.held_out(), VenueSet::NONE.with(KIT));
                assert_eq!(
                    through_kit,
                    Err((Code::VenueUnverified, "KitVaults".to_string()))
                );
                assert_eq!(Code::VenueUnverified.row().status, 409);
            } else {
                assert_eq!(router.held_out(), VenueSet::NONE);
                assert_eq!(through_kit, Ok(()));
            }
            assert_eq!(through_me, Ok(()));
            let builds = router.venue_builds(ME);
            assert_eq!(builds.status, Status::Verified);
            assert_eq!(builds.programs[0].1, [deploy::build()]);
            // Another build into the proved venue's program data.
            push(&router, write(data(), Some(&code(Some(4), 8)), 8));
            let marked = |r: &Router| r.held().unverified.has(ME);
            assert!(wait(&router, marked));
            assert_eq!(router.held_out().has(ME), stop);
            // The verdict that warns of it is not red for it.
            let warned = |r: &Router| {
                r.ready().warnings.iter().any(|w| {
                    w.code == Warning::Unverified && w.name.as_deref() == Some("KitProved")
                })
            };
            assert!(wait(&router, warned), "{:?}", router.ready().warnings);
            let reds = router.ready().reds.clone();
            assert!(
                !reds.iter().any(|r| crate::deploy::tests::ours(r.code)),
                "{reds:?}"
            );
            assert!(KIT_CURVE.info().proved.is_empty());
            assert!(node.asked.load(Ordering::Relaxed) >= 2);
            router.stop();
        }
    }

    /// **B1: a pause and an upgrade written in a hole are seen once its
    /// repair is done.** The router reads its deploy and its venue's
    /// program at its start; the feed then loses ten slots, in which the
    /// chain pauses the config and upgrades the venue's program; once the
    /// router's repair of the hole is done, the deploy is paused and the
    /// venue unverified, with no write of either from the feed (red: no
    /// read again after a repair).
    #[test]
    fn a_pause_and_an_upgrade_written_in_a_hole_are_seen_once_its_repair_is_done() {
        use dad_ingest::{Event, Gap, GapCause, Sink};
        let node = Arc::new(Node::default());
        let made = Made::reference();
        node.put(made.config, made.config_account(&[], false));
        node.put(made.data, made.kit_data(1));
        node.put(data(), code(None, 1));
        node.at(3);
        let router = router(modules(), on(false), &node);
        let read = |r: &Router| r.deploy().state().usable().is_ok() && !r.held().unverified.has(ME);
        assert!(wait(&router, read), "{:?}", router.verified(ME));
        assert!(!router.deploy().state().paused());
        // The chain pauses the config and upgrades the program in slots
        // the feed then loses: a hole of ten slots, which the router's
        // repair reads again.
        node.put(made.config, made.config_account(&[], true));
        node.put(data(), code(Some(6), 15));
        node.at(25);
        let gap = Gap {
            last: 9,
            resume: 20,
            cause: GapCause::Detached,
        };
        let _ = router.ctx.queue.lock().unwrap().push(Event::Gap(gap));
        // Once its repair is done, the deploy is paused and the venue
        // unverified.
        let seen = |r: &Router| r.deploy().state().paused() && r.held().unverified.has(ME);
        assert!(wait(&router, seen), "{:?}", router.verified(ME));
        assert!(matches!(
            router.verified(ME),
            Status::Unverified(Unverified { slot: 25, .. })
        ));
        assert_eq!(router.deploy().state().config_slot(), Some(25));
        router.stop();
    }

    /// **M2: one program that does not read holds back no other**: the
    /// first venue's program data never answers; the second's is read and
    /// verified at once, while the first stays unverified, held out under
    /// `stop` (red: the reads one after another, each until it answers).
    /// The verdict asserted is waited for: the guard's, and the sets of
    /// the held out the guard publishes after it.
    #[test]
    fn one_program_that_does_not_read_holds_back_no_other() {
        let node = Arc::new(Node::default());
        let made = Made::reference();
        node.put(made.config, made.config_account(&[], false));
        node.put(made.data, made.kit_data(1));
        node.put(data(), code(None, 1));
        node.put(data_of(&SECOND), code_of(SECOND, None, 1));
        node.refuses.lock().unwrap().push(data());
        node.at(3);
        let modules = vec![Module::new(&PROVED), Module::new(&SECOND_VENUE)];
        let router = router(modules, on(true), &node);
        let second = |r: &Router| {
            r.verified(VenueIx(1)) == Status::Verified && !r.held().unverified.has(VenueIx(1))
        };
        assert!(wait(&router, second), "{:?}", router.verified(VenueIx(1)));
        assert!(matches!(
            router.verified(ME),
            Status::Unverified(Unverified {
                why: Why::Unread,
                ..
            })
        ));
        assert_eq!(router.held_out(), VenueSet::NONE.with(ME));
        router.stop();
    }

    /// **N1: the warm-up.** While a venue's program was never read, the
    /// router is red `programs_unread`, also once the feed wrote the store;
    /// once the read comes, it is not (red: the red never said). Past the
    /// warm-up, a program never read leaves its venue unverified; under
    /// `stop`, while every venue is held out for want of a read, the router
    /// stays red (R1-M1; red: green on a market held wholly out), and once a
    /// venue's program is read, even to a build its module was not proved
    /// on, it is not; under `warn` it is green, with a warning a venue.
    #[test]
    fn the_router_is_red_until_every_venues_program_was_read() {
        let node = Arc::new(Node::default());
        let made = Made::reference();
        node.put(made.config, made.config_account(&[], false));
        node.put(made.data, made.kit_data(1));
        node.refuses.lock().unwrap().push(data());
        node.at(3);
        let router = router(vec![Module::new(&PROVED)], on(false), &node);
        assert!(wait(&router, |r| r.deploy().state().usable().is_ok()));
        std::thread::sleep(Duration::from_millis(300));
        let unread = |r: &Router| {
            r.ready()
                .reds
                .iter()
                .any(|red| red.code == Code::ProgramsUnread)
        };
        assert!(unread(&router), "{:?}", router.ready().reds);
        router.post_reads(vec![Read {
            key: data(),
            slot: 3,
            account: Some(code(None, 3)),
        }]);
        assert!(wait(&router, |r| !unread(r)), "{:?}", router.ready().reds);
        router.stop();

        // Past the warm-up.
        let long_ago = Instant::now()
            .checked_sub(WARM_UP + Duration::from_secs(1))
            .unwrap();
        let said = |task: &Verify| {
            let mut view = ReadyView::default();
            task.say(&mut view, |_| None);
            view
        };
        let red = |view: &ReadyView| {
            view.reds
                .iter()
                .map(|r| (r.code, r.detail.clone()))
                .collect::<Vec<_>>()
        };
        let task = Verify::new(&on(true), &registry()).unwrap();
        assert_eq!(said(&task).reds.len(), 1, "unread before the start");
        task.born.set(long_ago).unwrap();
        // Under `stop`, every venue held out for want of a read: red.
        assert_eq!(task.held().held_out, VenueSet::NONE.with(ME).with(KIT));
        assert_eq!(
            red(&said(&task)),
            [(
                Code::ProgramsUnread,
                "no venue's program was read: every venue is held out".to_string()
            )]
        );
        // One venue's program read, to a build its module was not proved
        // on: the venues are not all held out for want of a read. Both
        // token programs were never read, judged on their own, so under
        // `stop` the router stays red for them. The venue's known upgrade
        // does not say it.
        task.follow
            .written(&write(data(), Some(&code(Some(7), 9)), 9), Origin::Feed);
        task.follow.hash_waiting();
        assert_eq!(task.held().held_out, VenueSet::NONE.with(ME).with(KIT));
        assert_eq!(
            red(&said(&task)),
            [(
                Code::ProgramsUnread,
                "no token program was read: every token route is held out".to_string()
            )]
        );
        // Each token program read, to a build no list accepts: a known
        // upgrade. Warned of, and the router is not red for it.
        for program in token_programs() {
            let made = Made::of(program);
            let account = made.data_account(&executable(2_000, 0x77), 9);
            task.follow
                .written(&write(made.data, Some(&account), 9), Origin::Feed);
        }
        task.follow.hash_waiting();
        assert!(said(&task).ready(), "{:?}", said(&task).reds);
        assert_eq!(task.guarded().held_tokens, token_programs());
        // Under `warn`, nothing read past the warm-up: green, a warning a
        // venue.
        let task = Verify::new(&on(false), &registry()).unwrap();
        task.born.set(long_ago).unwrap();
        let view = said(&task);
        assert!(view.ready(), "{:?}", view.reds);
        // The two venues' and the two token programs'.
        assert_eq!(view.warnings.len(), 4);
        assert_eq!(task.held().held_out, VenueSet::NONE);
    }

    /// The two venues' programs written: the proved one to the build its
    /// module names, the kit's to the kit's build.
    fn venues_read(task: &Verify) {
        task.follow
            .written(&write(data(), Some(&code(None, 5)), 5), Origin::Feed);
        let kit = Made::of(KIT_VAULTS.info().program);
        task.follow
            .written(&write(kit.data, Some(&kit.kit_data(5)), 5), Origin::Feed);
        task.follow.hash_waiting();
    }

    fn aged(task: &Verify) {
        let long_ago = Instant::now()
            .checked_sub(WARM_UP + Duration::from_secs(1))
            .unwrap();
        task.born.set(long_ago).unwrap();
    }

    fn reds(task: &Verify) -> Vec<(Code, String)> {
        let mut view = ReadyView::default();
        task.say(&mut view, |_| None);
        view.reds
            .iter()
            .map(|r| (r.code, r.detail.clone()))
            .collect()
    }

    /// **Past the warm-up, under `stop`, token programs never read hold
    /// every token route**: each venue's program is read, and neither
    /// token program ever is. The router is red `programs_unread` (red:
    /// green on a market whose every token route is held out unread).
    /// Under `warn` the same reads are a warning and not red.
    #[test]
    fn past_the_warm_up_token_programs_never_read_keep_the_router_red() {
        let task = Verify::new(&on(true), &registry()).unwrap();
        aged(&task);
        venues_read(&task);
        assert!(!task.held().held_out.has(ME));
        assert_eq!(task.guarded().held_tokens, token_programs());
        assert_eq!(
            reds(&task),
            [(
                Code::ProgramsUnread,
                "no token program was read: every token route is held out".to_string()
            )]
        );
        let warned = Verify::new(&on(false), &registry()).unwrap();
        aged(&warned);
        venues_read(&warned);
        assert!(reds(&warned).is_empty(), "{:?}", reds(&warned));
    }

    /// **One token program never read is warned of on its own**: the other
    /// was read to a build the operator accepts, so not every token
    /// program is unread. The unread one holds its routes and is warned
    /// of; the router is not red, and the proved program is not held
    /// (red: both programs counted as one, or a single unread program
    /// keeping the router red).
    #[test]
    fn one_token_program_never_read_is_warned_of_on_its_own() {
        let task = Verify::new(&tokens_accepted(on(true)), &registry()).unwrap();
        aged(&task);
        venues_read(&task);
        let programs = token_programs();
        let proved = programs[0];
        let unread = programs[1];
        let made = Made::of(proved);
        let account = made.data_account(&token_build(), 5);
        task.follow
            .written(&write(made.data, Some(&account), 5), Origin::Feed);
        task.follow.hash_waiting();
        assert!(reds(&task).is_empty(), "{:?}", reds(&task));
        assert_eq!(task.guarded().held_tokens, vec![unread]);
        let mut view = ReadyView::default();
        task.say(&mut view, |_| None);
        assert!(view.warnings.iter().any(|s| {
            s.code == Warning::HeldOut && s.name.as_deref() == Some(token_name(&unread))
        }));
        assert!(view
            .warnings
            .iter()
            .all(|s| s.name.as_deref() != Some(token_name(&proved))));
    }

    /// **A known upgrade of a token program leaves the router ready**:
    /// both were read, one to a build no list accepts. Its routes are
    /// held and warned of, and readiness is not red (red: a known upgrade
    /// counted with a program never read).
    #[test]
    fn a_known_upgrade_of_a_token_program_leaves_the_router_ready() {
        let task = Verify::new(&tokens_accepted(on(true)), &registry()).unwrap();
        aged(&task);
        venues_read(&task);
        let programs = token_programs();
        let proved = programs[0];
        let upgraded = programs[1];
        let good = Made::of(proved);
        let good_account = good.data_account(&token_build(), 5);
        task.follow
            .written(&write(good.data, Some(&good_account), 5), Origin::Feed);
        let bad = Made::of(upgraded);
        let bad_account = bad.data_account(&executable(2_000, 0x79), 6);
        task.follow
            .written(&write(bad.data, Some(&bad_account), 6), Origin::Feed);
        task.follow.hash_waiting();
        assert!(reds(&task).is_empty(), "{:?}", reds(&task));
        assert_eq!(task.guarded().held_tokens, vec![upgraded]);
        let mut view = ReadyView::default();
        task.say(&mut view, |_| None);
        assert!(view.warnings.iter().any(|s| {
            s.code == Warning::Unverified && s.name.as_deref() == Some(token_name(&upgraded))
        }));
    }

    /// **R11, R12: the feed is asked for every account followed**: the
    /// deploy's config and program data, and each venue's program data
    /// (red: either task asking for none).
    #[test]
    fn the_feed_is_asked_for_every_account_the_deploy_and_the_guard_follow() {
        let node = Arc::new(Node::default());
        let router = router(modules(), on(false), &node);
        let made = Made::reference();
        let (_, want) = router.ctx.want.get();
        for key in [
            made.config,
            made.data,
            data(),
            data_of(&KIT_VAULTS.info().program),
        ] {
            assert!(want.keys.contains(&key), "{key} not asked of the feed");
        }
        router.stop();
    }

    /// **R9: a program a venue loads, and names a build of, is followed**:
    /// its upgrade makes the venue unverified (red: only the venue's own
    /// program followed).
    #[test]
    fn an_upgrade_of_a_program_a_venue_loads_makes_it_unverified() {
        let registry = Arc::new(Registry::new([&LOADS_VENUE as &'static dyn Venue]).unwrap());
        let task = Verify::new(&settings(), &registry).unwrap();
        for program in [LOADS, LOADED] {
            task.follow.written(
                &write(data_of(&program), Some(&code_of(program, None, 5)), 5),
                Origin::Feed,
            );
        }
        task.follow.hash_waiting();
        assert_eq!(task.follow.guard().status(0), Status::Verified);
        task.follow.written(
            &write(data_of(&LOADED), Some(&code_of(LOADED, Some(9), 9)), 9),
            Origin::Feed,
        );
        task.follow.hash_waiting();
        assert!(matches!(
            task.follow.guard().status(0),
            Status::Unverified(Unverified {
                program: LOADED,
                slot: 9,
                ..
            })
        ));
    }

    /// A folder of this test's own, empty.
    fn folder(name: &str) -> PathBuf {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-state/verify")
            .join(name);
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).unwrap();
        path
    }

    /// `until` of the router, waited for 20 s at most: past a few reads of
    /// the file of accepted builds.
    fn wait_long(router: &Router, until: impl Fn(&Router) -> bool) -> bool {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !until(router) {
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        true
    }

    /// **The file of accepted builds is read again while the router
    /// runs** (`verify.accept_file`): the venue's program runs a build its
    /// module was not proved on, held out; once its hash is written into
    /// the file the venue is accepted and routed again, with no restart; a
    /// line that does not read then keeps the last list, warned of; once
    /// the file no longer lists the build the venue is held out again (red:
    /// the file read at the start alone).
    #[test]
    fn a_build_written_into_the_accept_file_is_accepted_without_a_restart() {
        let dir = folder("accept");
        let file = dir.join("accept");
        std::fs::write(&file, "# builds accepted\n").unwrap();
        let node = Arc::new(Node::default());
        let made = Made::reference();
        node.put(made.config, made.config_account(&[], false));
        node.put(made.data, made.kit_data(3));
        node.put(data(), code(Some(4), 3));
        node.at(3);
        let mut settings = on(true);
        settings.verify.accept_file = Some(file.clone());
        let router = router(modules(), settings, &node);
        let unproved = |r: &Router| {
            matches!(
                r.verified(ME),
                Status::Unverified(Unverified {
                    why: Why::Build,
                    ..
                })
            ) && r.held_out().has(ME)
        };
        assert!(wait(&router, unproved), "{:?}", router.verified(ME));
        let build = deploy::sha256(&executable(2_000, 4));
        std::fs::write(&file, format!("# builds accepted\n{}\n", hex(&build))).unwrap();
        let accepted = |r: &Router| r.verified(ME) == Status::Accepted && !r.held_out().has(ME);
        assert!(wait_long(&router, accepted), "{:?}", router.verified(ME));
        // A line that does not read: the last list kept, and warned of.
        std::fs::write(&file, format!("{}\nnot a hash\n", hex(&build))).unwrap();
        let warned = |r: &Router| {
            r.ready()
                .warnings
                .iter()
                .any(|w| w.code == Warning::AcceptUnread && w.detail.contains("line 2"))
        };
        assert!(wait_long(&router, warned), "{:?}", router.ready().warnings);
        assert_eq!(router.verified(ME), Status::Accepted);
        // The build no longer listed: held out again, and no warning.
        std::fs::write(&file, "").unwrap();
        assert!(wait_long(&router, unproved), "{:?}", router.verified(ME));
        // Its warning goes with the read that held it out, or the one after.
        assert!(
            wait_long(&router, |r| !warned(r)),
            "{:?}",
            router.ready().warnings
        );
        router.stop();
        // At the start, a file that does not read stops it, named.
        std::fs::write(&file, "0123\n").unwrap();
        let mut settings = on(true);
        settings.verify.accept_file = Some(file);
        match Verify::new(&settings, &registry()) {
            Err(StartError::Setting { key, why }) => {
                assert_eq!(key, "verify.accept_file");
                assert!(why.contains("line 1"), "{why}");
            }
            other => panic!("{:?}", other.err()),
        }
        settings.verify.accept_file = Some(dir.join("none"));
        assert!(Verify::new(&settings, &registry()).is_err());
    }

    /// **A timer only where one is given**: keys read again on a period
    /// are asked of the node again and again; keys with none (the
    /// venues' program data) once, until a repair (red: the period
    /// ignored).
    #[test]
    fn keys_are_read_again_on_a_timer_only_where_one_is_given() {
        let node = Arc::new(Node::default());
        node.at(3);
        let router = router(Vec::new(), on(false), &node);
        let asked = || node.asked.load(Ordering::Relaxed);
        // The deploy's first round.
        assert!(wait(&router, |_| asked() >= 1));
        std::thread::sleep(Duration::from_millis(100));
        let before = asked();
        reread(&router.ctx, vec![SECOND], None);
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(asked(), before + 1, "no timer: read once");
        reread(&router.ctx, vec![LOADS], Some(Duration::from_millis(100)));
        assert!(wait(&router, |_| asked() >= before + 4), "{}", asked());
        router.stop();
    }

    /// **A venue's code is read only where its header names no proved
    /// deploy.** Of two venues on a node that offers the first bytes of
    /// accounts, the one deployed at the slot its module names is verified
    /// with no read of its code; the other, the same build at another slot,
    /// is read whole and hashed (red: every program read whole; or a deploy
    /// nobody named left unread).
    #[test]
    fn the_code_of_a_deploy_a_module_names_is_not_read() {
        let node = Arc::new(Node::default());
        node.at(90);
        node.offers_heads.store(true, Ordering::Relaxed);
        node.put(data(), code(None, 1));
        node.put(data_of(&SECOND), code_of(SECOND, None, 60));
        let modules = vec![Module::new(&PROVED), Module::new(&SECOND_VENUE)];
        let router = router(modules, on(true), &node);
        let verified = |r: &Router| {
            [ME, VenueIx(1)].map(|at| r.verified(at) == Status::Verified) == [true, true]
        };
        assert!(wait(&router, verified), "{:?}", router.held());
        assert!(node.headed.lock().unwrap().contains(&data()));
        let whole = node.keys.lock().unwrap().clone();
        assert!(whole.contains(&data_of(&SECOND)), "{whole:?}");
        assert!(!whole.contains(&data()), "read whole: {whole:?}");
        router.stop();
    }

    /// A node whose venue of two programs runs the first new, and the
    /// second too where `both`.
    fn upgraded(both: bool) -> Arc<Node> {
        let node = Arc::new(Node::default());
        let made = Made::reference();
        node.put(made.config, made.config_account(&[], false));
        node.put(made.data, made.kit_data(1));
        node.put(data_of(&LOADS), code_of(LOADS, Some(4), 1));
        node.put(data_of(&LOADED), code_of(LOADED, both.then_some(5), 1));
        node.at(3);
        node
    }

    /// **A venue whose two programs are new comes back**, on one proof of
    /// both, and stays (red: each program on trial by itself, the proof of
    /// one taken back as the other's begins).
    #[test]
    fn a_venue_of_two_new_programs_comes_back_on_one_proof() {
        for both in [false, true] {
            let router = router(vec![Module::new(&LOADS_VENUE)], on(true), &upgraded(both));
            let trial = &router.ctx.tasks.trial;
            assert!(wait(&router, |_| trial.listens()), "no case");
            assert!(router.held_out().has(ME));
            trial.shown(SECOND);
            assert!(wait(&router, |r| !r.held_out().has(ME)), "both: {both}");
            for _ in 0..30 {
                std::thread::sleep(Duration::from_millis(50));
                assert!(!router.held_out().has(ME), "out again, both: {both}");
            }
            router.stop();
        }
    }

    /// **A wrong price outlives the router**: refused and stopped at once,
    /// the next start does not serve the build it had proved before (red:
    /// the file as it was before the refusal).
    #[test]
    fn a_refused_build_is_not_served_by_the_next_start() {
        use crate::tasks::trial::Price;
        let dir = folder("refused");
        let node = upgraded(true);
        let start = || {
            let mut settings = on(true);
            settings.state.dir = Some(dir.clone());
            router(vec![Module::new(&LOADS_VENUE)], settings, &node)
        };
        let shown = |router: &Router| {
            let trial = &router.ctx.tasks.trial;
            assert!(wait(router, |_| trial.listens()), "no case");
        };
        let first = start();
        shown(&first);
        first.ctx.tasks.trial.shown(SECOND);
        assert!(wait(&first, |r| !r.held_out().has(ME)));
        first.stop();

        let second = start();
        assert!(wait(&second, |r| !r.held_out().has(ME)), "kept");
        let wrong = Price::Wrong("quoted 5 and filled 4".into());
        (second.ctx.tasks.trial).told(&second.ctx, 0, 100, SECOND, None, wrong);
        assert!(second.held_out().has(ME));
        second.stop();

        let third = start();
        shown(&third);
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(50));
            assert!(third.held_out().has(ME), "served though refused");
        }
        let said = third.ready().warnings.clone();
        assert!(
            said.iter().any(|w| w.code == Warning::BuildRefused),
            "{said:?}"
        );
        third.stop();
    }

    /// **A wrong price told before the loop sees the new build** takes the
    /// proof of the one before with it (red: the build before left accepted,
    /// and with the program beside it back on a listed build the venue
    /// served on a pair nobody proved).
    #[test]
    fn a_build_replaced_is_not_left_proved() {
        use crate::tasks::trial::Price;
        let router = router(vec![Module::new(&LOADS_VENUE)], on(true), &upgraded(true));
        let trial = &router.ctx.tasks.trial;
        assert!(wait(&router, |_| trial.listens()), "no case");
        trial.shown(SECOND);
        assert!(wait(&router, |r| !r.held_out().has(ME)));
        let follow = router.ctx.tasks.verify.follow();
        let put = |program: Address, fill, slot| {
            let code = code_of(program, fill, slot);
            follow.written(&write(data_of(&program), Some(&code), slot), Origin::Feed);
            follow.hash_waiting();
            assert!(wait(&router, |_| follow.guard().unlisted(0).len() == 2
                || fill.is_none() && !follow.guard().unlisted(0).is_empty()));
        };
        put(LOADED, Some(6), 50);
        let wrong = Price::Wrong("quoted 5 and filled 4".into());
        trial.told(&router.ctx, 0, 100, SECOND, None, wrong);
        std::thread::sleep(Duration::from_millis(1_500));
        put(LOADS, None, 200);
        put_one(follow, LOADED, 5, 201);
        for _ in 0..30 {
            std::thread::sleep(Duration::from_millis(50));
            assert!(router.held_out().has(ME), "a pair nobody proved");
        }
        router.stop();
    }

    /// `program` written with build `fill`, and hashed.
    fn put_one(follow: &Follow, program: Address, fill: u8, slot: u64) {
        let code = code_of(program, Some(fill), slot);
        follow.written(&write(data_of(&program), Some(&code), slot), Origin::Feed);
        follow.hash_waiting();
    }
}
