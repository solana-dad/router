//! **What each module calls its venue**, as its `Info` says it.
//!
//! ```text
//! cargo run --bin names
//! ```
//!
//! One line a module, its fields separated by tabs: its folder
//! (`venues/<module>`), then `Info::name`, its identifier; `Info::label`,
//! its name for people; `Info::program`, the address of its program; and
//! each of `Info::aliases`, the other spellings it accepts, but those that
//! are one word of lower-case letters and digits (`pump`, `clmm`): such a
//! word is a crate's name, or a part of one, and the gate would find it
//! wherever a crate is named.
//!
//! Then one line a module's decoder ([`dad_perf::decode::decoders`]), in
//! the same form: its folder, its identity's name and label, every
//! program it reads, and its aliases but those of one word.
//!
//! The gate (`checks/gate.sh`) reads them to hold each module's words in
//! its own folder: one found in another file of the repository fails it,
//! unless `checks/names-exempt.txt` lets that file. The modules are those
//! of [`dad_perf::ops::modules`], which a test holds to the folders of
//! `venues/`.

#![forbid(unsafe_code)]

use std::process::ExitCode;

use dad_perf::decode::decoders;
use dad_perf::ops::modules;

/// Whether `alias` is one word of lower-case ASCII letters and digits.
fn one_word(alias: &str) -> bool {
    alias
        .bytes()
        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// Prints the line of the folder `venues/<folder>` and its words, or
/// says why the gate could not read it back: `false` then.
fn line(folder: &str, words: &[&str]) -> bool {
    if words
        .iter()
        .any(|word| word.is_empty() || word.contains(['\t', '\n', '\r']))
    {
        eprintln!("{folder}: a name the gate cannot read: {words:?}");
        return false;
    }
    println!("venues/{folder}\t{}", words.join("\t"));
    true
}

fn main() -> ExitCode {
    let mut wrong = false;
    for module in modules() {
        let info = module.venue.info();
        let program = info.program.to_string();
        let mut words = vec![info.name, info.label, program.as_str()];
        words.extend(
            info.aliases
                .iter()
                .copied()
                .filter(|alias| !one_word(alias)),
        );
        wrong |= !line(module.name, &words);
    }
    // A module's decoder: its identity's names and every program it reads.
    for listed in decoders() {
        let identity = listed.decoder.identity();
        let programs: Vec<String> = identity.programs.iter().map(|p| p.to_string()).collect();
        let mut words = vec![identity.name, identity.label];
        words.extend(programs.iter().map(String::as_str));
        words.extend(
            identity
                .aliases
                .iter()
                .copied()
                .filter(|alias| !one_word(alias)),
        );
        wrong |= !line(listed.folder, &words);
    }
    if wrong {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}
