//! **The `dad` tool on recorded cases**: each command worked out with no
//! node, on what was recorded, and held to what the bench, the trade
//! decoder's file and the hosted methods said.
//!
//! - `quote`: the number the module prices on the bench's chain;
//! - `build`: the unsigned transaction, run by the venue's own program,
//!   pays the quote to the atom;
//! - `decode`: a node's `getTransaction` answer reads as the transaction
//!   the trade decoder's file holds, and its swap is read;
//! - `record`: a case recorded from a case is that case;
//! - `prove`: a module is held on its cases;
//! - `row`: each module's row is found in a config, and a byte written
//!   otherwise is named;
//! - `compare`: the hosted `getQuote` answers kept in `tests/data/compare`
//!   are worked out again here to the atom, on what each step read.

use std::path::{Path, PathBuf};
use std::process::Command;

use dad_conformance::case::{Case, Program};
use dad_conformance::local::{self, Ask, Order, Source};
use dad_conformance::proof::{cases_dir, programs_dir, quote as quote_on};
use dad_conformance::prove::{pools, record_again, recorded_by};
use dad_conformance::rpc::Fetched;
use dad_conformance::Bench;
use dad_decode::{Scratch, TxBuf};
use dad_token::address::WRAPPED_SOL_MINT;
use dad_tx::wire::Version;
use dad_venue::{Address, Mode, Walk};
use dad_wire::admin::Params;
use dad_wire::config::{ConfigMut, CANONICAL_T22_DENIED, CONFIG_LEN};
use serde_json::Value;

fn case(name: &str) -> Case {
    Case::load(&cases_dir().join(name)).unwrap_or_else(|why| panic!("{name}: {why}"))
}

fn data() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data")
}

/// Cases of four modules, each by the module's name.
const CASES: [(&str, &str); 4] = [
    ("raydium-cpmm", "raydium-cpmm-sol-usdc"),
    ("orca-whirlpool", "orca-whirlpool-sol-usdc"),
    ("meteora-dlmm", "meteora-dlmm-sol-usdc"),
    ("pumpfun", "pumpfun-sol"),
];

/// What a pool is asked by: its address, or a Pump.fun curve's coin, as
/// a curve does not name its mint.
fn by(module: &str, pool: &dyn dad_venue::Pool) -> Address {
    if module == "pumpfun" {
        pool.pair().base.mint
    } else {
        pool.key()
    }
}

#[test]
fn quote_is_what_the_module_prices_on_the_bench() {
    let mut quoted = 0;
    for (module, name) in CASES {
        let (_, venue) = local::module(module).unwrap();
        let case = case(name);
        let bench = Bench::new(&case, &programs_dir()).unwrap();
        for pool in pools(venue, &case, &bench).unwrap() {
            let pair = pool.pair();
            for (input, mode, amount) in [
                (pair.base.mint, Mode::ExactIn, 1_000_000),
                (pair.quote.mint, Mode::ExactIn, 100_000_000),
                (pair.quote.mint, Mode::ExactOut, 1_000),
            ] {
                if mode == Mode::ExactOut && !pool.quotes_exact_out(&input) {
                    continue;
                }
                let ask = Ask {
                    pool: by(module, &*pool),
                    module: Some(module.to_string()),
                    input,
                    amount,
                    mode,
                };
                let ours = local::quote(&case, &ask);
                let bench_says = quote_on(&bench, &*pool, &input, amount, mode, Walk::WIDEST);
                let what = format!("{name}: {amount} of {input}, {mode:?}");
                match (ours, bench_says) {
                    (Ok(priced), Ok(said)) => {
                        assert_eq!(priced.quoted, said, "{what}");
                        assert_eq!(priced.module, module, "{what}");
                        assert_eq!(priced.read.slot, case.slot, "{what}");
                        quoted += 1;
                    }
                    (Err(_), Err(_)) => {}
                    (ours, said) => panic!(
                        "{what}: here {:?}, on the bench {said:?}",
                        ours.map(|p| p.quoted)
                    ),
                }
            }
        }
    }
    assert!(quoted >= 8, "{quoted} quotes");
}

