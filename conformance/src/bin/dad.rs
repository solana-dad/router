//! **`dad`**: the DAD methods worked out on one's own machine, from the
//! public modules and a node, with no key.
//!
//! ```text
//! dad quote   <pool> <input mint> <amount> [--exact-out] [--module <name>]
//! dad build   <pool> <input mint> <amount> <wallet> [--exact-out] [--module <name>]
//!             [--slippage <bps>] [--deploy <swap program>] [--v1]
//! dad decode  <signature | getTransaction answer (.json) | transaction file (.dadtx)>
//! dad record  <module> <pool or mint> <case name> [<address>...]
//! dad prove   <module> [<case>...]
//! dad row     [<module>...] [--deploy <swap program>]
//! dad compare <input mint> <output mint> <amount> [--exact-out] [--slippage <bps>]
//!             [--direct] [--wallet <wallet>] [--record <folder>]
//! ```
//!
//! Accounts are read from `DAD_RPC`, `https://solana.dad` where it is not
//! set: solana.dad's keyless endpoint, which answers one request a
//! second, and the tool asks no faster. `compare` asks the hosted
//! methods of `DAD_HOSTED`, `https://solana.dad` too where it is not set.
//! A wallet is a public key: no key file is read, nothing is signed or
//! sent. Status 0: done (`compare`, `row`, `prove`: and the same, or
//! held); 1: a difference, or a trade not held; 2: a request that does
//! not read, or a node that does not answer.

#![forbid(unsafe_code)]

use std::path::Path;
use std::process::ExitCode;

use dad_conformance::case::{cases, Case};
use dad_conformance::local::{
    self, base64, build_params, compare_build, compare_quote, described, hex, quote_params, Ask,
    Order,
};
use dad_conformance::proof::{cases_dir, programs_dir};
use dad_conformance::rpc::Rpc;
use dad_decode::{Scratch, TxBuf};
use dad_tx::wire::Version;
use dad_venue::{Address, Mode};

const USAGE: &str = "usage:
  dad quote   <pool> <input mint> <amount> [--exact-out] [--module <name>]
  dad build   <pool> <input mint> <amount> <wallet> [--exact-out] [--module <name>]
              [--slippage <bps>] [--deploy <swap program>] [--v1]
  dad decode  <signature | getTransaction answer (.json) | transaction file (.dadtx)>
  dad record  <module> <pool or mint> <case name> [<address>...]
  dad prove   <module> [<case>...]
  dad row     [<module>...] [--deploy <swap program>]
  dad compare <input mint> <output mint> <amount> [--exact-out] [--slippage <bps>]
              [--direct] [--wallet <wallet>] [--record <folder>]
Accounts are read from DAD_RPC (default https://solana.dad); compare asks DAD_HOSTED
(default https://solana.dad).";

/// The keyless endpoint every command reads from where nothing else is
/// named.
const DEFAULT_RPC: &str = "https://solana.dad";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match run(&args) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(why) => {
            eprintln!("dad: {why}");
            ExitCode::from(2)
        }
    }
}

/// The words of a command: its positional words, and its flags, each
/// with its value where it takes one.
struct Words {
    positional: Vec<String>,
    flags: Vec<(String, Option<String>)>,
}

/// The flags that take a value.
const VALUED: [&str; 5] = ["--module", "--slippage", "--deploy", "--wallet", "--record"];

impl Words {
    fn of(args: &[String]) -> Result<Words, String> {
        let mut words = Words {
            positional: Vec::new(),
            flags: Vec::new(),
        };
        let mut args = args.iter();
        while let Some(arg) = args.next() {
            if !arg.starts_with("--") {
                words.positional.push(arg.clone());
            } else if VALUED.contains(&arg.as_str()) {
                let value = args.next().ok_or_else(|| format!("{arg} takes a value"))?;
                words.flags.push((arg.clone(), Some(value.clone())));
            } else {
                words.flags.push((arg.clone(), None));
            }
        }
        Ok(words)
    }

    fn has(&self, flag: &str) -> bool {
        self.flags.iter().any(|(f, _)| f == flag)
    }

    fn value(&self, flag: &str) -> Option<&str> {
        self.flags
            .iter()
            .find(|(f, _)| f == flag)
            .and_then(|(_, v)| v.as_deref())
    }

