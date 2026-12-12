//! **The proof of a new build**, as a maintainer's runner calls it:
//!
//! ```text
//! DAD_CONFORMANCE_RPC=<a node's URL> cargo run --release --bin prove
//! cargo run --release --bin prove -- <program> <sha256> <slot of its deploy>
//! ```
//!
//! With no argument it reads, on the node, every program a module or a
//! token program's list follows; for each whose build no list names, it
//! keeps the executable under its hash (held to it) and proves it. With
//! a program, a build and its slot it proves that build, whose
//! executable is in the programs' folder. The proof is
//! [`dad_conformance::prove`]'s: the differential on every recorded case
//! and each module's own proofs, run on both builds, and the fresh cases,
//! recorded again on the new build where a node is given (or held in
//! `DAD_PROVE_FRESH`, a folder of cases recorded on it).
//!
//! It runs in pieces, each kept in the work folder (`DAD_PROVE_WORK`, or
//! `target/prove` here) once done, so that a run stopped goes on where it
//! was; `DAD_PROVE_PIECES` names the pieces to run now, separated by
//! commas, and the rest are left for another run. It prints each
//! piece's word, then the verdict:
//!
//! - `equivalent` (status 0): the line of the module's `Info::proved`, the
//!   counts it compared, and the line of a running router's
//!   `verify.accept_file` that accepts the build;
//! - `differs` (status 1): the first trades that differ;
//! - `undecided` (status 3): the pieces not run yet.
//!
//! Status 2: the node did not answer, the build is not held, or no module
//! follows the program.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use dad_conformance::case::{cases, sha256};
use dad_conformance::proof::{cases_dir, programs_dir};
use dad_conformance::prove::{
    compare, equivalent_lines, executable, hex, modules, named, pieces, read_transcript,
    record_again, trades, unhex, upgrade, verdict, Piece, Said, Tally, Verdict, TRANSCRIPT,
    UPGRADE,
};
use dad_conformance::rpc::Rpc;
use dad_conformance::Bench;
use dad_venue::{Address, Venue};

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The URL comes from the environment: an argument shows in the
    // machine's process list, and a URL can carry a key.
    let rpc = std::env::var("DAD_CONFORMANCE_RPC")
        .ok()
        .filter(|url| !url.is_empty())
        .map(Rpc::new);
    let targets = match args.as_slice() {
        [] => match &rpc {
            Some(rpc) => match unproved(rpc) {
                Ok(targets) => targets,
                Err(why) => {
                    eprintln!("prove: {why}");
                    return ExitCode::from(2);
                }
            },
            None => {
                eprintln!(
                    "usage: prove [<program> <sha256> <slot>], with DAD_CONFORMANCE_RPC set to \
                     find the builds no module names"
                );
                return ExitCode::from(2);
            }
        },
        [program, build, slot] => {
            let (Ok(program), Some(build), Ok(slot)) = (
                program.parse::<Address>(),
                unhex(build),
                slot.replace('_', "").parse::<u64>(),
            ) else {
                eprintln!("usage: prove <program> <sha256> <slot of its deploy>");
                return ExitCode::from(2);
            };
            vec![(program, build, slot)]
        }
        _ => {
            eprintln!("usage: prove [<program> <sha256> <slot of its deploy>]");
            return ExitCode::from(2);
        }
    };
    if targets.is_empty() {
        println!("every program a module follows runs a build its modules name");
        return ExitCode::SUCCESS;
    }
    let only: Option<Vec<String>> = std::env::var("DAD_PROVE_PIECES")
        .ok()
        .map(|p| p.split(',').map(|s| s.trim().to_string()).collect());
    let work = std::env::var_os("DAD_PROVE_WORK").map_or_else(
        || PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/prove"),
        PathBuf::from,
    );
    let mut worst = 0u8;
    for (program, build, slot) in targets {
        let status = match prove(&program, &build, slot, &work, only.as_deref(), rpc.as_ref()) {
            Ok(Verdict::Equivalent) => 0,
            Ok(Verdict::Differs(_)) => 1,
            Ok(Verdict::Undecided(_)) => 3,
            Err(why) => {
                eprintln!("prove: {program}: {why}");
                2
            }
        };
        worst = worst.max(status);
    }
    ExitCode::from(worst)
}