#[test]
fn build_lands_and_pays_its_quote() {
    for (module, name) in [CASES[0], CASES[1], CASES[3]] {
        let (_, venue) = local::module(module).unwrap();
        let case = case(name);
        let bench = Bench::new(&case, &programs_dir()).unwrap();
        let pool = pools(venue, &case, &bench).unwrap().remove(0);
        let output = pool.pair().other(&WRAPPED_SOL_MINT).expect("a pool of SOL");
        let order = Order {
            ask: Ask {
                pool: by(module, &*pool),
                module: Some(module.to_string()),
                input: WRAPPED_SOL_MINT,
                amount: 100_000_000,
                mode: Mode::ExactIn,
            },
            wallet: bench.trader,
            slippage_bps: 0,
            deploy: None,
            version: Version::V0,
        };
        let assembled = local::build(&case, &order, Some([7; 32]))
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        let built = &assembled.built;
        assert_eq!(built.form, dad_assembler::Form::Direct, "{name}");
        assert_eq!(built.amount_out, assembled.priced.quoted.amount, "{name}");
        assert!(built.transaction.is_some(), "{name}: its bytes");
        let mut ran = bench.clone();
        let outcome = ran
            .send(&built.instructions)
            .unwrap_or_else(|why| panic!("{name}: {why}"));
        let account =
            dad_token::pda::ata(&bench.trader, &output.token_program, &output.mint).unwrap();
        assert_eq!(
            outcome.token_delta(&account),
            i128::from(built.amount_out),
            "{name}: what it paid"
        );
    }
}

/// The transaction the node's answer kept in `tests/data/getTransaction`
/// is, and the trade decoder's file of it.
const SIGNATURE: &str =
    "2R3ugRtaHxpZw31htDVDmGx5dKSXrYDn9rarBzZA7SV7fgnJ3Gp4prk3iFSnN2GGoZeqRKzKpTppNac3AKUG4GHA";
const FILE: &str = "0162cca290eee028a6a6db3baea9534ede7fe4a7808f6339fedcdc3cf8b06e0e.dadtx";

fn answer_path() -> PathBuf {
    data().join(format!("getTransaction/{SIGNATURE}.json"))
}

#[test]
fn decode_reads_a_node_answer_as_the_transaction_it_is() {
    let answer: Value =
        serde_json::from_str(&std::fs::read_to_string(answer_path()).unwrap()).unwrap();
    let ours = local::tx_of(&answer).unwrap();
    let file = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../venues/pumpfun/tests/data/tx")
        .join(FILE);
    let name = FILE.trim_end_matches(".dadtx");
    let theirs = TxBuf::named(name, &std::fs::read(file).unwrap()).unwrap();
    assert!(ours.logs.as_ref().is_some_and(|logs| !logs.is_empty()));
    // The file keeps no log lines, no place in the block and no token
    // program of a balance.
    let mut kept = TxBuf {
        logs: None,
        index: 0,
        ..ours.clone()
    };
    for balance in kept.tokens.iter_mut().flatten() {
        assert!(balance.program.is_some());
        balance.program = None;
    }
    assert_eq!(kept, theirs);
    assert_eq!(ours.index, 106);
    let view = ours.view();
    let tx = view.tx();
    let mut scratch = Scratch::default();
    let lines = local::described(local::decoders().decode(&tx, &mut scratch));
    assert!(
        lines.iter().any(|l| l.starts_with("swap   pumpfun")),
        "{lines:?}"
    );
    assert!(lines.iter().any(|l| l.starts_with("trade  ")), "{lines:?}");
    assert!(
        !lines.iter().any(|l| l.starts_with("undecoded")),
        "{lines:?}"
    );
}

/// **A case played back as a node**, with its programs.
struct Played {
    case: Case,
    programs: PathBuf,
}

impl Source for Played {
    fn read(&self, keys: &[Address]) -> Result<(u64, Vec<Option<Fetched>>), String> {
        self.case.read(keys)
    }

    fn program(&self, address: &Address) -> Result<Option<(Program, Vec<u8>)>, String> {
        match self.case.programs.get(address) {
            Some(program) => Ok(Some((*program, program.executable(&self.programs)?))),
            None => Ok(None),
        }
    }
}

#[test]
fn record_from_a_case_is_that_case() {
    let name = "raydium-cpmm-sol-usdc";
    let original = case(name);
    let (_, venue) = local::module("raydium-cpmm").unwrap();
    let bench = Bench::new(&original, &programs_dir()).unwrap();
    let pool = pools(venue, &original, &bench).unwrap().remove(0).key();
    let played = Played {
        case: original.clone(),
        programs: programs_dir(),
    };
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("dad-tool-record");
    let _ = std::fs::remove_dir_all(&out);
    dad_conformance::record::record(
        &played,
        "raydium-cpmm",
        &pool.to_string(),
        &[],
        &out.join("case"),
        &out.join("programs"),
    )
    .unwrap();
    let recorded = Case::load(&out.join("case")).unwrap();
    assert_eq!(recorded.slot, original.slot);
    assert_eq!(recorded.clock, original.clock);
    assert_eq!(recorded.programs, original.programs);
    assert!(recorded.accounts.contains_key(&pool));
    for (key, account) in &recorded.accounts {
        assert_eq!(Some(account), original.accounts.get(key), "{key}");
    }
    for key in &recorded.absent {
        assert!(original.absent.contains(key), "{key}");
    }
    for program in recorded.programs.values() {
        assert!(program.file(&out.join("programs")).is_file());
    }
}