    /// Refuses a flag the command does not take.
    fn only(&self, allowed: &[&str]) -> Result<(), String> {
        match self
            .flags
            .iter()
            .find(|(f, _)| !allowed.contains(&f.as_str()))
        {
            Some((flag, _)) => Err(format!("{flag}: not a flag of this command\n{USAGE}")),
            None => Ok(()),
        }
    }
}

fn address(text: &str) -> Result<Address, String> {
    text.parse()
        .map_err(|_| format!("`{text}` is not an address"))
}

fn amount(text: &str) -> Result<u64, String> {
    text.replace('_', "")
        .parse()
        .map_err(|_| format!("`{text}` is not an amount in atoms"))
}

fn mode(words: &Words) -> Mode {
    if words.has("--exact-out") {
        Mode::ExactOut
    } else {
        Mode::ExactIn
    }
}

fn slippage(words: &Words) -> Result<u32, String> {
    words.value("--slippage").map_or(Ok(50), |bps| {
        bps.parse()
            .ok()
            .filter(|bps| *bps <= 10_000)
            .ok_or_else(|| format!("`{bps}` is not a slippage of 0 to 10,000 bps"))
    })
}

/// The node `DAD_RPC` names, read at `processed`.
fn node() -> Rpc {
    Rpc::processed(
        std::env::var("DAD_RPC")
            .ok()
            .filter(|url| !url.is_empty())
            .unwrap_or_else(|| DEFAULT_RPC.to_string()),
    )
}

fn run(args: &[String]) -> Result<bool, String> {
    let Some((command, rest)) = args.split_first() else {
        return Err(USAGE.into());
    };
    let words = Words::of(rest)?;
    match command.as_str() {
        "quote" => quote(&words),
        "build" => build(&words),
        "decode" => decode(&words),
        "record" => record(&words),
        "prove" => prove(&words),
        "row" => row(&words),
        "compare" => compare(&words),
        "help" | "--help" | "-h" => {
            println!("{USAGE}");
            Ok(true)
        }
        other => Err(format!("`{other}`: no such command\n{USAGE}")),
    }
}

fn ask(words: &Words) -> Result<Ask, String> {
    let [pool, input, how_much, ..] = words.positional.as_slice() else {
        return Err(USAGE.into());
    };
    Ok(Ask {
        pool: address(pool)?,
        module: words.value("--module").map(str::to_string),
        input: address(input)?,
        amount: amount(how_much)?,
        mode: mode(words),
    })
}

fn quote(words: &Words) -> Result<bool, String> {
    words.only(&["--exact-out", "--module"])?;
    if words.positional.len() != 3 {
        return Err(USAGE.into());
    }
    let priced = local::quote(&node(), &ask(words)?)?;
    let s = &priced.step;
    println!(
        "{} pool {} at slot {}",
        priced.module,
        priced.pool.key(),
        priced.read.slot
    );
    println!("in   {} of {}", s.amount_in, s.input);
    println!("out  {} of {}", s.amount_out, s.output);
    println!("fee  {} of {}", s.fee_amount, s.fee_mint);
    Ok(true)
}

fn build(words: &Words) -> Result<bool, String> {
    words.only(&["--exact-out", "--module", "--slippage", "--deploy", "--v1"])?;
    let [_, _, _, wallet] = words.positional.as_slice() else {
        return Err(USAGE.into());
    };
    let order = Order {
        ask: ask(words)?,
        wallet: address(wallet)?,
        slippage_bps: slippage(words)?,
        deploy: words.value("--deploy").map(address).transpose()?,
        version: if words.has("--v1") {
            Version::V1
        } else {
            Version::V0
        },
    };
    let rpc = node();
    let blockhash = rpc.blockhash()?;
    let assembled = local::build(&rpc, &order, Some(blockhash))?;
    let (priced, built) = (&assembled.priced, &assembled.built);
    println!(
        "{} pool {} at slot {}",
        priced.module,
        priced.pool.key(),
        priced.read.slot
    );
    println!("form {:?}", built.form);
    println!("in   {} (at most {})", built.amount_in, built.max_amount_in);
    println!("out  {} (at least {})", built.amount_out, built.min_return);
    println!("compute units {}", built.compute_units);
    for ix in &built.instructions {
        println!(
            "instruction {} ({} accounts) {}",
            ix.program_id,
            ix.accounts.len(),
            hex(&ix.data)
        );
    }
    let bytes = built
        .transaction
        .as_ref()
        .ok_or("the build wrote no bytes")?;
    println!("unsigned transaction, base64 ({} bytes):", bytes.len());
    println!("{}", base64(bytes));
    Ok(true)
}

