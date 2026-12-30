//! Fetches the executables the cases name, by their hash.
//!
//! ```text
//! DAD_CONFORMANCE_RPC=<a node's URL> cargo run --bin fetch
//! DAD_CONFORMANCE_RPC=<a node's URL> cargo run --bin fetch -- --live
//! ```
//!
//! `--live` first checks the historic archive without a node, then checks
//! the complete live view against a finalized node. Its separate cases
//! carry refreshed records; any other case must still match the node.
//!
//! A case names each program by the SHA-256 of its executable. This reads
//! the program from the chain and keeps its executable as
//! `programs/<sha256>.so` when the chain serves the bytes the case names.
//! When the chain has moved to another build the case is of a program
//! that no longer runs: record it again.
//!
//! With a URL every program is read from the chain, also one whose
//! executable is held, and every case's record of it (its hash, the slot
//! of its deploy, the length of its account) is held to the chain's: a
//! venue that deployed another build, or the same one again, or made its
//! account longer, is said, and the command fails. Without one nothing is
//! read from the network: the command says whether every executable is
//! held, and fails where one is not. The folders are the proofs' own
//! (`DAD_CONFORMANCE_CASES`, `DAD_CONFORMANCE_PROGRAMS`). The node is
//! asked through `curl`.

#![forbid(unsafe_code)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use dad_conformance::case::{Case, Program};
use dad_conformance::fetch::{
    fetch, fetch_finalized, live_cases, verify_inventory, Programs, Report,
};
use dad_conformance::proof::{cases_dir, is_the_venues, names, programs_dir, request};
use dad_conformance::prove::{pools, unhex, UPGRADE};
use dad_conformance::rpc::{Rpc, UPGRADEABLE_LOADER};
use dad_conformance::Bench;
use dad_token::address::is_token_program;
use dad_venue::{Address, Mode, Pool, Venue};

const CREMA: Address = dad_venue_crema::program::PROGRAM;
const PERENA: Address = Address::from_str_const("NUMERUNsFCP3kuNmWZuXtm1AaQCPj9uw6Guv2Ekoi5P");
const CREMA_SHA: &str = "91d5b3030269e9a1fd97999d41a81198ee07935a7e6e314ff9e6bbb56b48e1bf";
const RISE: Address = dad_venue_rise::program::PROGRAM;
const RISE_SHA: &str = "8b8cec146f2042979d11e76734f5ac6c038fc8c784f89dde09e3293dc809f72e";
const PERENA_SHA: &str = "ccdc8e3a922f565330c5e5f3e2f5bd36646e41acc18dfae8dd5cc7c1f7584a07";

fn report(value: Report) -> Result<(), String> {
    for line in &value.lines {
        if line.complaint {
            eprintln!("{}", line.text);
        } else {
            println!("{}", line.text);
        }
    }
    value.verdict()
}

fn identity(sha: &str, deployed_slot: u64, image: u32, len: usize) -> Program {
    Program {
        loader: UPGRADEABLE_LOADER,
        deployed_slot,
        image,
        len,
        sha256: unhex(sha).expect("an executable SHA-256"),
    }
}

// This is evidence for the live check, not a module's list of swap builds.
fn has_evidence(address: &Address, program: &Program) -> bool {
    match *address {
        // The exact equivalent verdict: https://github.com/solana-dad/router/issues/119
        PERENA => *program == identity(PERENA_SHA, 487_033_613, 889_213, 889_168),
        // The exact equivalent verdict: https://github.com/solana-dad/router/issues/125
        RISE => *program == identity(RISE_SHA, 487_404_258, 1_405_517, 1_405_472),
        // The exact WithdrawOnly build exercised below, NOT equivalent.
        CREMA => *program == identity(CREMA_SHA, 486_978_040, 532_365, 532_320),
        _ => false,
    }
}

