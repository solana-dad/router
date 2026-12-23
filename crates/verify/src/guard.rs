//! **The guard**: the programs a router follows, the build each runs, and
//! whether each subject (a venue, or the deploy of the `swap` program)
//! runs builds it accepts.
//!
//! A subject names its programs and, for each, the builds it accepts by
//! their hash ([`Subject`]): a venue its module's program and every other
//! program it loads that the module names a build of
//! ([`Subject::of_venue`]). A program named by several subjects is
//! followed once, by the account its code is in ([`Program::key`]).
//!
//! **A write marks at once.** A write of a program's code, or its read,
//! makes every subject of the program unverified in the slot it was
//! written at, before anything is hashed ([`Guard::written`]); what it
//! gives back, a [`Mark`], is hashed where a caller has time for about
//! ten milliseconds a megabyte ([`Mark::hash`]), and its hash, given back
//! ([`Guard::hashed`]), lifts the mark of every subject that accepts that
//! build.
//!
//! **In order.** A write of the feed is taken at the slot held or a later
//! one: writes of one slot come in the stream's order, the last the one
//! that stays. A read is taken only at a later slot than the one held, as
//! the store takes one: a node may answer for a slot before it ran the
//! write the feed gave of it. A read that finds the deploy the guard
//! holds (the same slot of deploy in the data account's header, the same
//! length) is that build again, and marks nothing: only an upgrade writes
//! a program's code, it writes the slot of the upgrade with it, and the
//! loader takes at most one a slot. Each write taken is numbered, and a
//! hash decides only for the write it was taken of: one replaced by a
//! later write, of the same slot too, is not taken.
//!
//! **A deploy known by its slot.** For the same reason the header of a
//! data account alone tells a build: where the slot it says is the one a
//! proved build was deployed at ([`ProgramBuild::deployed_slot`]), the
//! program runs that build, and its code needs no read
//! ([`Guard::headed`]). Any other slot says nothing, and the code is read
//! and hashed.
//!
//! **What a subject accepts**: the builds it names for the program, then
//! those an operator accepts for any program ([`Status::Accepted`]), a
//! list the operator may replace while the guard runs ([`Guard::accept`]):
//! every subject is judged again on the new list, under the same lock as
//! a write. One program it does not accept makes the subject unverified;
//! the first in the subject's order is the one its status names.
//!
//! **One atomic a request.** A subject's verdict ([`Guard::verdict`]) is
//! one atomic, stored under the guard's lock once the subject's status is
//! worked out again; what its status says beside it ([`Guard::status`])
//! is read under the lock, off a request's path.

use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dad_venue::{Address, Image, Info, ProgramBuild};

use crate::image::{self, Executable, Holder, Unreadable};

/// **A program a subject follows**, and the builds of it it accepts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Followed {
    pub program: Address,
    /// How the chain keeps its code, as the module declares it.
    pub image: Image,
    /// The builds accepted, by the SHA-256 of their executable.
    pub builds: Vec<[u8; 32]>,
}

/// **What the guard holds to the builds it accepts**: a venue, or the
/// deploy of the `swap` program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Subject {
    pub programs: Vec<Followed>,
}

impl Subject {
    /// **A venue's**: its module's program, with the builds the module was
    /// proved on, and each other program its swap loads that the module
    /// names a build of. A program it loads and names no build of is one
    /// its quotes do not depend on (a memo program), and is not followed
    /// for it; its own program is, builds or none.
    pub fn of_venue(info: &Info) -> Subject {
        let builds = |program: &Address| -> Vec<[u8; 32]> {
            info.proved
                .iter()
                .filter(|b| b.program == *program)
                .map(|b| b.sha256)
                .collect()
        };
        let mut programs = vec![Followed {
            program: info.program,
            image: info.image,
            builds: builds(&info.program),
        }];
        for (program, image) in info.also_loads {
            let named = builds(program);
            if !named.is_empty() && programs.iter().all(|p| p.program != *program) {
                programs.push(Followed {
                    program: *program,
                    image: *image,
                    builds: named,
                });
            }
        }
        Subject { programs }
    }

    /// **One program** and the builds of it accepted.
    pub fn of(program: Address, image: Image, builds: Vec<[u8; 32]>) -> Subject {
        Subject {
            programs: vec![Followed {
                program,
                image,
                builds,
            }],
        }
    }
}

/// **A program the guard follows**, once whatever the subjects naming it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Program {
    pub program: Address,
    /// The account its code is in: its data account under the upgradeable
    /// loader, the program's own otherwise. An upgrade writes this one.
    pub key: Address,
    pub holder: Holder,
}

/// **What the guard knows of the build a program runs.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Running {
    /// Its code was never read nor written since the start.
    Unread,
    /// Its code was written at `slot` and is being hashed.
    Hashing { slot: u64 },
    /// The build it runs since the write at `slot`.
    Build { slot: u64, executable: Executable },
    /// What was written at `slot` does not read as a build.
    Unreadable { slot: u64, why: Unreadable },
    /// The account its code is in is not on chain at `slot`: the program
    /// was closed, or moved to another loader.
    Absent { slot: u64 },
}

impl Running {
    /// The slot of the write it was last told of; 0 before any.
    pub const fn slot(&self) -> u64 {
        match self {
            Running::Unread => 0,
            Running::Hashing { slot }
            | Running::Build { slot, .. }
            | Running::Unreadable { slot, .. }
            | Running::Absent { slot } => *slot,
        }
    }
}

/// **A subject's verdict**, one atomic.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
#[repr(u8)]
pub enum Verdict {
    /// Every program runs a build it names.
    Verified = 0,
    /// Every program runs a build it names, an operator accepts or the
    /// caller proved ([`Guard::proved`]), and one of the last two at least.
    Accepted = 1,
    /// A program runs a build no list accepts, or one not known yet.
    Unverified = 2,
}

