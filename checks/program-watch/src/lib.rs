//! Tells a maintainer when a venue upgrades its program to a build no module
//! was proved on.
//!
//! A router guards itself against upgraded programs at run time
//! (`dad_verify`); this watch tells the repository. A scheduled runner calls
//! it: it reads, on a node, the build each program runs, and where one runs a
//! build the module's list does not name, it writes the text of an issue
//! ([`Report::issue`]) for the runner to open. `docs/upgrade.md` says what to
//! do next.
//!
//! # Guarantees
//!
//! - Its list is the modules' own ([`dad_verify::Subject::of_venue`] and
//!   `Info::proved`), plus the `swap` program's deploy. Nothing is kept by
//!   hand, so a new module is watched with no change here.
//! - It reads the head of each program's data account first (the slot of its
//!   deploy), all in one call. A program deployed at the slot of a known build
//!   runs that build, since only an upgrade writes the code and the slot
//!   together. Anything else is read whole and hashed, as is a program of an
//!   older loader.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod rpc;

use dad_venue::{Address, ProgramBuild, Venue};
use dad_verify::image::{self, Executable, Holder, Unreadable};
use dad_verify::Subject;

/// **What the watch reads a node through.**
pub trait Chain {
    /// The first `len` bytes of each account of `keys`, in their order:
    /// `None` for one the chain does not have.
    fn heads(&self, keys: &[Address], len: usize) -> Result<Vec<Option<Vec<u8>>>, String>;

    /// The whole of account `key`, `None` where the chain does not have it.
    fn whole(&self, key: &Address) -> Result<Option<Vec<u8>>, String>;
}

/// **A program watched**: where its code is, and who follows it with
/// which builds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Watched {
    pub program: Address,
    /// The account its code is in.
    pub key: Address,
    pub holder: Holder,
    /// Each module that follows it, by its identifier (`swap` for the
    /// deploy of the `swap` program), and the builds of it it names.
    pub by: Vec<(&'static str, Vec<ProgramBuild>)>,
}

/// **The programs of `venues`**, each once, in the order the modules
/// first name them, then the deploy of the `swap` program `swap` names,
/// with the builds it names.
pub fn watched(
    venues: &[&'static dyn Venue],
    swap: Option<(Address, &[ProgramBuild])>,
) -> Vec<Watched> {
    let mut out: Vec<Watched> = Vec::new();
    let mut add =
        |name: &'static str, program: Address, holder: Holder, builds: Vec<ProgramBuild>| match out
            .iter_mut()
            .find(|w| w.program == program)
        {
            Some(w) => w.by.push((name, builds)),
            None => {
                let key = match holder {
                    Holder::ProgramData => image::program_data(&program).unwrap_or(program),
                    Holder::Program => program,
                };
                out.push(Watched {
                    program,
                    key,
                    holder,
                    by: vec![(name, builds)],
                });
            }
        };
    for venue in venues {
        let info = venue.info();
        for followed in Subject::of_venue(info).programs {
            let builds = info
                .proved
                .iter()
                .filter(|b| b.program == followed.program)
                .copied()
                .collect();
            add(
                info.name,
                followed.program,
                Holder::of(followed.image),
                builds,
            );
        }
    }
    if let Some((program, builds)) = swap {
        add("swap", program, Holder::ProgramData, builds.to_vec());
    }
    out
}

/// **The programs the repository watches**: the public modules', the
/// reference deploy of the `swap` program with the repository's builds,
/// and the token programs a router holds to their builds
/// ([`dad_verify::TOKEN_BUILDS`]), each followed for `token`.
pub fn public() -> Vec<Watched> {
    let modules = dad_modules::public();
    let venues: Vec<&'static dyn Venue> = modules.iter().map(|m| m.venue()).collect();
    let swap = dad_verify::SWAP_BUILDS.first().map(|b| b.program);
    let mut out = watched(&venues, swap.map(|p| (p, dad_verify::SWAP_BUILDS)));
    for build in dad_verify::TOKEN_BUILDS {
        match out.iter_mut().find(|w| w.program == build.program) {
            Some(w) => w.by.push(("token", vec![*build])),
            None => out.push(Watched {
                program: build.program,
                key: image::program_data(&build.program).unwrap_or(build.program),
                holder: Holder::ProgramData,
                by: vec![("token", vec![*build])],
            }),
        }
    }
    out
}

/// **What runs**, as the watch read it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seen {
    /// Deployed at the slot of a build every module following it names:
    /// that build, not read again.
    AtProvedSlot { slot: u64 },
    /// Read whole and hashed.
    Build(Executable),
    /// What its account holds is no build.
    Unreadable(Unreadable),
    /// The account its code is in is not on chain.
    Absent,
}

