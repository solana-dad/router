//! `dad-router-census`: what a recording's feed would leave in a store
//! that forgets nothing, and how fast it brings addresses never seen.
//!
//! ```text
//! dad-router-census <recording.dadrec | -> [--window-s <n>]
//! zstd -dc <recording.dadrec.zst> | dad-router-census -
//! ```
//!
//! It reads a recording as it streams, record by record, and holds
//! nothing of it but one entry an address (its owner and its length):
//! a recording of hours is many times the memory its census takes. Of
//! each frame of a stream it decodes the published Yellowstone types,
//! and of an account's write it keeps the latest. It prints:
//!
//! - **the census** (`store-census`): the addresses written, then by
//!   owner the accounts and their bytes as last written, and by length the
//!   accounts, most first; then the line `mix` of every length and its
//!   count, as the perf workspace's memory run takes it
//!   (`DAD_PERF_MIX`, `perf/tests/router_memory.rs`);
//! - **the addresses never seen before** (`new-addresses`), a second, by
//!   window of the recording's time (`--window-s`, 600 by default): its
//!   first windows count what a store that started with the recording
//!   meets for the first time, its last what a warm one still does, the
//!   rate a store at its limit turns over at, and one with no limit grows
//!   by.
//!
//! A recording is the bytes `DADREC01`, then records, each a byte of its
//! kind, its length as a `u32` and its body (`dad_source_replay::format`).
//! A frame's body is its time in microseconds (`u64`), its session
//! (`u16`) and the message's bytes (a `u32` length, then the bytes). What
//! is not a frame is skipped, the events a tape wrote among them: this
//! counts what a provider sent. A cut recording, ended in a record's head
//! or in its body, is counted to where it is cut, and says so; a read
//! that fails otherwise is an error, and nothing is printed.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashMap};
use std::fs::File;
use std::io::{self, BufReader, Read};
use std::process::ExitCode;

use dad_venue::Address;
use yellowstone_grpc_proto::geyser::subscribe_update::UpdateOneof;
use yellowstone_grpc_proto::geyser::SubscribeUpdate;
use yellowstone_grpc_proto::prost::Message;

const MAGIC: [u8; 8] = *b"DADREC01";
const FRAME: u8 = 2;
const END: u8 = 255;
/// The most bytes a record of a recording may be: past it the file is
/// not read as one.
const RECORD_MOST: usize = 1 << 30;

/// **What a recording brought**: the latest of each address, the owners
/// numbered in the order they came, and the addresses never seen before
/// by window.
#[derive(Debug, Default)]
struct Census {
    /// An address: its owner's number and its length, as last written.
    held: HashMap<[u8; 32], (u32, u32)>,
    owners: Vec<[u8; 32]>,
    owner_of: HashMap<[u8; 32], u32>,
    /// By window of the recording's time: addresses new in it, writes.
    windows: BTreeMap<u64, (u64, u64)>,
    window_us: u64,
    frames: u64,
    writes: u64,
    undecoded: u64,
    /// Where the file was cut, if it was.
    cut: Option<u64>,
    first_us: Option<u64>,
    last_us: u64,
}

impl Census {
    fn new(window_s: u64) -> Census {
        Census {
            window_us: window_s.max(1) * 1_000_000,
            ..Census::default()
        }
    }

    /// One frame of a stream, at `at_us`.
    fn frame(&mut self, at_us: u64, message: &[u8]) {
        self.frames += 1;
        let Ok(update) = SubscribeUpdate::decode(message) else {
            self.undecoded += 1;
            return;
        };
        let Some(UpdateOneof::Account(write)) = update.update_oneof else {
            return;
        };
        let Some(info) = write.account else {
            self.undecoded += 1;
            return;
        };
        let (Ok(key), Ok(owner)) = (
            <[u8; 32]>::try_from(info.pubkey.as_slice()),
            <[u8; 32]>::try_from(info.owner.as_slice()),
        ) else {
            self.undecoded += 1;
            return;
        };
        self.writes += 1;
        let first = *self.first_us.get_or_insert(at_us);
        self.last_us = self.last_us.max(at_us);
        let window = at_us.saturating_sub(first) / self.window_us;
        let next = self.owners.len() as u32;
        let owner = *self.owner_of.entry(owner).or_insert(next);
        if owner == next {
            self.owners
                .push(info.owner.as_slice().try_into().unwrap_or([0; 32]));
        }
        let len = u32::try_from(info.data.len()).unwrap_or(u32::MAX);
        let new = self.held.insert(key, (owner, len)).is_none();
        let w = self.windows.entry(window).or_default();
        w.0 += u64::from(new);
        w.1 += 1;
    }