/// **`record` takes every module by the name of its folder**, as the
/// tool's other commands do: each module's first case, played back from
/// itself, is recorded again under its folder's name, its pool among
/// what it read.
///
/// Red (a module looked for by its venue's spellings only): `dlmm-pro`,
/// none of its venue's spellings, answered by no module.
#[test]
fn record_takes_every_module_by_its_folder() {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("dad-tool-record-folders");
    let _ = std::fs::remove_dir_all(&out);
    for (folder, venue) in dad_conformance::prove::modules() {
        let (mut recorded_one, mut found) = (false, false);
        // A case whose program was deployed again since it was read is
        // not recorded from itself (each of Manifest's): the next of the
        // module's is, and the refusal, which names the program, says
        // the module was found.
        for (name, original) in
            dad_conformance::case::cases(&cases_dir(), &format!("{folder}-")).unwrap()
        {
            let bench = Bench::new(&original, &programs_dir()).unwrap();
            let pool = pools(venue, &original, &bench).unwrap().remove(0).key();
            let by = recorded_by(venue, &original, &bench, &pool);
            let played = Played {
                case: original.clone(),
                programs: programs_dir(),
            };
            match dad_conformance::record::record(
                &played,
                folder,
                &by.to_string(),
                &[],
                &out.join(&name),
                &out.join("programs"),
            ) {
                Ok(()) => {
                    let recorded = Case::load(&out.join(&name)).unwrap();
                    assert_eq!(recorded.slot, original.slot, "{name}");
                    assert!(recorded.accounts.contains_key(&pool), "{name}");
                    recorded_one = true;
                    break;
                }
                Err(why) => {
                    assert!(
                        !why.contains("no module answers"),
                        "{folder}, {name}: {why}"
                    );
                    found |= why.contains("record again");
                }
            }
        }
        assert!(recorded_one || found, "{folder}: no case recorded");
    }
}

/// **The proof's fresh cases record a curve from its mint**: a Pump.fun
/// curve names no mint and does not open from its own address, and the
/// fresh piece recorded every case by its pool's address, so on Pump's
/// build of 04-12 it was refused whole ("a curve does not name its
/// mint"). Played back from itself, each Pump.fun case is
/// recorded again as it was, its curve among its accounts and the
/// addresses it read absent still absent (the piece dropped them, ten
/// of `pumpfun-cashback`'s 35); a PumpSwap pool, which opens from its
/// address, still is.
#[test]
fn record_again_records_a_curve_from_its_mint() {
    let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("prove-record-again");
    let _ = std::fs::remove_dir_all(&out);
    for (module, name) in [
        ("pumpfun", "pumpfun-sol"),
        ("pumpfun", "pumpfun-cashback"),
        ("pumpswap", "pumpswap-sol"),
    ] {
        let (_, venue) = local::module(module).unwrap();
        let original = case(name);
        let bench = Bench::new(&original, &programs_dir()).unwrap();
        let pool = pools(venue, &original, &bench).unwrap().remove(0).key();
        let played = Played {
            case: original.clone(),
            programs: programs_dir(),
        };
        record_again(
            &played,
            venue,
            &[(name.to_string(), original.clone())],
            &venue.info().program,
            &out,
            &programs_dir(),
        )
        .unwrap_or_else(|why| panic!("{why}"));
        let by = recorded_by(venue, &original, &bench, &pool);
        assert_eq!(by == pool, module == "pumpswap", "{name}: recorded by {by}");
        let recorded = Case::load(&out.join(name)).unwrap();
        assert_eq!(recorded.slot, original.slot, "{name}");
        assert_eq!(recorded.programs, original.programs, "{name}");
        assert!(recorded.accounts.contains_key(&pool), "{name}");
        for (key, account) in &recorded.accounts {
            assert_eq!(Some(account), original.accounts.get(key), "{name}: {key}");
        }
        // What the case read and the chain did not have is read again.
        for key in &original.absent {
            assert!(recorded.absent.contains(key), "{name}: {key} absent");
        }
    }
}