fn decode(words: &Words) -> Result<bool, String> {
    words.only(&[])?;
    let [what] = words.positional.as_slice() else {
        return Err(USAGE.into());
    };
    let path = Path::new(what);
    let buf = if what.ends_with(".dadtx") {
        let bytes = std::fs::read(path).map_err(|e| format!("{what}: {e}"))?;
        TxBuf::from_bytes(&bytes).map_err(|e| format!("{what}: {e}"))?
    } else if what.ends_with(".json") {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{what}: {e}"))?;
        let value: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| format!("{what}: {e}"))?;
        // A whole JSON-RPC answer, or its result.
        let result = if value.get("result").is_some() {
            &value["result"]
        } else {
            &value
        };
        local::tx_of(result)?
    } else {
        local::tx_of(&node().transaction(what)?)?
    };
    let view = buf.view();
    let tx = view.tx();
    let decoders = local::decoders();
    let mut scratch = Scratch::default();
    let decoded = decoders.decode(&tx, &mut scratch);
    println!(
        "slot {} {} fee {}",
        tx.slot,
        if tx.ok { "ok" } else { "failed" },
        tx.fee
    );
    for line in described(decoded) {
        println!("{line}");
    }
    Ok(true)
}

fn record(words: &Words) -> Result<bool, String> {
    words.only(&[])?;
    let [venue, address, name, also @ ..] = words.positional.as_slice() else {
        return Err(USAGE.into());
    };
    let rpc = Rpc::new(
        std::env::var("DAD_RPC")
            .ok()
            .filter(|url| !url.is_empty())
            .unwrap_or_else(|| DEFAULT_RPC.to_string()),
    );
    let (folder, _) = local::module(venue)?;
    dad_conformance::record::record(
        &rpc,
        folder,
        address,
        also,
        &cases_dir().join(name),
        &programs_dir(),
    )?;
    Ok(true)
}

fn prove(words: &Words) -> Result<bool, String> {
    words.only(&[])?;
    let [venue, names @ ..] = words.positional.as_slice() else {
        return Err(USAGE.into());
    };
    let (folder, module) = local::module(venue)?;
    let chosen: Vec<(String, Case)> = if names.is_empty() {
        cases(&cases_dir(), &format!("{folder}-"))?
    } else {
        names
            .iter()
            .map(|name| Ok((name.clone(), Case::load(&cases_dir().join(name))?)))
            .collect::<Result<_, String>>()?
    };
    if chosen.is_empty() {
        return Err(format!("no case of {folder} in {}", cases_dir().display()));
    }
    let proved = local::prove(module, &chosen)?;
    println!(
        "{folder}: {} cases, {} pools, {} trades run, {} held, {} amounts not traded",
        proved.cases, proved.pools, proved.trades, proved.held, proved.not_traded
    );
    for failure in &proved.failures {
        println!("not held: {failure}");
    }
    Ok(proved.held == proved.trades)
}

fn row(words: &Words) -> Result<bool, String> {
    words.only(&["--deploy"])?;
    let config = match words.value("--deploy") {
        None => None,
        Some(program) => {
            let at = dad_swap_admin::Deploy::at(address(program)?);
            let (slot, found) = node().accounts(&[at.config])?;
            let account = found
                .into_iter()
                .next()
                .flatten()
                .ok_or_else(|| format!("{program}: no config at {}", at.config))?;
            println!("config {} at slot {slot}", at.config);
            Some(account.data)
        }
    };
    let mut same = true;
    for compared in local::rows(&words.positional, config.as_deref())? {
        let row = match &compared.row {
            Ok(row) => row,
            Err(why) => {
                println!("{}: no row: {why}", compared.module);
                continue;
            }
        };
        println!("{} {}", compared.module, hex(row));
        if config.is_none() {
            continue;
        }
        match &compared.held {
            None => {
                same = false;
                println!("  no live row in the config");
            }
            Some((slot, differences)) if differences.is_empty() => {
                println!("  slot {slot}: the same");
            }
            Some((slot, differences)) => {
                same = false;
                println!("  slot {slot}: different");
                for d in differences {
                    println!(
                        "    byte {:>2} ({}): module {:02x}, held {:02x}",
                        d.offset, d.field, d.module, d.held
                    );
                }
            }
        }
    }
    Ok(same)
}