    /// The census's lines.
    fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        let span_s = self.last_us.saturating_sub(self.first_us.unwrap_or(0)) as f64 / 1e6;
        out.push(format!(
            "frames {}, account writes {}, frames not read {}, over {:.0} s{}",
            self.frames,
            self.writes,
            self.undecoded,
            span_s,
            self.cut
                .map(|at| format!(", the file cut at byte {at}"))
                .unwrap_or_default()
        ));
        let bytes: u64 = self.held.values().map(|(_, len)| u64::from(*len)).sum();
        out.push(format!("accounts {}, bytes {bytes}", self.held.len()));
        let mut by_owner = vec![(0u64, 0u64); self.owners.len()];
        let mut by_len: HashMap<u32, u64> = HashMap::new();
        for (owner, len) in self.held.values() {
            let o = &mut by_owner[*owner as usize];
            o.0 += 1;
            o.1 += u64::from(*len);
            *by_len.entry(*len).or_default() += 1;
        }
        out.push("owner\taccounts\tbytes".to_string());
        let mut owners: Vec<(usize, (u64, u64))> = by_owner.into_iter().enumerate().collect();
        owners.sort_by(|a, b| b.1 .0.cmp(&a.1 .0).then(a.0.cmp(&b.0)));
        for (n, (accounts, bytes)) in owners {
            out.push(format!(
                "{}\t{accounts}\t{bytes}",
                Address::new_from_array(self.owners[n])
            ));
        }
        out.push("length\taccounts".to_string());
        let mut lens: Vec<(u32, u64)> = by_len.into_iter().collect();
        lens.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        for (len, accounts) in &lens {
            out.push(format!("{len}\t{accounts}"));
        }
        // Every length, 0 among them: an account of no bytes is a row a
        // store holds.
        let mix: Vec<String> = lens
            .iter()
            .map(|(len, accounts)| format!("{len}:{accounts}"))
            .collect();
        out.push(format!("mix {}", mix.join(",")));
        out.push("window\tfrom_s\tnew_addresses\tnew_a_second\twrites_a_second".to_string());
        let window_s = self.window_us as f64 / 1e6;
        for (window, (new, writes)) in &self.windows {
            // The last window is as long as the recording's time in it.
            let from = *window as f64 * window_s;
            let length = (span_s - from).clamp(1.0, window_s);
            out.push(format!(
                "{window}\t{from:.0}\t{new}\t{:.1}\t{:.1}",
                *new as f64 / length,
                *writes as f64 / length
            ));
        }
        out
    }
}