impl Verdict {
    const fn from_u8(n: u8) -> Verdict {
        match n {
            0 => Verdict::Verified,
            1 => Verdict::Accepted,
            _ => Verdict::Unverified,
        }
    }
}

/// **Why a subject is unverified**, from the first of its programs that
/// is not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Why {
    /// Its code was not read yet.
    Unread,
    /// Its code was written and is being hashed.
    Hashing,
    /// It runs a build no list accepts.
    Build,
    /// What its account holds does not read as a build.
    Unreadable(Unreadable),
    /// The account its code is in is not on chain.
    Absent,
}

/// **A subject that is unverified**, and why: the program, the hash of
/// the build it runs where it was hashed, the slot it was written at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Unverified {
    pub program: Address,
    pub sha256: Option<[u8; 32]>,
    pub slot: u64,
    pub why: Why,
}

/// **A subject's status.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Verified,
    Accepted,
    Unverified(Unverified),
}

impl Status {
    pub const fn verdict(&self) -> Verdict {
        match self {
            Status::Verified => Verdict::Verified,
            Status::Accepted => Verdict::Accepted,
            Status::Unverified(_) => Verdict::Unverified,
        }
    }
}

/// **Where a write comes from.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Origin {
    /// The feed: taken at the slot held or a later one, in the stream's
    /// order.
    Feed,
    /// A read of the node: taken only at a later slot than the one held.
    Read,
}

/// **A write of a program's code to hash**, given back by
/// [`Guard::written`].
#[derive(Debug, Clone)]
pub struct Mark {
    program: u32,
    slot: u64,
    /// The write's number among those taken of its program.
    serial: u64,
    holder: Holder,
    data: Arc<[u8]>,
}

impl Mark {
    /// The program written.
    pub fn program(&self) -> u32 {
        self.program
    }

    /// The slot it was written at.
    pub fn slot(&self) -> u64 {
        self.slot
    }

    /// **Reads and hashes the build written**: the slow part, a few
    /// milliseconds a megabyte, done off the writer's thread.
    pub fn hash(self) -> Hashed {
        Hashed {
            program: self.program,
            slot: self.slot,
            serial: self.serial,
            read: image::read(self.holder, &self.data),
        }
    }
}

/// **The build of a write**, for [`Guard::hashed`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hashed {
    program: u32,
    slot: u64,
    serial: u64,
    read: Result<Executable, Unreadable>,
}

/// **What a write did** ([`Guard::written`]).
#[derive(Debug)]
pub enum Written {
    /// It is not the code of a program the guard follows.
    NotFollowed,
    /// It is older than what the guard holds of the program, or a read of
    /// the slot held: nothing changed.
    Older,
    /// A read of the deploy the guard holds: the same build, marked
    /// nothing.
    Same,
    /// Every subject of the program is unverified in the write's slot;
    /// the mark is what to hash, `None` where the account is not on
    /// chain and there is nothing to.
    Marked(Option<Mark>),
}

/// **The guard.** See [the module](self).
#[derive(Debug)]
pub struct Guard {
    programs: Vec<Program>,
    /// Each program's place, by its key, in the order of the keys.
    by_key: Vec<(Address, u32)>,
    /// Each subject's programs, by their place, with the builds accepted.
    subjects: Vec<Vec<(u32, Vec<[u8; 32]>)>>,
    /// The subjects that follow each program.
    of_program: Vec<Vec<u32>>,
    held: Mutex<Held>,
    /// Each subject's verdict, and [`MISSING`] beside it.
    verdicts: Vec<AtomicU8>,
}

/// The bit beside a subject's verdict that says a program of it holds no
/// build to run: not read, not on chain, or no build in its account.
const MISSING: u8 = 1 << 2;

/// **What the guard holds**, under its lock: each program's entry, the
/// builds an operator accepts, and those proved while it runs.
#[derive(Debug)]
struct Held {
    entries: Vec<Entry>,
    accept: Vec<[u8; 32]>,
    /// The builds proved while the guard runs, each for one subject.
    own: Vec<(usize, [u8; 32])>,
}

/// **What the guard holds of one program.**
#[derive(Debug, Clone, Copy)]
struct Entry {
    running: Running,
    /// The slot of the last write or read taken: what the next is held
    /// against.
    seen: u64,
    /// How many writes were taken.
    serial: u64,
    /// The deploy the last write taken holds: the slot its header says (a
    /// data account's) and its length.
    deploy: Option<(Option<u64>, usize)>,
}

/// The deploy `data` holds, as `holder` keeps it.
fn deploy_of(holder: Holder, data: &[u8]) -> (Option<u64>, usize) {
    let slot = match holder {
        Holder::ProgramData => image::deployed_slot(data),
        Holder::Program => None,
    };
    (slot, data.len())
}