fn compare(words: &Words) -> Result<bool, String> {
    words.only(&[
        "--exact-out",
        "--slippage",
        "--direct",
        "--wallet",
        "--record",
    ])?;
    let [input, output, how_much] = words.positional.as_slice() else {
        return Err(USAGE.into());
    };
    let hosted = Rpc::new(
        std::env::var("DAD_HOSTED")
            .ok()
            .filter(|url| !url.is_empty())
            .unwrap_or_else(|| DEFAULT_RPC.to_string()),
    );
    let params = quote_params(
        &address(input)?,
        &address(output)?,
        amount(how_much)?,
        mode(words),
        slippage(words)?,
        words.has("--direct"),
    );
    let answer = hosted.call("getQuote", params)?;
    let rpc = node();
    let steps = compare_quote(&answer, &|_| Ok(&rpc))?;
    let mut same = true;
    println!("getQuote, hosted at slot {}", answer["contextSlot"]);
    for step in &steps {
        let (hin, hout) = step.hosted;
        println!(
            "step {} pool {} ({:?}) {} -> {}",
            step.label, step.pool, step.mode, step.input, step.output
        );
        println!(
            "  hosted in {hin} out {hout} (state at slot {})",
            step.hosted_slot
                .map_or("-".to_string(), |slot| slot.to_string())
        );
        match &step.local {
            Ok(((lin, lout), slot)) => println!(
                "  local  in {lin} out {lout} (read at slot {slot}): {}",
                if step.same() { "the same" } else { "different" }
            ),
            Err(why) => println!("  local  not priced: {why}"),
        }
        same &= step.same();
    }
    if let Some(folder) = words.value("--record") {
        record_compared(Path::new(folder), &answer, &steps)?;
    }
    let Some(wallet) = words.value("--wallet") else {
        return Ok(same);
    };
    let wallet = address(wallet)?;
    let [step] = steps.as_slice() else {
        println!(
            "buildSwap: a route of {} steps is not built here",
            steps.len()
        );
        return Ok(same);
    };
    let built = hosted.call("buildSwap", build_params(&answer, &wallet))?;
    let order = Order {
        ask: Ask {
            pool: step.pool,
            module: None,
            input: step.input,
            amount: match step.mode {
                Mode::ExactIn => step.hosted.0,
                Mode::ExactOut => step.hosted.1,
            },
            mode: step.mode,
        },
        wallet,
        slippage_bps: slippage(words)?,
        deploy: Some(Address::new_from_array(dad_wire::consts::PROGRAM_ID)),
        version: Version::V0,
    };
    let ours = local::build(&rpc, &order, None)?;
    let compared = compare_build(&built, &ours.built, &wallet)?;
    println!("buildSwap");
    for (i, line) in compared.hosted.iter().enumerate() {
        let local = compared.local.get(i).map_or("-", String::as_str);
        println!("  hosted {line}");
        if local == line {
            println!("  local  the same");
        } else {
            println!("  local  {local}");
        }
    }
    for line in compared.local.iter().skip(compared.hosted.len()) {
        println!("  local  {line}");
    }
    println!(
        "buildSwap: {}",
        if compared.same() {
            "the same"
        } else {
            "different"
        }
    );
    Ok(same && compared.same())
}

/// **A comparison kept**: the hosted answer as `getQuote.json`, and what
/// each step was priced on here as the case `step-<n>`, where a test
/// works it out again with no node.
fn record_compared(
    folder: &Path,
    answer: &serde_json::Value,
    steps: &[local::StepCompared],
) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| format!("{}: {e}", folder.display()))?;
    let text = serde_json::to_string_pretty(answer).map_err(|e| e.to_string())?;
    let path = folder.join("getQuote.json");
    std::fs::write(&path, text + "\n").map_err(|e| format!("{}: {e}", path.display()))?;
    for (n, step) in steps.iter().enumerate() {
        let read = step
            .read
            .as_ref()
            .ok_or_else(|| format!("step {n} was not priced here: nothing to record"))?;
        local::case_of(read)?.save(&folder.join(format!("step-{n}")))?;
    }
    println!("recorded in {}", folder.display());
    Ok(())
}