/// Fills `buf` from `r`: `Ok(false)` where `r` ended before the first
/// byte, an error where it ended after.
fn fill(r: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    let mut at = 0;
    while at < buf.len() {
        match r.read(&mut buf[at..]) {
            Ok(0) if at == 0 => return Ok(false),
            Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(n) => at += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

/// Whether a read filled its buffer: `false` where the file ended first,
/// before the first byte or after it, which is a cut; any other error of
/// the read is an error, named with the byte `at` of the record it was
/// reading, and never counted as a cut.
fn whole(read: io::Result<bool>, at: u64) -> Result<bool, String> {
    match read {
        Ok(filled) => Ok(filled),
        Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(false),
        Err(e) => Err(format!("the record at byte {at} does not read: {e}")),
    }
}

/// **The census of the recording `r` streams.**
fn count(r: &mut impl Read, window_s: u64) -> Result<Census, String> {
    let mut census = Census::new(window_s);
    let mut magic = [0u8; 8];
    if !whole(fill(r, &mut magic), 0)? || magic != MAGIC {
        return Err("not a recording: it does not begin with DADREC01".to_string());
    }
    let mut at = MAGIC.len() as u64;
    let mut body = Vec::new();
    loop {
        let mut head = [0u8; 5];
        if !whole(fill(r, &mut head), at)? {
            census.cut = Some(at);
            return Ok(census);
        }
        let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
        if len > RECORD_MOST {
            return Err(format!(
                "a record of {len} bytes at byte {at}: not a recording"
            ));
        }
        body.resize(len, 0);
        if len > 0 && !whole(fill(r, &mut body), at)? {
            census.cut = Some(at);
            return Ok(census);
        }
        at += 5 + len as u64;
        match head[0] {
            END => return Ok(census),
            FRAME => {
                if let Some((at_us, message)) = frame_of(&body) {
                    census.frame(at_us, message);
                } else {
                    census.undecoded += 1;
                }
            }
            _ => {}
        }
    }
}

/// A frame's time and message, from its body.
fn frame_of(body: &[u8]) -> Option<(u64, &[u8])> {
    let at_us = u64::from_le_bytes(body.get(..8)?.try_into().ok()?);
    let len = u32::from_le_bytes(body.get(10..14)?.try_into().ok()?) as usize;
    let message = body.get(14..14 + len)?;
    (14 + len == body.len()).then_some((at_us, message))
}

fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let mut path = None;
    let mut window_s = 600u64;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--window-s" => {
                window_s = args
                    .next()
                    .and_then(|v| v.parse().ok())
                    .filter(|s| *s > 0)
                    .ok_or("--window-s takes a number of seconds above zero")?;
            }
            _ if path.is_none() => path = Some(arg),
            other => return Err(format!("`{other}` is not an option")),
        }
    }
    let path = path.ok_or("a recording to read, or - for standard input")?;
    let census = if path == "-" {
        count(
            &mut BufReader::with_capacity(1 << 20, io::stdin().lock()),
            window_s,
        )?
    } else {
        let file = File::open(&path).map_err(|e| format!("{path}: {e}"))?;
        count(&mut BufReader::with_capacity(1 << 20, file), window_s)?
    };
    for line in census.lines() {
        println!("{line}");
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("dad-router-census: {why}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yellowstone_grpc_proto::geyser::{
        SubscribeUpdateAccount, SubscribeUpdateAccountInfo, SubscribeUpdatePing,
    };

    /// A frame's record: its kind, length and body.
    fn record(kind: u8, body: &[u8]) -> Vec<u8> {
        let mut r = vec![kind];
        r.extend_from_slice(&(body.len() as u32).to_le_bytes());
        r.extend_from_slice(body);
        r
    }

    fn frame(at_us: u64, message: &[u8]) -> Vec<u8> {
        let mut body = at_us.to_le_bytes().to_vec();
        body.extend_from_slice(&1u16.to_le_bytes());
        body.extend_from_slice(&(message.len() as u32).to_le_bytes());
        body.extend_from_slice(message);
        record(FRAME, &body)
    }

    fn write(key: u8, owner: u8, len: usize, slot: u64) -> Vec<u8> {
        SubscribeUpdate {
            update_oneof: Some(UpdateOneof::Account(SubscribeUpdateAccount {
                account: Some(SubscribeUpdateAccountInfo {
                    pubkey: vec![key; 32],
                    lamports: 1,
                    owner: vec![owner; 32],
                    data: vec![0; len],
                    ..Default::default()
                }),
                slot,
                ..Default::default()
            })),
            ..Default::default()
        }
        .encode_to_vec()
    }

    /// A made-up recording: three addresses of two owners written, one
    /// written again at another length a window later, a ping, a record
    /// of another kind, the end.
    fn made_up() -> Vec<u8> {
        let mut file = MAGIC.to_vec();
        file.extend(record(1, &[0; 4]));
        file.extend(frame(0, &write(1, 9, 165, 10)));
        file.extend(frame(1_000, &write(2, 9, 300, 10)));
        let ping = SubscribeUpdate {
            update_oneof: Some(UpdateOneof::Ping(SubscribeUpdatePing {})),
            ..Default::default()
        };
        file.extend(frame(2_000, &ping.encode_to_vec()));
        file.extend(record(5, &[7; 12]));
        file.extend(frame(2_000_000, &write(3, 8, 165, 11)));
        file.extend(frame(2_500_000, &write(1, 9, 170, 12)));
        file.extend(record(END, &5u64.to_le_bytes()));
        file
    }

    /// **The latest of each address, by owner and by length; the new
    /// ones by window.** Red: a write again counted as an address never
    /// seen (two windows of two new addresses), or its first length kept.
    #[test]
    fn the_census_holds_the_latest_of_each_address_and_counts_the_new_by_window() {
        let census = count(&mut made_up().as_slice(), 1).unwrap();
        assert_eq!((census.frames, census.writes, census.undecoded), (5, 4, 0));
        assert_eq!(census.cut, None);
        let lines = census.lines();
        assert!(
            lines.contains(&"accounts 3, bytes 635".to_string()),
            "{lines:?}"
        );
        let owner9 = Address::new_from_array([9; 32]).to_string();
        assert!(lines.contains(&format!("{owner9}\t2\t470")), "{lines:?}");
        assert!(
            lines.contains(&"mix 165:1,170:1,300:1".to_string()),
            "{lines:?}"
        );
        let windows: Vec<(u64, u64)> = census.windows.values().copied().collect();
        assert_eq!(windows, vec![(2, 2), (1, 2)]);
    }

    /// A file cut short is counted to its cut, and says where: cut in a
    /// record's body, in a record's head, and between two records. A file
    /// that is no recording is refused.
    ///
    /// Red: a cut body read as an error; a cut head read as an error.
    #[test]
    fn a_cut_file_is_counted_to_its_cut_and_another_file_refused() {
        let file = made_up();
        // The last frame, and the end record after it: 5 and 8 bytes.
        let end = file.len() - 13;
        let last = end - frame(0, &write(1, 9, 170, 12)).len();
        for (cut, writes, at) in [
            // In the last frame's head, two bytes of five: not counted.
            (last + 2, 3, last),
            // In its body.
            (end - 20, 3, last),
            // After it, in the end record's head.
            (end + 2, 4, end),
            // Between two records, with no end record.
            (end, 4, end),
        ] {
            let census = count(&mut &file[..cut], 600).unwrap();
            assert_eq!(
                (census.writes, census.cut),
                (writes, Some(at as u64)),
                "cut at {cut}"
            );
        }
        assert!(count(&mut &b"DADSNAP1 something"[..], 600).is_err());
        assert!(count(&mut &b""[..], 600).is_err());
    }

    /// A reader that gives `bytes`, then fails as a disk does.
    struct Failing<'a>(&'a [u8]);

    impl Read for Failing<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.0.is_empty() {
                return Err(io::Error::other("the disk does not answer"));
            }
            let n = self.0.read(buf)?;
            Ok(n)
        }
    }

    /// **A read that fails is an error, not a cut**: nothing is counted
    /// of a recording whose read failed, in a record's head or in its body,
    /// and the error says where and why.
    ///
    /// Red: any failed read counted as a cut (a census of part of the
    /// recording, with status 0).
    #[test]
    fn a_read_that_fails_is_an_error_and_not_a_cut() {
        let file = made_up();
        let end = file.len() - 13;
        let last = end - frame(0, &write(1, 9, 170, 12)).len();
        for stop in [last, last + 2, end - 20, 3] {
            let why = count(&mut Failing(&file[..stop]), 600).unwrap_err();
            assert!(why.contains("the disk does not answer"), "{stop}: {why}");
        }
    }

    /// **An account of no bytes is in the mix**, at length 0: a store
    /// holds its row.
    ///
    /// Red: lengths of 0 left out of the line.
    #[test]
    fn an_account_of_no_bytes_is_in_the_mix() {
        let mut file = MAGIC.to_vec();
        file.extend(frame(0, &write(1, 9, 0, 10)));
        file.extend(frame(1, &write(2, 9, 165, 10)));
        file.extend(frame(2, &write(3, 9, 0, 10)));
        file.extend(record(END, &3u64.to_le_bytes()));
        let lines = count(&mut file.as_slice(), 600).unwrap().lines();
        assert!(
            lines.contains(&"accounts 3, bytes 165".to_string()),
            "{lines:?}"
        );
        assert!(lines.contains(&"mix 0:2,165:1".to_string()), "{lines:?}");
    }
}