/// **A program as the watch found it**, and which of the modules that
/// follow it name what runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub watched: Watched,
    pub seen: Seen,
    /// The modules following it whose list does not name what runs.
    pub unproved: Vec<&'static str>,
}

/// **One pass of the watch.**
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub found: Vec<Found>,
}

/// Whether `builds`, a module's, name `seen`.
fn names(builds: &[ProgramBuild], seen: &Seen) -> bool {
    match seen {
        Seen::AtProvedSlot { slot } => builds.iter().any(|b| b.deployed_slot == *slot),
        Seen::Build(executable) => builds.iter().any(|b| b.sha256 == executable.sha256),
        Seen::Unreadable(_) | Seen::Absent => false,
    }
}

/// **Reads what each of `watched` runs** through `chain`: the heads in one
/// call, then whole each program not deployed at a slot all its modules
/// name.
pub fn watch(watched: &[Watched], chain: &dyn Chain) -> Result<Report, String> {
    let keys: Vec<Address> = watched.iter().map(|w| w.key).collect();
    let heads = chain.heads(&keys, image::PROGRAM_DATA_HEADER)?;
    if heads.len() != keys.len() {
        return Err(format!(
            "{} heads answered for {} accounts",
            heads.len(),
            keys.len()
        ));
    }
    let mut found = Vec::with_capacity(watched.len());
    for (w, head) in watched.iter().zip(heads) {
        let at_proved = match (&head, w.holder) {
            (Some(head), Holder::ProgramData) => image::deployed_slot(head).filter(|slot| {
                w.by.iter()
                    .all(|(_, builds)| names(builds, &Seen::AtProvedSlot { slot: *slot }))
            }),
            _ => None,
        };
        let seen = match (head, at_proved) {
            (None, _) => Seen::Absent,
            (Some(_), Some(slot)) => Seen::AtProvedSlot { slot },
            (Some(_), None) => match chain.whole(&w.key)? {
                None => Seen::Absent,
                Some(data) => match image::read(w.holder, &data) {
                    Ok(executable) => Seen::Build(executable),
                    Err(why) => Seen::Unreadable(why),
                },
            },
        };
        let unproved =
            w.by.iter()
                .filter(|(_, builds)| !names(builds, &seen))
                .map(|(name, _)| *name)
                .collect();
        found.push(Found {
            watched: w.clone(),
            seen,
            unproved,
        });
    }
    Ok(Report { found })
}

/// **An issue to open**: its title and its body, in Markdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Issue {
    pub title: String,
    pub body: String,
}

fn hex(hash: &[u8; 32]) -> String {
    hash.iter().map(|b| format!("{b:02x}")).collect()
}

impl Report {
    /// The programs that run what a module following them does not name.
    pub fn unproved(&self) -> impl Iterator<Item = &Found> {
        self.found.iter().filter(|f| !f.unproved.is_empty())
    }