impl Guard {
    /// **The guard of `subjects`**, in their order, and of the builds an
    /// operator accepts beside theirs. Every subject is unverified, its
    /// programs unread.
    pub fn new(subjects: Vec<Subject>, accept: &[[u8; 32]]) -> Guard {
        let mut programs: Vec<Program> = Vec::new();
        let mut followed = Vec::with_capacity(subjects.len());
        for subject in subjects {
            let mut own: Vec<(u32, Vec<[u8; 32]>)> = Vec::new();
            for f in subject.programs {
                let at = match programs.iter().position(|p| p.program == f.program) {
                    Some(at) => at,
                    None => {
                        let holder = Holder::of(f.image);
                        let key = match holder {
                            // No derivation is the program itself: an
                            // account that holds no data account's header,
                            // and so no build.
                            Holder::ProgramData => {
                                image::program_data(&f.program).unwrap_or(f.program)
                            }
                            Holder::Program => f.program,
                        };
                        programs.push(Program {
                            program: f.program,
                            key,
                            holder,
                        });
                        programs.len() - 1
                    }
                };
                let at = u32::try_from(at).unwrap_or(u32::MAX);
                match own.iter_mut().find(|(p, _)| *p == at) {
                    Some((_, builds)) => builds.extend(f.builds),
                    None => own.push((at, f.builds)),
                }
            }
            followed.push(own);
        }
        let mut by_key: Vec<(Address, u32)> = programs
            .iter()
            .enumerate()
            .map(|(at, p)| (p.key, u32::try_from(at).unwrap_or(u32::MAX)))
            .collect();
        by_key.sort_by(|a, b| a.0.as_ref().cmp(b.0.as_ref()));
        let mut of_program = vec![Vec::new(); programs.len()];
        for (s, own) in followed.iter().enumerate() {
            for (p, _) in own {
                if let Some(subjects) = of_program.get_mut(*p as usize) {
                    subjects.push(u32::try_from(s).unwrap_or(u32::MAX));
                }
            }
        }
        let unread = Entry {
            running: Running::Unread,
            seen: 0,
            serial: 0,
            deploy: None,
        };
        Guard {
            held: Mutex::new(Held {
                entries: vec![unread; programs.len()],
                accept: accept.to_vec(),
                own: Vec::new(),
            }),
            verdicts: followed
                .iter()
                .map(|_| AtomicU8::new(Verdict::Unverified as u8 | MISSING))
                .collect(),
            programs,
            by_key,
            subjects: followed,
            of_program,
        }
    }

    fn lock(&self) -> MutexGuard<'_, Held> {
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The programs followed, each once, in the order the subjects first
    /// name them.
    pub fn programs(&self) -> &[Program] {
        &self.programs
    }

    /// The subjects, as many as were given.
    pub fn len(&self) -> usize {
        self.subjects.len()
    }

    pub fn is_empty(&self) -> bool {
        self.subjects.is_empty()
    }

    /// The place of the program whose code is in `key`.
    pub fn followed(&self, key: &Address) -> Option<u32> {
        self.by_key
            .binary_search_by(|(k, _)| k.as_ref().cmp(key.as_ref()))
            .ok()
            .map(|at| self.by_key[at].1)
    }

    /// **The code of a followed program written**, the account `key` at
    /// `slot`, `data` its bytes (`None`: not on chain), by the feed or a
    /// read. Taken, every subject of the program is unverified at once, in
    /// that slot, and what to hash is given back. A write of the feed
    /// older than the slot held, a read not later than it, and a read of
    /// the deploy held are not taken ([the module](self)).
    pub fn written(
        &self,
        key: &Address,
        slot: u64,
        data: Option<Arc<[u8]>>,
        origin: Origin,
    ) -> Written {
        let Some(program) = self.followed(key) else {
            return Written::NotFollowed;
        };
        let holder = self.programs[program as usize].holder;
        let mut held = self.lock();
        let Some(entry) = held.entries.get_mut(program as usize) else {
            return Written::NotFollowed;
        };
        let unread = entry.running == Running::Unread;
        let older = match origin {
            Origin::Feed => slot < entry.seen,
            Origin::Read => slot <= entry.seen,
        };
        if older && !unread {
            return Written::Older;
        }
        let deploy = data.as_deref().map(|d| deploy_of(holder, d));
        if origin == Origin::Read
            && deploy.is_some()
            && deploy == entry.deploy
            && !matches!(entry.running, Running::Unread | Running::Absent { .. })
        {
            entry.seen = slot;
            return Written::Same;
        }
        entry.seen = slot;
        entry.serial += 1;
        entry.deploy = deploy;
        let mark = match data {
            Some(data) => {
                entry.running = Running::Hashing { slot };
                Some(Mark {
                    program,
                    slot,
                    serial: entry.serial,
                    holder,
                    data,
                })
            }
            None => {
                entry.running = Running::Absent { slot };
                None
            }
        };
        self.judge(&held, program);
        Written::Marked(mark)
    }

    /// **A followed program's data account read by its header alone**, `key`
    /// at `slot`, the account `len` bytes long. `Some` where that was
    /// enough, and whether the build held changed: the deploy is the one
    /// held, or the one a build of `named` was deployed by, which is then
    /// the build the program runs; or the read is no later than what the
    /// guard holds. `None`, and nothing changed, where the code is to be
    /// read whole.
    pub fn headed(
        &self,
        key: &Address,
        slot: u64,
        header: &[u8],
        len: usize,
        named: &[ProgramBuild],
    ) -> Option<bool> {
        let at = self.followed(key)?;
        let program = self.programs[at as usize];
        if program.holder != Holder::ProgramData {
            return None;
        }
        let deployed = image::deployed_slot(header)?;
        let mut held = self.lock();
        let entry = held.entries.get_mut(at as usize)?;
        if entry.running != Running::Unread && slot <= entry.seen {
            return Some(false);
        }
        let deploy = Some((Some(deployed), len));
        if deploy == entry.deploy
            && !matches!(entry.running, Running::Unread | Running::Absent { .. })
        {
            entry.seen = slot;
            return Some(false);
        }
        // No upgrade is at slot 0: a program there is of a chain's first
        // block, or a build whose slot nobody wrote down.
        let build = (named.iter()).find(|b| {
            deployed > 0 && b.program == program.program && b.deployed_slot == deployed
        })?;
        entry.seen = slot;
        entry.serial += 1;
        entry.deploy = deploy;
        entry.running = Running::Build {
            slot,
            executable: Executable {
                sha256: build.sha256,
                len: None,
                deployed_slot: Some(deployed),
                image: len,
            },
        };
        self.judge(&held, at);
        Some(true)
    }

    /// **A write's build, hashed**: taken where that write is still the
    /// last the guard took of its program, and then each subject of the
    /// program judged on it. Whether it was taken.
    pub fn hashed(&self, h: Hashed) -> bool {
        let mut held = self.lock();
        let Some(entry) = held.entries.get_mut(h.program as usize) else {
            return false;
        };
        if entry.serial != h.serial || !matches!(entry.running, Running::Hashing { .. }) {
            return false;
        }
        entry.running = match h.read {
            Ok(executable) => Running::Build {
                slot: h.slot,
                executable,
            },
            Err(why) => Running::Unreadable { slot: h.slot, why },
        };
        self.judge(&held, h.program);
        true
    }

