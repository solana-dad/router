//! The made-up build's program.

use dash_server::Site;

const SITE: Site = Site(include!(concat!(env!("OUT_DIR"), "/site.rs")));

fn main() -> std::process::ExitCode {
    dash_server::main(dash_seam::parts(SITE))
}
