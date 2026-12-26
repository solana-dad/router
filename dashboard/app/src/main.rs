//! The router's dashboard: the public boards, visuals and pages.

use dash_server::{Parts, Site};

const SITE: Site = Site(include!(concat!(env!("OUT_DIR"), "/site.rs")));

fn main() -> std::process::ExitCode {
    dash_server::main(Parts::public(SITE))
}