fn crema_refuses_swaps(
    cases: &[(String, Case)],
    historical: &Path,
    programs: &Path,
) -> Result<(), String> {
    let venue = &dad_venue_crema::MODULE as &dyn Venue;
    let old_cases = dad_conformance::case::cases(historical, "crema-")?;
    if old_cases.is_empty() {
        return Err("no historical Crema cases".into());
    }
    let mut attempts = 0;
    for (name, old) in old_cases {
        let (_, case) = cases
            .iter()
            .find(|(live, _)| *live == name)
            .ok_or_else(|| format!("{name}: missing live Crema case"))?;
        if !case
            .programs
            .get(&CREMA)
            .is_some_and(|program| has_evidence(&CREMA, program))
        {
            return Err(format!(
                "{name}: not the finalized Crema WithdrawOnly executable"
            ));
        }
        let historical = Bench::new(&old, programs)?;
        let bench = Bench::new(case, programs)?;
        let retained = pools(venue, &old, &historical)?;
        let live = pools(venue, case, &bench)?;
        if retained.is_empty()
            || retained
                .iter()
                .map(|pool| pool.key())
                .ne(live.iter().map(|pool| pool.key()))
        {
            return Err(format!(
                "{name}: live Crema pools do not match the retained case"
            ));
        }
        for pool in live {
            let pair = pool.pair();
            for input in [pair.base.mint, pair.quote.mint] {
                for mode in [Mode::ExactIn, Mode::ExactOut] {
                    crema_swap_outcome(bench.clone(), &*pool, input, mode)
                        .map_err(|why| format!("{name} {input} {mode:?}: {why}"))?;
                    attempts += 1;
                }
            }
        }
    }
    println!("Crema {CREMA_SHA} at slot 486978040: {attempts} swaps refused with WithdrawOnly (6046), no token movement");
    Ok(())
}

fn crema_swap_outcome(
    mut bench: Bench,
    pool: &dyn Pool,
    input: Address,
    mode: Mode,
) -> Result<(), String> {
    let pair = pool.pair();
    let side = pair.side(&input).expect("an input mint of the Crema pool");
    let req = request(&bench, pool, &input, 1_000, 1, mode);
    if !side.native {
        let trader = bench.trader;
        bench.fund(&trader, &input, &side.token_program, req.max_in())?;
    }
    let leg = pool
        .leg(&req, &bench.chain(), &bench.clock())
        .map_err(|decline| format!("Crema swap was not tried: {decline}"))?;
    let before: BTreeMap<_, _> = names(&leg)
        .into_iter()
        .map(|key| (key, bench.account(&key)))
        .collect();
    let token = |account: &Option<solana_account::Account>| {
        account.as_ref().is_some_and(|a| is_token_program(&a.owner))
    };
    if before.values().filter(|account| token(account)).count() < 2 {
        return Err("the Crema swap does not name its recorded token accounts".into());
    }
    let failure = bench.run(&leg).err().ok_or("Crema swap ran")?;
    if !is_the_venues(&failure, &CREMA, 6_046) {
        return Err(format!("expected Crema WithdrawOnly, got {failure}"));
    }
    for (key, old) in before {
        let now = bench.account(&key);
        if (token(&old) || token(&now)) && old != now {
            return Err(format!("token account {key} changed on a refused swap"));
        }
    }
    Ok(())
}

fn run(live: bool) -> Result<(), String> {
    let rpc = std::env::var("DAD_CONFORMANCE_RPC")
        .ok()
        .filter(|url| !url.is_empty())
        .map(Rpc::new);
    let chain = rpc.as_ref().map(|rpc| rpc as &dyn Programs);
    let historical = cases_dir();
    let programs = programs_dir();
    if !live {
        return report(fetch(chain, &historical, &programs)?);
    }
    let node = rpc
        .as_ref()
        .ok_or("fetch --live requires DAD_CONFORMANCE_RPC")?;
    if std::env::var_os(UPGRADE).is_some() {
        return Err(format!(
            "fetch --live cannot replace a recorded executable via {UPGRADE}"
        ));
    }
    let live = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("live-cases");
    verify_inventory(&historical, include_str!("../../case-inventory.txt"))?;
    verify_inventory(&live, include_str!("../../live-evidence.txt"))?;
    // Check the retained executables before the network can populate any
    // files. Historical functional tests continue to use only these cases.
    report(fetch(None, &historical, &programs)?)?;
    let view = live_cases(&historical, &live)?;
    for (address, program) in &view.changed {
        if !has_evidence(address, program) {
            return Err(format!(
                "{address}: no live evidence for {} at slot {}",
                program.sha256_hex(),
                program.deployed_slot
            ));
        }
    }
    println!(
        "Checking {} cases against finalized programs",
        view.cases.len()
    );
    report(fetch_finalized(node, &view.cases, &programs)?)?;
    crema_refuses_swaps(&view.cases, &historical, &programs)
}

fn main() -> ExitCode {
    let live = match std::env::args().skip(1).collect::<Vec<_>>().as_slice() {
        [] => false,
        [flag] if flag == "--live" => true,
        _ => {
            eprintln!("usage: fetch [--live], with DAD_CONFORMANCE_RPC required for --live");
            return ExitCode::from(2);
        }
    };
    match run(live) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("fetch: {why}");
            ExitCode::FAILURE
        }
    }
}