    /// Works out again the status of each subject of `program`, and
    /// stores its verdict.
    fn judge(&self, held: &Held, program: u32) {
        for s in self.of_program.get(program as usize).into_iter().flatten() {
            self.judge_subject(held, *s as usize);
        }
    }

    /// Works out again the status of `subject`, and stores its verdict.
    fn judge_subject(&self, held: &Held, subject: usize) {
        let verdict = self.status_in(held, subject).verdict();
        let missing = self.missing_in(held, subject);
        if let Some(v) = self.verdicts.get(subject) {
            v.store(
                verdict as u8 | if missing { MISSING } else { 0 },
                Ordering::Release,
            );
        }
    }

    /// **Replaces the builds an operator accepts** with `accept`, and
    /// judges every subject again on them, under the lock a write takes:
    /// a build accepted now is accepted in the verdict a request loads
    /// next, and one no longer listed is unverified there. Whether the
    /// list changed.
    pub fn accept(&self, accept: &[[u8; 32]]) -> bool {
        let mut held = self.lock();
        if held.accept == accept {
            return false;
        }
        held.accept = accept.to_vec();
        for subject in 0..self.subjects.len() {
            self.judge_subject(&held, subject);
        }
        true
    }

    /// **Accepts `builds` for subject `subject` alone**, proved together by
    /// the caller while the guard runs ([`Status::Accepted`]), or takes that
    /// back where `proved` is not: the subject judged again under the lock
    /// a write takes. A program several subjects follow stays unverified
    /// for the others: what proved it was the one's own trades. Whether it
    /// changed.
    pub fn proved(&self, subject: usize, builds: &[[u8; 32]], proved: bool) -> bool {
        let mut held = self.lock();
        let mut changed = false;
        for build in builds {
            let at = held.own.iter().position(|own| *own == (subject, *build));
            match (at, proved) {
                (None, true) => held.own.push((subject, *build)),
                (Some(at), false) => drop(held.own.swap_remove(at)),
                _ => continue,
            }
            changed = true;
        }
        if changed {
            self.judge_subject(&held, subject);
        }
        changed
    }

    /// **The builds subject `subject` runs that no list names**, proved
    /// ([`Guard::proved`]) or not: each one's program, the build and the
    /// slot it was written at. None while a program of it has no build
    /// known: what it runs is not known whole.
    pub fn unlisted(&self, subject: usize) -> Vec<(Address, [u8; 32], u64)> {
        let held = self.lock();
        let mut unlisted = Vec::new();
        for (p, builds) in self.subjects.get(subject).into_iter().flatten() {
            let Running::Build { slot, executable } = held.entries[*p as usize].running else {
                return Vec::new();
            };
            let build = executable.sha256;
            if !builds.contains(&build) && !held.accept.contains(&build) {
                unlisted.push((self.programs[*p as usize].program, build, slot));
            }
        }
        unlisted
    }

    /// The builds an operator accepts now.
    pub fn accepted(&self) -> Vec<[u8; 32]> {
        self.lock().accept.clone()
    }

    /// **The length of the account each program's code is in**, as the
    /// last write the guard took of it holds it, for each program that
    /// runs a build or is being hashed: what a transaction loads for the
    /// program's code, which a caller counts at no less than the image
    /// its module declares. A program not read, not on chain or holding
    /// no build has none.
    pub fn lengths(&self) -> Vec<(Address, usize)> {
        let held = self.lock();
        self.programs
            .iter()
            .zip(&held.entries)
            .filter(|(_, e)| matches!(e.running, Running::Build { .. } | Running::Hashing { .. }))
            .filter_map(|(p, e)| e.deploy.map(|(_, len)| (p.program, len)))
            .collect()
    }

    /// Whether a program of `subject` holds no build to run.
    fn missing_in(&self, held: &Held, subject: usize) -> bool {
        self.subjects
            .get(subject)
            .into_iter()
            .flatten()
            .any(|(p, _)| {
                matches!(
                    held.entries[*p as usize].running,
                    Running::Unread | Running::Absent { .. } | Running::Unreadable { .. }
                )
            })
    }

    fn status_in(&self, held: &Held, subject: usize) -> Status {
        let Some(own) = self.subjects.get(subject) else {
            return Status::Verified;
        };
        let mut accepted = false;
        for (p, builds) in own {
            let program = self.programs[*p as usize].program;
            let unverified = |sha256, slot, why| {
                Status::Unverified(Unverified {
                    program,
                    sha256,
                    slot,
                    why,
                })
            };
            match held.entries[*p as usize].running {
                Running::Build { executable, .. } if builds.contains(&executable.sha256) => {}
                Running::Build { executable, .. }
                    if held.accept.contains(&executable.sha256)
                        || held.own.contains(&(subject, executable.sha256)) =>
                {
                    accepted = true;
                }
                Running::Build { slot, executable } => {
                    return unverified(Some(executable.sha256), slot, Why::Build)
                }
                Running::Unread => return unverified(None, 0, Why::Unread),
                Running::Hashing { slot } => return unverified(None, slot, Why::Hashing),
                Running::Unreadable { slot, why } => {
                    return unverified(None, slot, Why::Unreadable(why))
                }
                Running::Absent { slot } => return unverified(None, slot, Why::Absent),
            }
        }
        if accepted {
            Status::Accepted
        } else {
            Status::Verified
        }
    }

    /// **The verdict of subject `subject`**: one atomic load. Unverified
    /// for a subject the guard does not have.
    pub fn verdict(&self, subject: usize) -> Verdict {
        self.verdicts.get(subject).map_or(Verdict::Unverified, |v| {
            Verdict::from_u8(v.load(Ordering::Acquire) & !MISSING)
        })
    }

