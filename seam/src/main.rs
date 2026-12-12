//! **The made-up build's binary**: the public modules and its own, its
//! extras, run by the public service on the settings of this process, as
//! a build of its own runs them.

#![forbid(unsafe_code)]

use std::process::ExitCode;

use dad_router::Settings;
use dad_service::log::{json, Scrub};
use dad_service::Parts;

fn main() -> ExitCode {
    let settings = match Settings::load() {
        Ok(settings) => settings,
        Err(e) => {
            // The line the service writes for settings that do not read:
            // where, and what is wrong, no value repeated.
            let mut line = String::new();
            json(&dad_service::refused(&e), &Scrub::default(), &mut line);
            println!("{line}");
            return ExitCode::FAILURE;
        }
    };
    let modules = dad_modules::public()
        .into_iter()
        .chain(dad_seam::modules(dad_seam::thirteen::Thirteen::made()))
        .collect();
    let extras = dad_seam::extras(dad_seam::Handles::default(), Vec::new());
    match dad_service::run(Parts::with_extras(modules, extras), settings) {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}
