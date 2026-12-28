//! `dad-router-record`: records a provider's frames and answers as they
//! came, into a recording named by its hash.
//!
//! ```text
//! dad-router-record --out <folder>
//!     [--grpc <url> [--token-env <variable>] [--owner <address>]... [--key <address>]...
//!      [--program <address>]... [--blocks-meta] [--sessions <n>] [--frames <n>] [--seconds <n>]]
//!     [--rpc <url> --keys <file> [--rate <calls a second>]]
//! ```
//!
//! With `--grpc`, a subscription at `processed` of what the flags name;
//! the token is read from the variable `--token-env` names, never from
//! the command line. Three consecutive failed subscription attempts end
//! the recording with an error; a session closed before its first message
//! counts as a failed attempt. With `--rpc`, the addresses in `--keys`
//! (one a line) are read in blocks of 100, after the first session began
//! where there is one, so that what was written between is streamed: a
//! read before the feed is a hole. `--rate` is 1 a call a second unless
//! given. The path of the recording is printed at the end.

#![forbid(unsafe_code)]

use std::num::NonZeroU32;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use dad_replay::record::{grpc, rpc, Recorder};
use dad_venue::Address;

#[derive(Debug, Default)]
struct Args {
    out: Option<PathBuf>,
    grpc: Option<String>,
    token_env: Option<String>,
    owners: Vec<Address>,
    keys: Vec<Address>,
    programs: Vec<Address>,
    blocks_meta: bool,
    sessions: Option<u32>,
    frames: Option<u64>,
    seconds: Option<u64>,
    rpc: Option<String>,
    keys_file: Option<PathBuf>,
    rate: Option<NonZeroU32>,
}

fn address(s: &str) -> Result<Address, String> {
    s.parse().map_err(|_| format!("{s} is not an address"))
}

fn number<T: std::str::FromStr>(flag: &str, s: &str) -> Result<T, String> {
    s.parse()
        .map_err(|_| format!("{flag} takes a number, not {s}"))
}

fn parse(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut a = Args::default();
    while let Some(flag) = it.next() {
        if flag == "--blocks-meta" {
            a.blocks_meta = true;
            continue;
        }
        let value = it.next().ok_or_else(|| format!("{flag} takes a value"))?;
        match flag.as_str() {
            "--out" => a.out = Some(value.into()),
            "--grpc" => a.grpc = Some(value),
            "--token-env" => a.token_env = Some(value),
            "--owner" => a.owners.push(address(&value)?),
            "--key" => a.keys.push(address(&value)?),
            "--program" => a.programs.push(address(&value)?),
            "--sessions" => a.sessions = Some(number(&flag, &value)?),
            "--frames" => a.frames = Some(number(&flag, &value)?),
            "--seconds" => a.seconds = Some(number(&flag, &value)?),
            "--rpc" => a.rpc = Some(value),
            "--keys" => a.keys_file = Some(value.into()),
            "--rate" => a.rate = Some(number(&flag, &value)?),
            _ => return Err(format!("{flag} is not a flag of this tool")),
        }
    }
    Ok(a)
}

fn run(a: Args) -> Result<PathBuf, String> {
    let out = a.out.ok_or("--out names the folder of the recording")?;
    if a.grpc.is_none() && a.rpc.is_none() {
        return Err("nothing to record: --grpc, --rpc or both".to_string());
    }
    let seed: Vec<Address> = match (&a.rpc, &a.keys_file) {
        (Some(_), Some(file)) => std::fs::read_to_string(file)
            .map_err(|e| format!("{}: {e}", file.display()))?
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(address)
            .collect::<Result<_, _>>()?,
        (Some(_), None) => return Err("--rpc reads the addresses of --keys".to_string()),
        (None, _) => Vec::new(),
    };
    let token = match &a.token_env {
        Some(var) => {
            Some(std::env::var(var).map_err(|_| format!("the variable {var} is not set"))?)
        }
        None => None,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;
    let recorder = Recorder::create(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let opened = Arc::new(tokio::sync::Notify::new());
    let subscription = a.grpc.map(|endpoint| grpc::Subscription {
        endpoint,
        token,
        request: grpc::want(&a.owners, &a.keys, &a.programs, a.blocks_meta),
        sessions: a.sessions,
        frames: a.frames,
        until: a.seconds.map(Duration::from_secs),
        start_timeout: grpc::START_TIMEOUT,
        pause: Duration::from_secs(1),
        opened: Some(opened.clone()),
    });
    let put = recorder.put();
    let outcome: Result<(), String> = runtime.block_on(async move {
        // The stream's error, set before the reads are told it ended.
        let failed = Arc::new(Mutex::new(None::<String>));
        let streaming = subscription.map(|sub| {
            let (put, opened, failed) = (put.clone(), opened.clone(), failed.clone());
            tokio::spawn(async move {
                let done = grpc::record(&sub, &put).await;
                if let Err(e) = &done {
                    *failed.lock().unwrap_or_else(PoisonError::into_inner) = Some(e.clone());
                }
                // Told to the reads in every case: they wait for a first
                // session, which an error or the stream's end may never give.
                opened.notify_one();
                done
            })
        });
        if let Some(url) = &a.rpc {
            if streaming.is_some() {
                opened.notified().await;
                let failed = failed.lock().unwrap_or_else(PoisonError::into_inner).take();
                if let Some(e) = failed {
                    return Err(e);
                }
            }
            let read = async {
                let mut client = rpc::Client::new(url)?;
                let rate = a.rate.unwrap_or(NonZeroU32::MIN);
                rpc::dump(&mut client, &seed, rate, &put).await
            };
            match read.await {
                Ok(calls) => eprintln!("{} keys read in {calls} calls", seed.len()),
                Err(e) => {
                    // The stream holds a writer's end too: it is ended, so
                    // that the recording can be finished.
                    if let Some(streaming) = streaming {
                        streaming.abort();
                        let _ = streaming.await;
                    }
                    return Err(e);
                }
            }
        }
        if let Some(streaming) = streaming {
            let done = streaming.await.map_err(|e| e.to_string())??;
            eprintln!("{} sessions, {} frames", done.sessions, done.frames);
        }
        Ok(())
    });
    // Every task that could hold a writer's end goes with the runtime.
    drop(runtime);
    let path = recorder.finish().map_err(|e| e.to_string())?;
    outcome.map(|()| path)
}

fn main() -> ExitCode {
    match parse(std::env::args().skip(1)).and_then(run) {
        Ok(path) => {
            println!("{}", path.display());
            ExitCode::SUCCESS
        }
        Err(why) => {
            eprintln!("dad-router-record: {why}");
            ExitCode::FAILURE
        }
    }
}