    /// **The verdict of subject `subject`, and whether a program of it
    /// holds no build to run**, in one atomic load.
    pub fn judged(&self, subject: usize) -> (Verdict, bool) {
        self.verdicts
            .get(subject)
            .map_or((Verdict::Unverified, true), |v| {
                let n = v.load(Ordering::Acquire);
                (Verdict::from_u8(n & !MISSING), n & MISSING != 0)
            })
    }

    /// **Whether a program of subject `subject` holds no build to run**
    /// (its code not read yet, not on chain, or no build in its account):
    /// the same one atomic load. True for a subject the guard does not
    /// have.
    pub fn missing(&self, subject: usize) -> bool {
        self.verdicts
            .get(subject)
            .is_none_or(|v| v.load(Ordering::Acquire) & MISSING != 0)
    }

    /// **How many programs were never read nor written** since the start.
    pub fn unread(&self) -> usize {
        self.lock()
            .entries
            .iter()
            .filter(|e| e.running == Running::Unread)
            .count()
    }

    /// **The status of subject `subject`**, and why where it is
    /// unverified: read under the guard's lock.
    pub fn status(&self, subject: usize) -> Status {
        let held = self.lock();
        self.status_in(&held, subject)
    }

    /// **The build each program of subject `subject` runs**, in its order.
    pub fn running(&self, subject: usize) -> Vec<(Address, Running)> {
        let held = self.lock();
        self.subjects
            .get(subject)
            .into_iter()
            .flatten()
            .map(|(p, _)| {
                (
                    self.programs[*p as usize].program,
                    held.entries[*p as usize].running,
                )
            })
            .collect()
    }

