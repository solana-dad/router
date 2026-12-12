//! The program watch, as a runner calls it:
//!
//! ```text
//! DAD_PROGRAM_WATCH_RPC=<a node's URL> cargo run --release -p dad-program-watch
//! ```
//!
//! It reads the build each program of the repository's modules runs and
//! prints what it found. If a program runs a build its module was not proved
//! on, it prints the issue to open (title on the first line, body after an
//! empty line) and exits 1. Nothing to report: 0. A node that does not
//! answer: 2. The URL is read from the environment, never from the command
//! line, because it may carry a key.

#![forbid(unsafe_code)]

use std::process::ExitCode;

use dad_program_watch::rpc::Node;
use dad_program_watch::{public, watch};

/// Where the node's URL is read.
const NODE: &str = "DAD_PROGRAM_WATCH_RPC";

fn main() -> ExitCode {
    let Some(url) = std::env::var_os(NODE).and_then(|u| u.into_string().ok()) else {
        eprintln!("{NODE} names no node");
        return ExitCode::from(2);
    };
    let watched = public();
    match watch(&watched, &Node::new(url)) {
        Err(why) => {
            eprintln!("the node did not answer: {why}");
            ExitCode::from(2)
        }
        Ok(report) => match report.issue() {
            None => {
                println!(
                    "{} programs run builds their modules were proved on",
                    report.found.len()
                );
                ExitCode::SUCCESS
            }
            Some(issue) => {
                println!("{}\n\n{}", issue.title, issue.body);
                ExitCode::from(1)
            }
        },
    }
}
