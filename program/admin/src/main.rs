//! **`dad-swap-admin`**: prints the `swap` program's admin instructions
//! and a public module's row, and compares that row with a config's.
//!
//! ```text
//! dad-swap-admin modules
//! dad-swap-admin row <module>
//! dad-swap-admin compare <module> <hex | ->
//! dad-swap-admin set-venue <program> <admin> <slot> <module>
//! dad-swap-admin init-config <program> <authority> <fee authority> <max fee bps> <max slack bps> <flags>
//! dad-swap-admin set-params <program> <admin> <fee authority> <max fee bps> <max slack bps> <flags>
//! dad-swap-admin set-pause <program> <admin> <on | off>
//! ```
//!
//! `flags` is the sum of `FEE_PINNED` (2) and `IX_GUARD_OFF` (4), and, in
//! `init-config` only, `PAUSED` (1).
//!
//! A module is named by its venue id or its name. `compare` takes, in hex
//! (`-`: read from standard input), a 96-byte row or a whole config
//! account, whose live row of the module's program is compared. The
//! instructions are printed, never signed or sent: addresses are public
//! keys in base58, and no key file is read.

#![forbid(unsafe_code)]

use std::io::Read;
use std::process::ExitCode;
use std::str::FromStr;

use dad_swap_admin::{differences, held_row, row, slot_of, Deploy};
use dad_venue::{Instruction, Venue};
use dad_wire::admin::Params;
use dad_wire::config::{CANONICAL_T22_DENIED, ROW_LEN};
use solana_address::Address;

const USAGE: &str = "usage:
  dad-swap-admin modules
  dad-swap-admin row <module>
  dad-swap-admin compare <module> <hex | ->
  dad-swap-admin set-venue <program> <admin> <slot> <module>
  dad-swap-admin init-config <program> <authority> <fee authority> <max fee bps> <max slack bps> <flags>
  dad-swap-admin set-params <program> <admin> <fee authority> <max fee bps> <max slack bps> <flags>
  dad-swap-admin set-pause <program> <admin> <on | off>";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    match run(&words) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(why) => {
            eprintln!("{why}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

/// Runs one command. `Ok(false)`: a comparison found differences.
fn run(words: &[&str]) -> Result<bool, String> {
    match words {
        ["modules"] => {
            for venue in modules() {
                let info = venue.info();
                println!(
                    "{:>5}  {}  {}",
                    info.id.0,
                    info.name,
                    address(&info.program)
                );
            }
        }
        ["row", name] => println!("{}", hex(&module_row(module(name)?)?)),
        ["compare", name, input] => {
            let venue = module(name)?;
            let ours = module_row(venue)?;
            let bytes = unhex(&read(input)?)?;
            let held = match <[u8; ROW_LEN]>::try_from(bytes.as_slice()) {
                Ok(held) => held,
                Err(_) => {
                    let slot = slot_of(&bytes, &venue.info().program)
                        .ok_or("neither a row nor a config with a live row of the module")?;
                    println!("slot {slot}");
                    held_row(&bytes, slot).ok_or("no row in that slot")?
                }
            };
            let found = differences(&ours, &held);
            for d in &found {
                println!(
                    "byte {:>2} ({}): module {:02x}, held {:02x}",
                    d.offset, d.field, d.module, d.held
                );
            }
            println!(
                "{}",
                if found.is_empty() {
                    "the same"
                } else {
                    "different"
                }
            );
            return Ok(found.is_empty());
        }
        ["set-venue", program, admin, slot, name] => {
            let slot: u8 = slot.parse().map_err(|_| format!("not a slot: {slot}"))?;
            let row = module_row(module(name)?)?;
            print(&Deploy::at(key(program)?).set_venue(key(admin)?, slot, &row));
        }
        ["init-config", program, authority, fee_authority, max_fee_bps, max_slack_bps, flags] => {
            let params = Params {
                fee_authority: key(fee_authority)?.to_bytes(),
                max_fee_bps: number(max_fee_bps)?,
                max_slack_bps: number(max_slack_bps)?,
                flags: number(flags)?,
                t22_denied_ext: CANONICAL_T22_DENIED,
            };
            let ix = Deploy::at(key(program)?)
                .init_config(key(authority)?, &params)
                .map_err(|e| format!("the program refuses these parameters: {}", e.name()))?;
            print(&ix);
        }
        ["set-params", program, admin, fee_authority, max_fee_bps, max_slack_bps, flags] => {
            let params = Params {
                fee_authority: key(fee_authority)?.to_bytes(),
                max_fee_bps: number(max_fee_bps)?,
                max_slack_bps: number(max_slack_bps)?,
                flags: number(flags)?,
                t22_denied_ext: CANONICAL_T22_DENIED,
            };
            let ix = Deploy::at(key(program)?)
                .set_params(key(admin)?, &params)
                .map_err(|e| format!("the program refuses these parameters: {}", e.name()))?;
            print(&ix);
        }
        ["set-pause", program, admin, state] => {
            let paused = match *state {
                "on" => true,
                "off" => false,
                _ => return Err(format!("not on or off: {state}")),
            };
            print(&Deploy::at(key(program)?).set_pause(key(admin)?, paused));
        }
        _ => return Err("unknown command".into()),
    }
    Ok(true)
}

fn modules() -> Vec<&'static dyn Venue> {
    dad_modules::public().iter().map(|m| m.venue()).collect()
}

/// The public module named by its venue id or its name.
fn module(name: &str) -> Result<&'static dyn Venue, String> {
    modules()
        .into_iter()
        .find(|venue| {
            let info = venue.info();
            info.name.eq_ignore_ascii_case(name) || name.parse::<u16>().ok() == Some(info.id.0)
        })
        .ok_or_else(|| format!("no public module {name}"))
}

fn module_row(venue: &dyn Venue) -> Result<[u8; ROW_LEN], String> {
    row(venue).map_err(|why| format!("{}: {why}", venue.info().name))
}

fn print(ix: &Instruction) {
    println!("program {}", address(&ix.program_id));
    for (i, meta) in ix.accounts.iter().enumerate() {
        let signer = if meta.is_signer { " signer" } else { "" };
        let writable = if meta.is_writable { " writable" } else { "" };
        println!("account {i} {}{signer}{writable}", address(&meta.pubkey));
    }
    println!("data {}", hex(&ix.data));
}

fn address(a: &Address) -> String {
    a.to_string()
}

fn key(text: &str) -> Result<Address, String> {
    Address::from_str(text).map_err(|_| format!("not an address: {text}"))
}

fn number(text: &str) -> Result<u16, String> {
    text.parse().map_err(|_| format!("not a number: {text}"))
}

fn read(input: &str) -> Result<String, String> {
    if input != "-" {
        return Ok(input.to_owned());
    }
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    Ok(text)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex(text: &str) -> Result<Vec<u8>, String> {
    let text: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if !text.len().is_multiple_of(2) {
        return Err("hex of an odd length".into());
    }
    text.chunks(2)
        .map(|pair| {
            std::str::from_utf8(pair)
                .ok()
                .and_then(|pair| u8::from_str_radix(pair, 16).ok())
                .ok_or_else(|| "not hex".to_string())
        })
        .collect()
}