/// **The programs whose chain build no list names**, read on the node:
/// each executable kept in the programs' folder under its hash.
fn unproved(rpc: &Rpc) -> Result<Vec<(Address, [u8; 32], u64)>, String> {
    let mut programs: Vec<Address> = dad_verify::TOKEN_BUILDS.iter().map(|b| b.program).collect();
    for (_, venue) in modules() {
        for followed in dad_verify::Subject::of_venue(venue.info()).programs {
            if !programs.contains(&followed.program) {
                programs.push(followed.program);
            }
        }
    }
    let dir = programs_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut out = Vec::new();
    for address in programs {
        let Some((program, code)) = rpc.program(&address)? else {
            continue;
        };
        if named(&address).contains(&program.sha256) {
            continue;
        }
        if sha256(&code) != program.sha256 {
            return Err(format!("{address}: the executable read is not of its hash"));
        }
        let path = program.file(&dir);
        std::fs::write(&path, &code).map_err(|e| format!("{}: {e}", path.display()))?;
        println!(
            "{address}: runs {} since slot {}, which no list names",
            program.sha256_hex(),
            program.deployed_slot
        );
        out.push((address, program.sha256, program.deployed_slot));
    }
    Ok(out)
}

/// **The proof of `build` of `program`**, its pieces run where asked and
/// not done yet, each one's word kept under `work`; the verdict printed.
fn prove(
    program: &Address,
    build: &[u8; 32],
    slot: u64,
    work: &Path,
    only: Option<&[String]>,
    rpc: Option<&Rpc>,
) -> Result<Verdict, String> {
    let programs = programs_dir();
    let code = executable(&programs, build)?;
    if named(program).contains(build) {
        return Err("a build its modules name already: nothing to prove".into());
    }
    let dir = work.join(format!("{program}-{}", &hex(build)[..16]));
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let pieces = pieces(program, &tests);
    if pieces.is_empty() {
        return Err("no module follows this program: nothing would run the build".into());
    }
    let mut said = Vec::new();
    for piece in pieces {
        let name = piece.name();
        let kept = dir.join(format!("{}.said", name.replace(':', "-")));
        let mut word = std::fs::read_to_string(&kept)
            .ok()
            .and_then(|t| Said::read(&t));
        let asked = only.is_none_or(|only| only.contains(&name));
        if word.is_none() && asked {
            word = run(&piece, program, build, &code, &dir, rpc)?;
            if let Some(word) = &word {
                std::fs::write(&kept, word.write())
                    .map_err(|e| format!("{}: {e}", kept.display()))?;
            }
        }
        match &word {
            Some(w) => println!(
                "{name}: {} {}",
                if w.alike { "alike" } else { "differs" },
                w.counts
            ),
            None => println!("{name}: not run"),
        }
        said.push((name, word));
    }
    let verdict = verdict(&said);
    match &verdict {
        Verdict::Equivalent => {
            let counts: Vec<String> = said
                .iter()
                .filter_map(|(name, s)| s.as_ref().map(|s| format!("{name}: {}", s.counts)))
                .collect();
            print!(
                "{}",
                equivalent_lines(program, build, slot, &counts.join("; "))
            );
        }
        Verdict::Differs(first) => {
            println!("verdict: differs");
            for line in first {
                println!("  {line}");
            }
        }
        Verdict::Undecided(missing) => {
            println!("verdict: undecided: not run yet: {}", missing.join(", "));
        }
    }
    Ok(verdict)
}

/// The venue of a module, by the name of its folder.
fn venue_of(module: &str) -> Option<&'static dyn Venue> {
    modules()
        .into_iter()
        .find(|(m, _)| *m == module)
        .map(|(_, v)| v)
}

