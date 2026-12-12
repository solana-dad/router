//! `dad-router-serve`: serves a recording on loopback, as the provider
//! sent it, until it is stopped.
//!
//! ```text
//! dad-router-serve <recording> [--grpc <port>] [--rpc <port>] [--speed <n>]
//! ```
//!
//! The gRPC double serves the recording's sessions and frames, the
//! JSON-RPC double its calls' answers; each on the port given, else on
//! one the system picks, and both addresses are printed. With `--speed`
//! frames come at their recorded times, `n` times faster, and answers
//! after the time they took; without, as fast as they are taken.

#![forbid(unsafe_code)]

use std::net::SocketAddr;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::ExitCode;

use dad_replay::serve::{GrpcDouble, RpcDouble};
use dad_source_replay::{Pace, Recording};

fn run(mut args: impl Iterator<Item = String>) -> Result<(), String> {
    let path: PathBuf = args.next().ok_or("the recording to serve")?.into();
    let (mut grpc, mut rpc, mut pace) = (0u16, 0u16, Pace::Fast);
    while let Some(flag) = args.next() {
        let value = args.next().ok_or_else(|| format!("{flag} takes a value"))?;
        let bad = || format!("{flag} takes a number, not {value}");
        match flag.as_str() {
            "--grpc" => grpc = value.parse().map_err(|_| bad())?,
            "--rpc" => rpc = value.parse().map_err(|_| bad())?,
            "--speed" => {
                pace = Pace::Recorded {
                    speed: value.parse::<NonZeroU32>().map_err(|_| bad())?,
                }
            }
            _ => return Err(format!("{flag} is not a flag of this tool")),
        }
    }
    let recording = Recording::open(&path).map_err(|r| r.to_string())?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    runtime.block_on(async move {
        let at = |port| SocketAddr::from(([127, 0, 0, 1], port));
        let g = GrpcDouble::bind(&recording, pace, at(grpc))
            .await
            .map_err(|e| e.to_string())?;
        let r = RpcDouble::bind(&recording, pace, at(rpc))
            .await
            .map_err(|e| e.to_string())?;
        println!("grpc {}", g.endpoint());
        println!("rpc {}", r.endpoint());
        std::future::pending::<()>().await;
        Ok(())
    })
}

fn main() -> ExitCode {
    match run(std::env::args().skip(1)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("dad-router-serve: {why}");
            ExitCode::FAILURE
        }
    }
}