    /// **The issue to open**, where a program runs what a module following
    /// it was not proved on; `None` where every one runs a build its
    /// modules name.
    pub fn issue(&self) -> Option<Issue> {
        let unproved: Vec<&Found> = self.unproved().collect();
        let title = match unproved.as_slice() {
            [] => return None,
            [one] => format!(
                "Program upgrade: {} runs a build {} was not proved on",
                one.watched.program,
                one.unproved.join(", ")
            ),
            many => format!(
                "Program upgrade: {} programs run builds their modules were not proved on",
                many.len()
            ),
        };
        let mut body = String::from(
            "The program watch read the build each program of the repository's modules runs, \
             from the modules' own lists of the builds they were proved on. These run a build \
             a module following them does not name:\n\n\
             | Program | Not proved for | Running | Deployed at slot | Executable |\n\
             |---|---|---|---|---|\n",
        );
        for f in &unproved {
            let (running, slot, len) = match f.seen {
                Seen::Build(e) => (
                    format!("`{}`", hex(&e.sha256)),
                    e.deployed_slot
                        .map_or_else(|| "-".to_string(), |s| s.to_string()),
                    (e.len).map_or_else(|| "-".to_string(), |len| format!("{len} bytes")),
                ),
                Seen::Unreadable(why) => (why.words().to_string(), "-".into(), "-".into()),
                Seen::Absent => ("not on chain".to_string(), "-".into(), "-".into()),
                Seen::AtProvedSlot { slot } => (
                    "a build of another module".to_string(),
                    slot.to_string(),
                    "-".into(),
                ),
            };
            body.push_str(&format!(
                "| `{}` | {} | {running} | {slot} | {len} |\n",
                f.watched.program,
                f.unproved
                    .iter()
                    .map(|n| format!("`{n}`"))
                    .collect::<Vec<_>>()
                    .join(", ")
            ));
        }
        body.push_str(
            "\nUntil the build is proved, a router holds each venue named here out of every \
             route, quote and build (`verify.on_unverified = stop`, the default), and every \
             route that moves a token of a token program named here; under `warn` it quotes \
             and builds on a program it has not proved. For the `swap` program, a router that \
             does not accept the build is red. An operator who has checked a build may accept \
             it meanwhile: `verify.accept` or `verify.accept_file` for a venue's program or a \
             token program, `swap.accept_builds` for the `swap` program's.\n\n\
             What the runner does next: `cargo run --release --manifest-path \
             conformance/Cargo.toml --bin prove` with the node's URL in \
             `DAD_CONFORMANCE_RPC`. Where the new build does everything the router depends on \
             as the proved one does, the verdict is `equivalent`, with the line of the \
             module's list and the line that accepts the build on running routers; where it \
             differs, the first trades that differ, and the module changes in a release \
             (`docs/upgrade.md`).\n",
        );
        Some(Issue { title, body })
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::BTreeMap;
    use std::sync::{Arc, LazyLock};

    use dad_testkit::deploy::{executable, program_data, sha256};
    use dad_testkit::{KIT_CURVE, KIT_VAULTS};
    use dad_venue::{Accounts, Candidate, Image, Info, Pool, Refusal, Row, VenueId};

    use super::*;

    /// **A made-up chain**: the code of each program, and how many whole
    /// reads it was asked.
    #[derive(Default)]
    struct Made {
        accounts: BTreeMap<Address, Vec<u8>>,
        wholes: Cell<usize>,
    }

    impl Chain for Made {
        fn heads(&self, keys: &[Address], len: usize) -> Result<Vec<Option<Vec<u8>>>, String> {
            Ok(keys
                .iter()
                .map(|k| self.accounts.get(k).map(|d| d[..len.min(d.len())].to_vec()))
                .collect())
        }

        fn whole(&self, key: &Address) -> Result<Option<Vec<u8>>, String> {
            self.wholes.set(self.wholes.get() + 1);
            Ok(self.accounts.get(key).cloned())
        }
    }

    /// The chain as every module's list says it, each program deployed at
    /// the slot of its first build; the bytes do not matter, as none is
    /// read whole.
    fn as_proved(watched: &[Watched]) -> Made {
        let mut chain = Made::default();
        for w in watched {
            let slot = w.by[0].1.first().map_or(1, |b| b.deployed_slot);
            chain
                .accounts
                .insert(w.key, program_data(&executable(100, 1), slot, 0));
        }
        chain
    }

    /// **The watch on the public modules, and a simulated upgrade**: every
    /// program a public module is held to is read, and the `swap`
    /// program's deploy; as the lists say it, only programs with no deploy
    /// slot are read whole and no issue is written. One upgrade adds a
    /// whole read and the issue names its modules and the new build's
    /// hash and slot.
    #[test]
    fn an_upgrade_of_a_public_modules_program_is_the_one_issue_written() {
        let mut watched = public();
        let modules = dad_modules::public();
        for m in &modules {
            let info = m.venue().info();
            assert!(
                watched.iter().any(|w| w.program == info.program
                    && w.by.iter().any(|(n, _)| *n == info.name)),
                "{} watched",
                info.name
            );
            // Every program it loads that an upgrade can change is watched
            // for it: its module names a build of it.
            for (program, image) in info.also_loads {
                if matches!(image, Image::Upgradeable(_)) {
                    assert!(
                        info.proved.iter().any(|b| b.program == *program),
                        "{}: {program} loaded, and no build of it named",
                        info.name
                    );
                    assert!(
                        watched
                            .iter()
                            .any(|w| w.program == *program
                                && w.by.iter().any(|(n, _)| *n == info.name)),
                        "{}: {program} not watched for it",
                        info.name
                    );
                }
            }
        }
        assert!(watched
            .iter()
            .any(|w| w.by.iter().any(|(n, _)| *n == "swap")));
        // The token programs a router is held to, by their data accounts.
        for build in dad_verify::TOKEN_BUILDS {
            assert!(
                watched.iter().any(|w| w.program == build.program
                    && w.key == image::program_data(&build.program).unwrap()
                    && w.by.iter().any(|(n, b)| *n == "token" && b == &[*build])),
                "{} watched",
                build.program
            );
        }
        let mut chain = as_proved(&watched);
        // A loader-v2 program has no deploy slot to read: the watch
        // must read all its bytes and match the executable's hash.
        let mut immutable = 0;
        for w in watched.iter_mut().filter(|w| w.holder == Holder::Program) {
            let code = executable(100, 1);
            let hash = sha256(&code);
            for (_, builds) in &mut w.by {
                for build in builds {
                    build.sha256 = hash;
                }
            }
            chain.accounts.insert(w.key, code);
            immutable += 1;
        }
        let report = watch(&watched, &chain).unwrap();
        assert_eq!(chain.wholes.get(), immutable);
        assert_eq!(report.issue(), None);

        // The program of the first module, upgraded at a later slot.
        let first = modules[0].venue().info();
        let w = watched.iter().find(|w| w.program == first.program).unwrap();
        let new = executable(5_000, 9);
        chain
            .accounts
            .insert(w.key, program_data(&new, 999_999_999, 64));
        let report = watch(&watched, &chain).unwrap();
        assert_eq!(chain.wholes.get(), 2 * immutable + 1);
        let issue = report.issue().expect("an issue");
        assert_eq!(
            issue.title,
            format!(
                "Program upgrade: {} runs a build {} was not proved on",
                first.program, first.name
            )
        );
        let row = format!(
            "| `{}` | `{}` | `{}` | 999999999 | 5000 bytes |\n",
            first.program,
            first.name,
            hex(&sha256(&new))
        );
        assert!(issue.body.contains(&row), "{}", issue.body);
        assert_eq!(report.unproved().count(), 1);
        assert!(issue.body.contains("docs/upgrade.md"));
    }

    /// The program of a made-up module, proved on build 1 at slot 10.
    const PROGRAM: Address = Address::new_from_array([0x61; 32]);

    struct Watchable;

    static INFO: LazyLock<Info> = LazyLock::new(|| Info {
        id: VenueId(251),
        name: "KitWatched",
        label: "Kit Watched",
        aliases: &[],
        program: PROGRAM,
        image: Image::Upgradeable(10_000),
        also_loads: &[],
        watch: &[],
        proved: Box::leak(Box::new([ProgramBuild {
            program: PROGRAM,
            sha256: sha256(&executable(300, 1)),
            deployed_slot: 10,
        }])),
        ..*KIT_VAULTS.info()
    });

    impl Venue for Watchable {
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

    static MADE: Watchable = Watchable;

    /// **The list is the registry's, not one kept by hand**: a module that
    /// is no public one is watched as it is given; the same build deployed
    /// again at another slot is read whole and is no issue; another build,
    /// a program closed, an account that holds no build each are; a module
    /// that names no build of its program is always one (red: a list of
    /// programs kept by hand).
    #[test]
    fn the_watch_follows_the_modules_it_is_given() {
        let venues: [&'static dyn Venue; 2] = [&MADE, &KIT_CURVE];
        let watched = watched(&venues, None);
        assert_eq!(
            watched.iter().map(|w| w.program).collect::<Vec<_>>(),
            [PROGRAM, KIT_CURVE.info().program]
        );
        let key = watched[0].key;
        assert_eq!(key, image::program_data(&PROGRAM).unwrap());
        let mut chain = Made::default();
        chain
            .accounts
            .insert(key, program_data(&executable(300, 1), 10, 0));
        let report = watch(&watched, &chain).unwrap();
        assert_eq!(report.found[0].seen, Seen::AtProvedSlot { slot: 10 });
        assert!(report.found[0].unproved.is_empty());
        // The kit's curve names no build: not on chain, it is unproved.
        assert_eq!(report.found[1].seen, Seen::Absent);
        assert_eq!(report.found[1].unproved, ["KitCurve"]);
        // The same build, deployed again.
        chain
            .accounts
            .insert(key, program_data(&executable(300, 1), 20, 128));
        let report = watch(&watched, &chain).unwrap();
        assert!(matches!(report.found[0].seen, Seen::Build(e) if e.deployed_slot == Some(20)));
        assert!(report.found[0].unproved.is_empty());
        for (data, seen) in [
            (Some(program_data(&executable(300, 2), 30, 0)), "build"),
            (Some(program_data(&[], 31, 0)), "unreadable"),
            (None, "absent"),
        ] {
            match data {
                Some(data) => chain.accounts.insert(key, data),
                None => chain.accounts.remove(&key),
            };
            let report = watch(&watched, &chain).unwrap();
            assert_eq!(report.found[0].unproved, ["KitWatched"], "{seen}");
            let issue = report.issue().unwrap();
            assert!(issue.title.contains("2 programs"), "{}", issue.title);
        }
    }

    /// A program two made-up modules follow, with builds of their own.
    const SHARED: Address = Address::new_from_array([0x62; 32]);

    fn shared_info(id: u16, name: &'static str, program: Address, fill: u8, slot: u64) -> Info {
        Info {
            id: VenueId(id),
            name,
            label: name,
            aliases: &[],
            program,
            image: Image::Upgradeable(10_000),
            also_loads: Box::leak(Box::new([(SHARED, Image::Upgradeable(10_000))])),
            watch: &[],
            proved: Box::leak(Box::new([
                ProgramBuild {
                    program,
                    sha256: sha256(&executable(300, 1)),
                    deployed_slot: 10,
                },
                ProgramBuild {
                    program: SHARED,
                    sha256: sha256(&executable(300, fill)),
                    deployed_slot: slot,
                },
            ])),
            ..*KIT_VAULTS.info()
        }
    }

    static FIRST_INFO: LazyLock<Info> =
        LazyLock::new(|| shared_info(252, "KitFirst", Address::new_from_array([0x63; 32]), 5, 40));
    static SECOND_INFO: LazyLock<Info> =
        LazyLock::new(|| shared_info(253, "KitSecond", Address::new_from_array([0x64; 32]), 6, 50));

    struct Sharing(&'static LazyLock<Info>);

    impl Venue for Sharing {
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

    static FIRST: Sharing = Sharing(&FIRST_INFO);
    static SECOND: Sharing = Sharing(&SECOND_INFO);

    /// **A program each of two modules names another build of**: watched
    /// once, for both (R9: a program a module loads is watched); deployed at
    /// the slot of a build only the first names, it is read whole, not taken
    /// on its slot, and the second is not proved on it (R13; red: the slot
    /// trusted where any one module names it).
    #[test]
    fn a_slot_only_one_module_names_is_read_whole() {
        let venues: [&'static dyn Venue; 2] = [&FIRST, &SECOND];
        let watched = watched(&venues, None);
        let shared = watched
            .iter()
            .find(|w| w.program == SHARED)
            .expect("watched");
        assert_eq!(
            shared.by.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
            ["KitFirst", "KitSecond"]
        );
        let mut chain = as_proved(&watched);
        chain
            .accounts
            .insert(shared.key, program_data(&executable(300, 5), 40, 0));
        let report = watch(&watched, &chain).unwrap();
        assert_eq!(chain.wholes.get(), 1, "the shared program read whole");
        let found = report
            .found
            .iter()
            .find(|f| f.watched.program == SHARED)
            .unwrap();
        assert!(matches!(found.seen, Seen::Build(e) if e.deployed_slot == Some(40)));
        assert_eq!(found.unproved, ["KitSecond"]);
    }
}

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