/// **One piece run**: its word, `None` where it cannot run here (fresh
/// cases with no node and none held).
fn run(
    piece: &Piece,
    program: &Address,
    build: &[u8; 32],
    code: &[u8],
    dir: &Path,
    rpc: Option<&Rpc>,
) -> Result<Option<Said>, String> {
    match piece {
        Piece::Trades(module) => {
            let venue = venue_of(module).ok_or("no such module")?;
            let mut tally = Tally::default();
            for (name, case, old) in dad_conformance::proof::each_recorded(&format!("{module}-")) {
                if !case.programs.contains_key(program) {
                    continue;
                }
                let new = upgrade(&old, &case, program, code)?;
                trades(venue, &name, &case, &old, &new, seed(&name), &mut tally);
            }
            Ok(Some(Said::of_tally(&tally)))
        }
        Piece::Proofs(test) => {
            let ran =
                |upgraded: bool| -> Result<(bool, Vec<dad_conformance::prove::Line>), String> {
                    let transcript = dir.join(format!(
                        "{test}.{}.txt",
                        if upgraded { "new" } else { "old" }
                    ));
                    let _ = std::fs::remove_file(&transcript);
                    let log = dir.join(format!(
                        "{test}.{}.log",
                        if upgraded { "new" } else { "old" }
                    ));
                    let out = std::fs::File::create(&log).map_err(|e| e.to_string())?;
                    let mut cargo =
                        Command::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
                    cargo
                        .args(["test", "--locked", "--manifest-path"])
                        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))
                        .args(["--test", test, "--no-fail-fast"])
                        .env(TRANSCRIPT, &transcript)
                        .env_remove(UPGRADE)
                        .stdout(out.try_clone().map_err(|e| e.to_string())?)
                        .stderr(out);
                    if upgraded {
                        cargo.env(UPGRADE, format!("{program}={}", hex(build)));
                    }
                    let status = cargo.status().map_err(|e| format!("cargo: {e}"))?;
                    let text = std::fs::read_to_string(&transcript).unwrap_or_default();
                    Ok((status.success(), read_transcript(&text)?))
                };
            let (old_passed, old) = ran(false)?;
            let (new_passed, new) = ran(true)?;
            let compared = compare(&old, &new);
            Ok(Some(Said::of_proofs(
                test, old_passed, new_passed, &compared,
            )))
        }
        Piece::Fresh(module) => {
            let venue = venue_of(module).ok_or("no such module")?;
            let fresh = match std::env::var_os("DAD_PROVE_FRESH") {
                Some(held) => PathBuf::from(held),
                None => {
                    let Some(rpc) = rpc else {
                        return Ok(None);
                    };
                    let into = dir.join("fresh");
                    let recorded = cases(&cases_dir(), &format!("{module}-"))?;
                    record_again(rpc, venue, &recorded, program, &into, &programs_dir())?;
                    into
                }
            };
            let found = cases(&fresh, &format!("{module}-"))?;
            if found.is_empty() {
                return Ok(None);
            }
            let programs = programs_dir();
            let mut tally = Tally::default();
            for (name, case) in found {
                let Some(named) = case.programs.get(program) else {
                    continue;
                };
                if named.sha256 != *build {
                    return Err(format!(
                        "{name}: recorded on {}, not on the build proved",
                        named.sha256_hex()
                    ));
                }
                // The case names the new build; the proved one is the
                // build the module's recorded case of that name runs.
                let new = Bench::new(&case, &programs)?;
                let proved = proved_build(module, &name, program)?;
                let old = upgrade(&new, &case, program, &executable(&programs, &proved)?)?;
                trades(venue, &name, &case, &old, &new, seed(&name), &mut tally);
            }
            Ok(Some(Said::of_tally(&tally)))
        }
    }
}

/// The build of `program` the recorded case `name` of `module` runs, or
/// the first its module names.
fn proved_build(module: &str, name: &str, program: &Address) -> Result<[u8; 32], String> {
    let recorded = cases(&cases_dir(), &format!("{module}-"))?;
    recorded
        .iter()
        .find(|(n, _)| n == name)
        .or(recorded.first())
        .and_then(|(_, case)| case.programs.get(program))
        .map(|p| p.sha256)
        .ok_or_else(|| format!("{name}: no recorded case runs {program}"))
}

/// The draw of a case's trades, the same at every run.
fn seed(name: &str) -> u64 {
    let hash = sha256(name.as_bytes());
    u64::from_le_bytes(hash[..8].try_into().unwrap_or_default())
}
