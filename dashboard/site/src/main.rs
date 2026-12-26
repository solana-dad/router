//! `cargo run --release -p dash-site [<folder> <package>]`: makes the
//! browser's half, the public one unless another is named.

use std::path::Path;
use std::process::ExitCode;

fn main() -> ExitCode {
    let given: Vec<String> = std::env::args().skip(1).collect();
    let public = Path::new(env!("CARGO_MANIFEST_DIR")).join("../web");
    let (folder, package) = match given.as_slice() {
        [] => (public.as_path(), "router-dashboard-web"),
        [folder, package] => (Path::new(folder), package.as_str()),
        _ => {
            eprintln!("dash-site [<folder> <package>]");
            return ExitCode::FAILURE;
        }
    };
    match dash_site::make(folder, package) {
        Ok(()) => {
            println!("made {}", folder.join("dist").display());
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}