#[test]
fn prove_holds_a_module_on_its_cases() {
    let (_, venue) = local::module("raydium-cpmm").unwrap();
    let chosen = vec![(
        "raydium-cpmm-sol-usdc".to_string(),
        case("raydium-cpmm-sol-usdc"),
    )];
    let proved = local::prove(venue, &chosen).unwrap();
    assert_eq!(proved.cases, 1);
    assert_eq!(proved.pools, 1);
    assert!(proved.trades >= 12, "{proved:?}");
    assert_eq!(proved.held, proved.trades, "{:?}", proved.failures);
}

#[test]
fn row_finds_each_module_and_names_a_byte_written_otherwise() {
    let modules = dad_conformance::prove::modules();
    let (config, bump) = dad_wire::pda::config_pda(&dad_wire::consts::PROGRAM_ID);
    let _ = config;
    let mut data = vec![0u8; CONFIG_LEN];
    let mut written = ConfigMut::new(&mut data).unwrap();
    written.init(&[0xad; 32], bump);
    written.set_params(&Params {
        fee_authority: [0xad; 32],
        max_fee_bps: 1_000,
        max_slack_bps: 10_000,
        flags: 0,
        t22_denied_ext: CANONICAL_T22_DENIED,
    });
    // Every module but the last, the first with a byte of its limits
    // written otherwise.
    let kept = &modules[..modules.len() - 1];
    for (slot, (_, venue)) in kept.iter().enumerate() {
        let mut row = dad_swap_admin::row(*venue).unwrap();
        if slot == 0 {
            row[36] ^= 1;
        }
        assert!(written.set_row(slot, &row));
    }
    written.set_n_slots(u16::try_from(kept.len()).unwrap());
    let rows = local::rows(&[], Some(&data)).unwrap();
    assert_eq!(rows.len(), modules.len());
    for (n, compared) in rows.iter().enumerate() {
        assert_eq!(compared.module, modules[n].0);
        assert!(compared.row.is_ok(), "{}", compared.module);
        match (n, &compared.held) {
            (0, Some((0, differences))) => {
                assert_eq!(differences.len(), 1);
                assert_eq!(differences[0].offset, 36);
            }
            (n, None) => assert_eq!(n, modules.len() - 1, "{}", compared.module),
            (n, Some((slot, differences))) => {
                assert_eq!(*slot, n);
                assert!(differences.is_empty(), "{}", compared.module);
            }
        }
    }
    // One module by its name, with no config.
    let one = local::rows(&["Raydium CPMM".to_string()], None).unwrap();
    assert_eq!(one.len(), 1);
    assert_eq!(one[0].module, "raydium-cpmm");
    assert!(one[0].held.is_none());
}

#[test]
fn compare_matches_the_hosted_quotes_recorded() {
    let dir = data().join("compare");
    let mut folders: Vec<PathBuf> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    folders.sort();
    assert!(folders.len() >= 3);
    let mut steps = 0;
    for folder in folders {
        let text = std::fs::read_to_string(folder.join("getQuote.json")).unwrap();
        let hosted: Value = serde_json::from_str(&text).unwrap();
        let n = hosted["routePlan"].as_array().unwrap().len();
        let cases: Vec<Case> = (0..n)
            .map(|i| Case::load(&folder.join(format!("step-{i}"))).unwrap())
            .collect();
        let compared = local::compare_quote(&hosted, &|i| {
            cases
                .get(i)
                .map(|case| case as &dyn Source)
                .ok_or_else(|| format!("no case of step {i}"))
        })
        .unwrap();
        for step in &compared {
            assert!(step.same(), "{}: {step:?}", folder.display());
            steps += 1;
        }
    }
    assert!(steps >= 4, "{steps} steps");
}

fn dad(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(env!("CARGO_BIN_EXE_dad"))
        .args(args)
        .env("DAD_RPC", "http://127.0.0.1:9")
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn the_binary_decodes_a_file_and_refuses_what_does_not_read() {
    let path = answer_path();
    let (status, out, err) = dad(&["decode", path.to_str().unwrap()]);
    assert_eq!(status, 0, "{err}");
    assert!(out.contains("swap   pumpfun"), "{out}");
    let (status, _, err) = dad(&["quote", "not-an-address", "x", "1"]);
    assert_eq!(status, 2);
    assert!(err.contains("not an address"), "{err}");
    let (status, _, err) = dad(&["quote", "--slippage"]);
    assert_eq!(status, 2, "{err}");
    let (status, out, _) = dad(&["help"]);
    assert_eq!(status, 0);
    assert!(out.contains("dad compare"));
}