    /// The builds subject `subject` names for `program`.
    pub fn builds(&self, subject: usize, program: &Address) -> &[[u8; 32]] {
        self.subjects
            .get(subject)
            .into_iter()
            .flatten()
            .find(|(p, _)| self.programs[*p as usize].program == *program)
            .map_or(&[], |(_, builds)| builds.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use dad_testkit::deploy::{executable as made_up, program_data as data_account};

    use crate::image::{sha256, PROGRAM_DATA_HEADER};

    fn key(n: u8) -> Address {
        Address::new_from_array([n; 32])
    }

    /// A program's code: build `fill`, deployed at `slot`, in a data
    /// account.
    fn code(fill: u8, slot: u64) -> Arc<[u8]> {
        data_account(&made_up(512, fill), slot, 64).into()
    }

    /// What the account `at` holds of build `fill`, deployed at `slot`:
    /// a data account, or the executable alone in a program's own.
    fn code_at(g: &Guard, at: &Address, fill: u8, slot: u64) -> Arc<[u8]> {
        let holder = g.programs().iter().find(|p| p.key == *at).map(|p| p.holder);
        match holder {
            Some(Holder::Program) => made_up(512, fill).into(),
            _ => code(fill, slot),
        }
    }

    fn build(fill: u8) -> [u8; 32] {
        sha256(&made_up(512, fill))
    }

    /// Two subjects sharing the program 2: the first runs on 1 and 2, the
    /// second on 2 and 3, under the upgradeable loader; 2 is accepted on
    /// build 20 by the first and 21 by the second.
    fn guard(accept: &[[u8; 32]]) -> Guard {
        let image = Image::Upgradeable(1_000);
        Guard::new(
            vec![
                Subject {
                    programs: vec![
                        Followed {
                            program: key(1),
                            image,
                            builds: vec![build(10)],
                        },
                        Followed {
                            program: key(2),
                            image,
                            builds: vec![build(20)],
                        },
                    ],
                },
                Subject {
                    programs: vec![
                        Followed {
                            program: key(2),
                            image,
                            builds: vec![build(21)],
                        },
                        Followed {
                            program: key(3),
                            image: Image::Account(600),
                            builds: vec![build(30)],
                        },
                    ],
                },
            ],
            accept,
        )
    }

    fn data_of(program: u8) -> Address {
        image::program_data(&key(program)).unwrap()
    }

    /// Writes `fill` at `slot` into `program`'s code and hashes it.
    fn deploy(g: &Guard, at: Address, fill: u8, slot: u64) {
        match g.written(&at, slot, Some(code_at(g, &at, fill, slot)), Origin::Feed) {
            Written::Marked(Some(mark)) => assert!(g.hashed(mark.hash())),
            other => panic!("{other:?}"),
        }
    }

    /// A program shared by two subjects is followed once; an upgradeable
    /// program by its data account, another by its own.
    #[test]
    fn each_program_is_followed_once_by_the_account_its_code_is_in() {
        let g = guard(&[]);
        let keys: Vec<Address> = g.programs().iter().map(|p| p.key).collect();
        assert_eq!(keys, [data_of(1), data_of(2), key(3)]);
        assert_eq!(g.followed(&data_of(2)), Some(1));
        // The program's own account is not where an upgrade writes.
        assert_eq!(g.followed(&key(1)), None);
        assert_eq!(g.builds(1, &key(2)), &[build(21)]);
    }

    /// **The mark does not wait for the hash**: a write
    /// makes every subject of the program unverified in its slot, before
    /// anything is hashed; the hash of a build each accepts lifts it, each
    /// subject on its own list.
    #[test]
    fn a_write_marks_every_subject_of_the_program_at_once_and_a_proved_hash_lifts_it() {
        let g = guard(&[]);
        assert_eq!([g.verdict(0), g.verdict(1)], [Verdict::Unverified; 2]);
        assert!(matches!(
            g.status(0),
            Status::Unverified(Unverified {
                why: Why::Unread,
                slot: 0,
                ..
            })
        ));
        deploy(&g, data_of(1), 10, 5);
        deploy(&g, data_of(2), 20, 5);
        deploy(&g, key(3), 30, 5);
        assert_eq!(g.verdict(0), Verdict::Verified);
        // The second accepts build 21 of program 2, not 20.
        assert_eq!(
            g.status(1),
            Status::Unverified(Unverified {
                program: key(2),
                sha256: Some(build(20)),
                slot: 5,
                why: Why::Build,
            })
        );
        deploy(&g, data_of(2), 21, 9);
        assert_eq!(g.verdict(1), Verdict::Verified);
        assert_eq!(g.verdict(0), Verdict::Unverified);
        // A write of program 1 at slot 12: the first is unverified in that
        // slot before its hash, the second does not follow it.
        let Written::Marked(Some(mark)) =
            g.written(&data_of(1), 12, Some(code(10, 12)), Origin::Feed)
        else {
            panic!("marked");
        };
        assert_eq!(
            g.status(0),
            Status::Unverified(Unverified {
                program: key(1),
                sha256: None,
                slot: 12,
                why: Why::Hashing,
            })
        );
        assert_eq!(g.verdict(1), Verdict::Verified);
        assert!(g.hashed(mark.hash()));
        assert!(matches!(g.status(0), Status::Unverified(u) if u.program == key(2)));
    }

    /// **A newer write is kept**: one of an older slot changes nothing, and
    /// the hash of a write a later one replaced is not taken.
    #[test]
    fn an_older_write_and_the_hash_of_a_replaced_write_change_nothing() {
        let g = guard(&[]);
        deploy(&g, key(3), 30, 50);
        deploy(&g, data_of(2), 21, 50);
        assert_eq!(g.verdict(1), Verdict::Verified);
        assert!(matches!(
            g.written(
                &key(3),
                49,
                Some(code_at(&g, &key(3), 31, 49)),
                Origin::Feed
            ),
            Written::Older
        ));
        assert_eq!(g.verdict(1), Verdict::Verified);
        let Written::Marked(Some(first)) = g.written(
            &key(3),
            60,
            Some(code_at(&g, &key(3), 31, 60)),
            Origin::Feed,
        ) else {
            panic!("marked");
        };
        let Written::Marked(Some(second)) = g.written(
            &key(3),
            61,
            Some(code_at(&g, &key(3), 30, 61)),
            Origin::Feed,
        ) else {
            panic!("marked");
        };
        assert!(!g.hashed(first.hash()));
        assert!(matches!(
            g.status(1),
            Status::Unverified(Unverified {
                why: Why::Hashing,
                slot: 61,
                ..
            })
        ));
        assert!(g.hashed(second.clone().hash()));
        assert_eq!(g.verdict(1), Verdict::Verified);
        // Once taken, a hash given again is not.
        assert!(!g.hashed(second.hash()));
    }

    /// An operator's build is accepted for any program, and said so; an
    /// account gone, or one that holds no build, is unverified, and says
    /// why.
    #[test]
    fn an_operators_build_is_accepted_and_an_account_gone_or_unreadable_is_not() {
        let g = guard(&[build(99)]);
        deploy(&g, data_of(1), 10, 5);
        deploy(&g, data_of(2), 99, 5);
        assert_eq!(g.status(0), Status::Accepted);
        assert!(matches!(
            g.written(&data_of(1), 6, None, Origin::Feed),
            Written::Marked(None)
        ));
        assert_eq!(
            g.status(0),
            Status::Unverified(Unverified {
                program: key(1),
                sha256: None,
                slot: 6,
                why: Why::Absent,
            })
        );
        let header: Arc<[u8]> = code(10, 7)[..PROGRAM_DATA_HEADER].into();
        let Written::Marked(Some(mark)) = g.written(&data_of(1), 7, Some(header), Origin::Feed)
        else {
            panic!("marked");
        };
        assert!(g.hashed(mark.hash()));
        assert!(matches!(
            g.status(0),
            Status::Unverified(Unverified {
                why: Why::Unreadable(Unreadable::NotElf),
                ..
            })
        ));
        assert!(matches!(
            g.written(&key(9), 8, None, Origin::Feed),
            Written::NotFollowed
        ));
        assert_eq!(g.verdict(7), Verdict::Unverified);
    }

    /// **The operator's list replaced while the guard runs**: a build no
    /// list accepted is accepted once the list names it, in the verdict a
    /// request loads, every subject of it judged again; the same list
    /// again changes nothing; a list that no longer names it leaves the
    /// subject unverified, naming the build (red: the list replaced and
    /// the verdicts left as they were).
    #[test]
    fn an_operators_list_replaced_judges_every_subject_again() {
        let g = guard(&[]);
        deploy(&g, data_of(1), 10, 5);
        deploy(&g, data_of(2), 99, 5);
        deploy(&g, key(3), 30, 5);
        assert_eq!([g.verdict(0), g.verdict(1)], [Verdict::Unverified; 2]);
        assert!(g.accept(&[build(99)]));
        assert_eq!(g.accepted(), [build(99)]);
        assert_eq!([g.verdict(0), g.verdict(1)], [Verdict::Accepted; 2]);
        assert_eq!(g.status(1), Status::Accepted);
        assert!(!g.accept(&[build(99)]));
        assert!(g.accept(&[build(98)]));
        assert_eq!(g.verdict(0), Verdict::Unverified);
        assert_eq!(
            g.status(0),
            Status::Unverified(Unverified {
                program: key(2),
                sha256: Some(build(99)),
                slot: 5,
                why: Why::Build,
            })
        );
    }

    /// **A build proved while the guard runs is the one subject's**: the
    /// other that follows the program stays unverified, and it is gone
    /// once taken back, once the program is written again, and once a list
    /// names it.
    #[test]
    fn a_build_proved_is_accepted_for_its_subject_alone() {
        let g = guard(&[]);
        deploy(&g, data_of(1), 10, 5);
        assert!(g.unlisted(0).is_empty(), "a program of it is not read");
        deploy(&g, data_of(2), 99, 5);
        deploy(&g, key(3), 30, 5);
        let runs = |b, slot| vec![(key(2), build(b), slot)];
        assert_eq!(g.unlisted(0), runs(99, 5));
        assert!(g.proved(0, &[build(99)], true) && !g.proved(0, &[build(99)], true));
        assert_eq!(
            [g.verdict(0), g.verdict(1)],
            [Verdict::Accepted, Verdict::Unverified]
        );
        assert_eq!(g.unlisted(0), runs(99, 5));

        deploy(&g, data_of(2), 98, 6);
        assert_eq!(g.verdict(0), Verdict::Unverified);
        deploy(&g, data_of(2), 99, 7);
        assert_eq!(g.verdict(0), Verdict::Accepted);

        assert!(g.accept(&[build(99)]));
        assert!(g.unlisted(0).is_empty(), "a list names it");
        assert_eq!(g.verdict(0), Verdict::Accepted);
        assert!(g.accept(&[]));
        assert!(g.proved(0, &[build(99)], false) && !g.proved(0, &[build(99)], false));
        assert_eq!(g.verdict(0), Verdict::Unverified);

        // Two of its programs new: accepted with both proved, not with one.
        deploy(&g, data_of(1), 97, 8);
        assert_eq!(g.unlisted(0).len(), 2);
        g.proved(0, &[build(99)], true);
        assert_eq!(g.verdict(0), Verdict::Unverified);
        g.proved(0, &[build(97), build(99)], true);
        assert_eq!(g.verdict(0), Verdict::Accepted);
    }

    /// **The length of each program's account is the last write's**, for a
    /// program that runs a build or is being hashed: a longer account
    /// written is the new length at once, before its hash; a program not
    /// read, not on chain or holding no build has none (red: the length of
    /// the first read kept).
    #[test]
    fn the_length_of_each_programs_account_is_the_last_writes() {
        let g = guard(&[]);
        assert_eq!(g.lengths(), []);
        deploy(&g, data_of(1), 10, 5);
        deploy(&g, key(3), 30, 5);
        // A data account of 512 bytes of code, its header and 64 of room;
        // the older loader's account, the code alone.
        assert_eq!(g.lengths(), [(key(1), 45 + 512 + 64), (key(3), 512)]);
        let longer: Arc<[u8]> = data_account(&made_up(512, 10), 9, 4_096).into();
        let Written::Marked(Some(mark)) = g.written(&data_of(1), 9, Some(longer), Origin::Feed)
        else {
            panic!("marked");
        };
        assert_eq!(
            g.lengths()[0],
            (key(1), 45 + 512 + 4_096),
            "before the hash"
        );
        assert!(g.hashed(mark.hash()));
        assert_eq!(g.lengths()[0], (key(1), 45 + 512 + 4_096));
        g.written(&data_of(1), 10, None, Origin::Feed);
        assert_eq!(g.lengths(), [(key(3), 512)]);
    }

    /// A subject of no build is never verified; a guard of no subject
    /// follows nothing.
    #[test]
    fn a_program_with_no_build_named_is_never_verified() {
        let g = Guard::new(
            vec![Subject::of(key(4), Image::Account(600), Vec::new())],
            &[],
        );
        deploy(&g, key(4), 40, 3);
        assert!(matches!(
            g.status(0),
            Status::Unverified(Unverified {
                why: Why::Build,
                ..
            })
        ));
        let none = Guard::new(Vec::new(), &[]);
        assert!(none.is_empty() && none.programs().is_empty());
    }

    /// **A read is taken only at a later slot** (M1's half): the feed
    /// writes build 30 at slot 40; a read of slot 40 saying build 31 is
    /// not taken; one of slot 41 is. A read of the deploy held, at a later
    /// slot, marks nothing and hashes nothing (red: a read of the slot
    /// held taken).
    #[test]
    fn a_read_is_taken_only_at_a_later_slot_and_a_read_of_the_deploy_held_marks_nothing() {
        let g = guard(&[]);
        deploy(&g, data_of(2), 21, 40);
        deploy(&g, key(3), 30, 40);
        assert_eq!(g.verdict(1), Verdict::Verified);
        // A read of slot 40 saying another build, deployed at 40.
        assert!(matches!(
            g.written(&data_of(2), 40, Some(code(22, 40)), Origin::Read),
            Written::Older
        ));
        assert_eq!(g.verdict(1), Verdict::Verified);
        // The program data read again later: the deploy of slot 40.
        assert!(matches!(
            g.written(&data_of(2), 70, Some(code(21, 40)), Origin::Read),
            Written::Same
        ));
        assert_eq!(g.verdict(1), Verdict::Verified);
        // A write of the feed older than that read is not taken either.
        assert!(matches!(
            g.written(&data_of(2), 69, Some(code(22, 69)), Origin::Feed),
            Written::Older
        ));
        // A read of a later slot with another deploy is taken.
        let Written::Marked(Some(mark)) =
            g.written(&data_of(2), 71, Some(code(22, 71)), Origin::Read)
        else {
            panic!("taken");
        };
        assert_eq!(g.verdict(1), Verdict::Unverified);
        assert!(g.hashed(mark.hash()));
        assert!(
            matches!(g.status(1), Status::Unverified(u) if u.why == Why::Build && u.slot == 71)
        );
    }

    /// **Two writes of one slot end on the last** (M1's other half): build
    /// 10 (proved) and then build 11 (not) written at slot 50, the chain
    /// runs 11; whichever hash comes back first, only the last write's is
    /// taken (red: a hash of the slot held taken whatever its write).
    #[test]
    fn two_writes_of_one_slot_end_on_the_last_whichever_hash_comes_first() {
        for first_back in [true, false] {
            let g = guard(&[]);
            let mark = |fill| match g.written(&data_of(1), 50, Some(code(fill, 50)), Origin::Feed) {
                Written::Marked(Some(m)) => m,
                other => panic!("{other:?}"),
            };
            let (proved, other) = (mark(10), mark(11));
            let (took_proved, took_other) = if first_back {
                (g.hashed(proved.hash()), g.hashed(other.hash()))
            } else {
                let o = g.hashed(other.hash());
                (g.hashed(proved.hash()), o)
            };
            assert_eq!((took_proved, took_other), (false, true));
            assert!(
                matches!(g.status(0), Status::Unverified(u) if u.sha256 == Some(build(11))),
                "{:?}",
                g.status(0)
            );
        }
    }

    /// **A program with no build to run is missing**, beside its verdict,
    /// in the same atomic: unread, not on chain, or holding no build;
    /// one being hashed, or running a build no list accepts, is not.
    #[test]
    fn a_program_with_no_build_to_run_is_said_missing() {
        let g = guard(&[]);
        assert!(g.missing(0) && g.missing(1));
        assert_eq!(g.unread(), 3);
        deploy(&g, data_of(1), 10, 5);
        assert!(g.missing(0), "program 2 not read");
        let Written::Marked(Some(mark)) =
            g.written(&data_of(2), 5, Some(code(29, 5)), Origin::Feed)
        else {
            panic!("marked");
        };
        assert!(!g.missing(0) && g.verdict(0) == Verdict::Unverified);
        assert!(g.hashed(mark.hash()));
        assert!(!g.missing(0) && g.verdict(0) == Verdict::Unverified);
        assert_eq!(g.unread(), 1);
        g.written(&data_of(2), 6, None, Origin::Feed);
        assert!(g.missing(0));
        let header: Arc<[u8]> = code(20, 7)[..PROGRAM_DATA_HEADER].into();
        let Written::Marked(Some(mark)) = g.written(&data_of(2), 7, Some(header), Origin::Feed)
        else {
            panic!("marked");
        };
        assert!(!g.missing(0), "being hashed");
        g.hashed(mark.hash());
        assert!(g.missing(0), "no build in its account");
        assert!(g.missing(9));
    }

    /// **A venue follows its program and each program it loads that its
    /// module names a build of**: a vault program it names builds of is
    /// followed, with them; a program it loads and names none of is not
    /// (red: the programs it loads left out).
    #[test]
    fn a_venue_follows_each_program_it_loads_that_its_module_names_a_build_of() {
        use dad_testkit::KIT_VAULTS;
        use dad_venue::{Info, ProgramBuild, Venue};
        let builds: &'static [ProgramBuild] = Box::leak(Box::new([
            ProgramBuild {
                program: key(1),
                sha256: build(10),
                deployed_slot: 5,
            },
            ProgramBuild {
                program: key(2),
                sha256: build(20),
                deployed_slot: 6,
            },
        ]));
        let loads: &'static [(Address, Image)] = Box::leak(Box::new([
            (key(2), Image::Upgradeable(2_000)),
            (key(8), Image::Account(700)),
        ]));
        let info: &'static Info = Box::leak(Box::new(Info {
            program: key(1),
            image: Image::Upgradeable(1_000),
            also_loads: loads,
            proved: builds,
            ..*KIT_VAULTS.info()
        }));
        let subject = Subject::of_venue(info);
        assert_eq!(
            subject.programs,
            [
                Followed {
                    program: key(1),
                    image: Image::Upgradeable(1_000),
                    builds: vec![build(10)],
                },
                Followed {
                    program: key(2),
                    image: Image::Upgradeable(2_000),
                    builds: vec![build(20)],
                },
            ]
        );
        let g = Guard::new(vec![subject], &[]);
        deploy(&g, data_of(1), 10, 5);
        deploy(&g, data_of(2), 20, 6);
        assert_eq!(g.verdict(0), Verdict::Verified);
        // An upgrade of the program it loads makes it unverified.
        deploy(&g, data_of(2), 21, 9);
        assert!(matches!(g.status(0), Status::Unverified(u) if u.program == key(2)));
    }

    /// **A header is enough where a named build was deployed at the slot it
    /// says**, and where it is the deploy held. Any other slot, another
    /// program's build and slot 0 are not (red: a slot nobody named taken
    /// for a build). An upgrade the feed wrote since stays, whatever an
    /// earlier read's header says.
    #[test]
    fn a_header_tells_a_build_by_the_slot_it_was_deployed_at() {
        let g = guard(&[]);
        let at = g.programs()[0].key;
        let named = |program: u8, deployed_slot: u64| ProgramBuild {
            program: key(program),
            sha256: build(10),
            deployed_slot,
        };
        let len = code(10, 70).len();
        let headed = |slot: u64, deployed: u64, build: ProgramBuild| {
            let header = &code(10, deployed)[..PROGRAM_DATA_HEADER];
            g.headed(&at, slot, header, len, &[build])
        };
        for (deployed, build) in [(71, named(1, 70)), (70, named(2, 70)), (0, named(1, 0))] {
            assert_eq!(headed(100, deployed, build), None);
        }
        assert_eq!(g.headed(&key(9), 100, &code(10, 70), len, &[]), None);
        assert_eq!(g.headed(&at, 100, b"short", len, &[named(1, 70)]), None);
        assert_eq!(g.running(0)[0].1, Running::Unread);
        let runs = |fill: u8| match g.running(0)[0].1 {
            Running::Build { executable, .. } => executable.sha256 == build(fill),
            _ => false,
        };
        assert_eq!(headed(100, 70, named(1, 70)), Some(true));
        assert!(runs(10));
        assert_eq!(headed(101, 70, named(1, 70)), Some(false));
        // An upgrade, by the feed: hashed, and an earlier read says nothing.
        let Written::Marked(Some(mark)) = g.written(&at, 102, Some(code(11, 102)), Origin::Feed)
        else {
            panic!("marked");
        };
        assert!(g.hashed(mark.hash()));
        assert_eq!(headed(101, 70, named(1, 70)), Some(false));
        assert!(runs(11));
        // The deploy held, which nobody named: not read again.
        assert_eq!(headed(103, 102, named(1, 70)), Some(false));
        assert!(runs(11));
    }
}
