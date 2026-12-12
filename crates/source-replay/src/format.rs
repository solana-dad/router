//! **The format of a recording**, and its name.
//!
//! A recording is one file: eight bytes, `DADREC01`, then records, each a
//! byte of its kind, its length as a `u32` and its body, little-endian
//! throughout. The first record is the [`Header`] and the last the end,
//! which counts the records before it; nothing follows the end. A file
//! that stops anywhere before it is cut, and refused.
//!
//! Two families of records:
//!
//! - **as the provider sent them**: a stream's frames ([`Frame`], each
//!   message's bytes as they came, with its session), what the client
//!   sent on it ([`Record::Asked`]: the subscription, its pings), the
//!   sessions' starts and ends ([`SessionMark`], an end the recorder made
//!   itself told from the provider's), and calls with their answers
//!   ([`Exchange`]: a request's body and the answer's status, headers and
//!   body). The recorder writes these and decodes none of them; the
//!   loopback doubles serve them back;
//! - **as the router reads them**: the events a feed pushed ([`Record::Event`])
//!   and the accounts read before or beside it ([`Record::Seed`]). A test
//!   writes these, or a [`Tape`](crate::Tape) takes them from a feed; the
//!   player plays them.
//!
//! Every record carries the time it came at, in microseconds from the
//! recording's start.
//!
//! **Named by its hash.** A recording's name is the SHA-256 of the
//! SHA-256s of its 1 MiB blocks, in order (the last one shorter), in
//! lower-case hex, and its file is `<name>.dadrec`: a file whose bytes are
//! not its name's is refused, so a corpus is what its name says. Its
//! **content** is a second hash, of its records without their times: a
//! recording of a replay has the content of what was played.
//!
//! A recording is read once, when it is opened, and held in memory: what
//! is played is what was checked, whatever becomes of its file after.

use std::fmt;
use std::fs::{self, File};
use std::io::{self, BufWriter, Write as _};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use dad_source::{Abilities, Event, Read};
use dad_wire::pda::sha256v;

use crate::codec::{self, Bad, Put, Take};

/// The first bytes of every recording.
pub const MAGIC: [u8; 8] = *b"DADREC01";
/// The blocks a name is hashed in.
pub const BLOCK: usize = 1 << 20;
/// A recording's file is its name with this extension.
pub const EXTENSION: &str = "dadrec";

const HEADER: u8 = 1;
const FRAME: u8 = 2;
const SESSION: u8 = 3;
const EXCHANGE: u8 = 4;
const EVENT: u8 = 5;
const SEED: u8 = 6;
const ASKED: u8 = 7;
const END: u8 = 255;

/// What a recording says of itself.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Header {
    /// What the played provider says it can do: the feed's and the
    /// reader's abilities alike. A recording of raw frames leaves it at
    /// the baseline: its frames say what they say.
    pub abilities: Abilities,
}

/// A message of a stream, as it came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub at_us: u64,
    /// The session it came in.
    pub session: u16,
    pub bytes: Vec<u8>,
}

/// A session of a stream began, or ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionMark {
    pub at_us: u64,
    pub session: u16,
    /// `None`: it began. Else how it ended.
    pub ended: Option<Ending>,
}

/// How a session ended: the stream's status code (`0` a clean end) and
/// its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ending {
    pub code: u32,
    pub message: String,
    /// The recorder ended it itself, as it stopped or found the stream
    /// silent: the provider did not, and was still streaming. A double
    /// keeps such a session open, silent.
    pub recorder: bool,
}

/// A call and its answer, as they went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Exchange {
    pub at_us: u64,
    /// How long the answer took.
    pub took_us: u64,
    /// What was called: `jsonrpc` for a JSON-RPC body, else the method's
    /// path.
    pub call: String,
    pub request: Vec<u8>,
    /// The answer's status: an HTTP status, or a gRPC code.
    pub status: u32,
    /// The answer's headers, lower-case names, in their order.
    pub headers: Vec<(String, String)>,
    pub response: Vec<u8>,
}

/// One record of a recording, the header and the end aside.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Record {
    Frame(Frame),
    /// A message the client sent on a stream, as it went: the first of a
    /// session is its subscription.
    Asked(Frame),
    Session(SessionMark),
    Exchange(Exchange),
    /// An event a feed pushed.
    Event {
        at_us: u64,
        event: Event,
    },
    /// An account read beside the feed, with the slot of its read.
    Seed {
        at_us: u64,
        read: Read,
    },
}

impl Record {
    /// The time it came at.
    pub fn at_us(&self) -> u64 {
        match self {
            Record::Frame(f) | Record::Asked(f) => f.at_us,
            Record::Session(s) => s.at_us,
            Record::Exchange(x) => x.at_us,
            Record::Event { at_us, .. } | Record::Seed { at_us, .. } => *at_us,
        }
    }

    /// Its kind and body, with every time at `0` where `timeless`.
    fn encode(&self, timeless: bool) -> (u8, Vec<u8>) {
        let time = |t: u64| if timeless { 0 } else { t };
        let mut p = Put::default();
        let kind = match self {
            Record::Frame(f) | Record::Asked(f) => {
                p.u64(time(f.at_us));
                p.u16(f.session);
                p.bytes(&f.bytes);
                if matches!(self, Record::Frame(_)) {
                    FRAME
                } else {
                    ASKED
                }
            }
            Record::Session(s) => {
                p.u64(time(s.at_us));
                p.u16(s.session);
                match &s.ended {
                    None => p.u8(0),
                    Some(e) => {
                        p.u8(if e.recorder { 2 } else { 1 });
                        p.u32(e.code);
                        p.text(&e.message);
                    }
                }
                SESSION
            }
            Record::Exchange(x) => {
                p.u64(time(x.at_us));
                p.u64(time(x.took_us));
                p.text(&x.call);
                p.bytes(&x.request);
                p.u32(x.status);
                p.len(x.headers.len());
                for (name, value) in &x.headers {
                    p.text(name);
                    p.text(value);
                }
                p.bytes(&x.response);
                EXCHANGE
            }
            Record::Event { at_us, event } => {
                p.u64(time(*at_us));
                codec::put_event(&mut p, event);
                EVENT
            }
            Record::Seed { at_us, read } => {
                p.u64(time(*at_us));
                codec::put_read(&mut p, read);
                SEED
            }
        };
        (kind, p.0)
    }

    fn decode(kind: u8, body: &[u8]) -> Result<Record, Bad> {
        let mut t = Take::new(body);
        let record = match kind {
            FRAME => Record::Frame(Frame {
                at_us: t.u64("a frame")?,
                session: t.u16("a frame")?,
                bytes: t.bytes("a frame")?.to_vec(),
            }),
            ASKED => Record::Asked(Frame {
                at_us: t.u64("a message asked")?,
                session: t.u16("a message asked")?,
                bytes: t.bytes("a message asked")?.to_vec(),
            }),
            SESSION => {
                let at_us = t.u64("a session")?;
                let session = t.u16("a session")?;
                let ended = match t.u8("a session")? {
                    0 => None,
                    by @ (1 | 2) => Some(Ending {
                        code: t.u32("a session's end")?,
                        message: t.text("a session's end")?,
                        recorder: by == 2,
                    }),
                    _ => {
                        return Err(Bad {
                            at: 8 + 2,
                            what: "a session's start or end",
                        })
                    }
                };
                Record::Session(SessionMark {
                    at_us,
                    session,
                    ended,
                })
            }
            EXCHANGE => {
                const X: &str = "an exchange";
                let at_us = t.u64(X)?;
                let took_us = t.u64(X)?;
                let call = t.text(X)?;
                let request = t.bytes(X)?.to_vec();
                let status = t.u32(X)?;
                let n = t.len(8, X)?;
                let mut headers = Vec::with_capacity(n);
                for _ in 0..n {
                    headers.push((t.text(X)?, t.text(X)?));
                }
                let response = t.bytes(X)?.to_vec();
                Record::Exchange(Exchange {
                    at_us,
                    took_us,
                    call,
                    request,
                    status,
                    headers,
                    response,
                })
            }
            EVENT => Record::Event {
                at_us: t.u64("an event")?,
                event: codec::take_event(&mut t)?,
            },
            SEED => Record::Seed {
                at_us: t.u64("a seed read")?,
                read: codec::take_read(&mut t)?,
            },
            _ => {
                return Err(Bad {
                    at: 0,
                    what: "a record this format does not know",
                })
            }
        };
        t.end()?;
        Ok(record)
    }
}

/// Why a file is not a recording to play.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Defect {
    /// It does not begin as one.
    NotARecording,
    /// It stops before its end, at this byte.
    Cut { at: u64 },
    /// A record at this byte does not read.
    Bad { at: u64, what: &'static str },
    /// Its name is not the hash of its bytes.
    NotItsName { named: String, hash: String },
    /// Reading it failed.
    Io(String),
}

/// A recording refused, by its file's name, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused {
    pub file: PathBuf,
    pub defect: Defect,
}

impl fmt::Display for Refused {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "the recording {} is refused: ", self.file.display())?;
        match &self.defect {
            Defect::NotARecording => write!(f, "it is not a recording"),
            Defect::Cut { at } => write!(f, "it is cut, at byte {at}, before its end"),
            Defect::Bad { at, what } => write!(f, "{what} does not read, at byte {at}"),
            Defect::NotItsName { named, hash } => {
                write!(f, "it is named {named}, and its bytes hash to {hash}")
            }
            Defect::Io(why) => write!(f, "{why}"),
        }
    }
}

impl std::error::Error for Refused {}

/// The name of `bytes`: the hash of its blocks' hashes.
fn name_of(bytes: &[u8]) -> [u8; 32] {
    let hashes: Vec<u8> = bytes.chunks(BLOCK).flat_map(|b| sha256v(&[b])).collect();
    sha256v(&[&hashes])
}

/// The content's hash, record by record, with no time in it.
#[derive(Debug, Clone)]
struct Content([u8; 32]);

impl Content {
    fn new() -> Content {
        Content(sha256v(&[b"dad-router recording content 1"]))
    }

    fn add(&mut self, record: &Record) {
        let (kind, body) = record.encode(true);
        self.0 = sha256v(&[&self.0, &[kind], &body]);
    }

    fn add_header(&mut self, h: &Header) {
        let mut p = Put::default();
        codec::put_abilities(&mut p, &h.abilities);
        self.0 = sha256v(&[&self.0, &[HEADER], &p.0]);
    }
}

/// Lower-case hex.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

static WRITING: AtomicU64 = AtomicU64::new(0);

/// A recording being written. Its file takes its name when it is
/// finished; dropped before, nothing of it stays.
#[derive(Debug)]
pub struct Writer {
    dir: PathBuf,
    temp: PathBuf,
    file: Option<BufWriter<File>>,
    /// The hashes of the blocks written, and the block being written.
    hashes: Vec<u8>,
    block: Vec<u8>,
    records: u64,
}

impl Writer {
    /// A recording in `dir`, beginning with `header`.
    pub fn create(dir: &Path, header: &Header) -> io::Result<Writer> {
        let n = WRITING.fetch_add(1, Ordering::Relaxed);
        let temp = dir.join(format!(".{}-{n}.writing", std::process::id()));
        let file = BufWriter::new(File::create(&temp)?);
        let mut w = Writer {
            dir: dir.to_path_buf(),
            temp,
            file: Some(file),
            hashes: Vec::new(),
            block: Vec::new(),
            records: 0,
        };
        w.bytes(&MAGIC)?;
        let mut p = Put::default();
        codec::put_abilities(&mut p, &header.abilities);
        w.record(HEADER, &p.0)?;
        Ok(w)
    }

    fn bytes(&mut self, b: &[u8]) -> io::Result<()> {
        let mut rest = b;
        while !rest.is_empty() {
            let room = BLOCK - self.block.len();
            let (now, later) = rest.split_at(room.min(rest.len()));
            self.block.extend_from_slice(now);
            rest = later;
            if self.block.len() == BLOCK {
                self.hashes.extend_from_slice(&sha256v(&[&self.block]));
                self.block.clear();
            }
        }
        self.file
            .as_mut()
            .expect("a writer writes until it is finished")
            .write_all(b)
    }

    fn record(&mut self, kind: u8, body: &[u8]) -> io::Result<()> {
        let len = u32::try_from(body.len())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "a record past 4 GiB"))?;
        self.bytes(&[kind])?;
        self.bytes(&len.to_le_bytes())?;
        self.bytes(body)?;
        self.records += 1;
        Ok(())
    }

    /// Writes `r`, after the records before it.
    pub fn put(&mut self, r: &Record) -> io::Result<()> {
        let (kind, body) = r.encode(false);
        self.record(kind, &body)
    }

    /// Writes the end and names the file by its hash: its path.
    pub fn finish(mut self) -> io::Result<PathBuf> {
        let records = self.records;
        self.record(END, &records.to_le_bytes())?;
        let file = self.file.take().expect("finished once");
        file.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        if !self.block.is_empty() {
            self.hashes.extend_from_slice(&sha256v(&[&self.block]));
        }
        let name = sha256v(&[&self.hashes]);
        let path = self.dir.join(format!("{}.{EXTENSION}", hex(&name)));
        fs::rename(&self.temp, &path)?;
        Ok(path)
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if self.file.take().is_some() {
            let _ = fs::remove_file(&self.temp);
        }
    }
}

/// What a recording holds, counted when it was opened.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Stats {
    /// Every record but the header and the end.
    pub records: u64,
    pub frames: u64,
    /// Messages the client sent.
    pub asked: u64,
    pub sessions: u64,
    pub exchanges: u64,
    pub events: u64,
    pub seeds: u64,
    /// The slot of the first event that has one.
    pub first_slot: Option<u64>,
    /// The lowest slot a seed read was read at.
    pub seed_low: Option<u64>,
}

impl Stats {
    fn count(&mut self, r: &Record) {
        self.records += 1;
        match r {
            Record::Frame(_) => self.frames += 1,
            Record::Asked(_) => self.asked += 1,
            Record::Session(_) => self.sessions += 1,
            Record::Exchange(_) => self.exchanges += 1,
            Record::Event { event, .. } => {
                self.events += 1;
                if self.first_slot.is_none() {
                    self.first_slot = crate::play::slot_of(event);
                }
            }
            Record::Seed { read, .. } => {
                self.seeds += 1;
                self.seed_low = Some(self.seed_low.map_or(read.slot, |low| low.min(read.slot)));
            }
        }
    }
}

/// A recording, opened: whole, what its name says, and held.
#[derive(Debug, Clone)]
pub struct Recording {
    path: PathBuf,
    bytes: Arc<[u8]>,
    /// Where its records begin, after its header.
    first: usize,
    name: [u8; 32],
    content: [u8; 32],
    header: Header,
    stats: Stats,
}

/// One record at `*at` of `bytes`: its kind and body, or, at the end
/// record, the count it states. `*at` moves past it.
fn next<'b>(bytes: &'b [u8], at: &mut usize) -> Result<Result<(u8, &'b [u8]), u64>, Defect> {
    let start = *at;
    let cut = |at: usize| Defect::Cut { at: at as u64 };
    let head = bytes
        .get(start..start + 5)
        .ok_or_else(|| cut(bytes.len()))?;
    let kind = head[0];
    let len = u32::from_le_bytes([head[1], head[2], head[3], head[4]]) as usize;
    let body = bytes
        .get(start + 5..start + 5 + len)
        .ok_or_else(|| cut(bytes.len()))?;
    *at = start + 5 + len;
    if kind == END {
        let count: [u8; 8] = body.try_into().map_err(|_| Defect::Bad {
            at: start as u64,
            what: "the end record",
        })?;
        return Ok(Err(u64::from_le_bytes(count)));
    }
    Ok(Ok((kind, body)))
}

impl Recording {
    /// Opens the recording at `path`: read once and held, every record
    /// read, the end found, and the name checked against the bytes. A
    /// file cut, with a record that does not read, or named otherwise is
    /// refused, by name.
    pub fn open(path: &Path) -> Result<Recording, Refused> {
        let refused = |defect| Refused {
            file: path.to_path_buf(),
            defect,
        };
        let bytes: Arc<[u8]> = fs::read(path)
            .map_err(|e| refused(Defect::Io(e.to_string())))?
            .into();
        if bytes.get(..MAGIC.len()) != Some(&MAGIC[..]) {
            return Err(refused(Defect::NotARecording));
        }
        let mut at = MAGIC.len();
        let bad = |start: usize, b: Bad| Defect::Bad {
            at: (start + 5 + b.at) as u64,
            what: b.what,
        };
        let (header, mut content) = match next(&bytes, &mut at).map_err(refused)? {
            Ok((HEADER, body)) => {
                let mut t = Take::new(body);
                let abilities = codec::take_abilities(&mut t)
                    .and_then(|a| t.end().map(|()| a))
                    .map_err(|b| refused(bad(MAGIC.len(), b)))?;
                let header = Header { abilities };
                let mut content = Content::new();
                content.add_header(&header);
                (header, content)
            }
            _ => {
                return Err(refused(Defect::Bad {
                    at: MAGIC.len() as u64,
                    what: "the header, which is not the first record",
                }))
            }
        };
        let first = at;
        let mut stats = Stats::default();
        loop {
            let start = at;
            match next(&bytes, &mut at).map_err(refused)? {
                Err(count) => {
                    if count != stats.records + 1 {
                        return Err(refused(Defect::Bad {
                            at: start as u64,
                            what: "the end record, which counts other records",
                        }));
                    }
                    break;
                }
                Ok((kind, body)) => {
                    let record = Record::decode(kind, body).map_err(|b| refused(bad(start, b)))?;
                    content.add(&record);
                    stats.count(&record);
                }
            }
        }
        if at != bytes.len() {
            return Err(refused(Defect::Bad {
                at: at as u64,
                what: "bytes after the end record",
            }));
        }
        let name = name_of(&bytes);
        let named = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        if named != format!("{}.{EXTENSION}", hex(&name)) {
            return Err(refused(Defect::NotItsName {
                named,
                hash: hex(&name),
            }));
        }
        Ok(Recording {
            path: path.to_path_buf(),
            bytes,
            first,
            name,
            content: content.0,
            header,
            stats,
        })
    }

    /// The file it was opened from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Its name: the hash of its bytes.
    pub fn name(&self) -> [u8; 32] {
        self.name
    }

    /// The hash of its header and records without their times: equal for
    /// two recordings that hold the same things in the same order.
    pub fn content(&self) -> [u8; 32] {
        self.content
    }

    pub fn header(&self) -> &Header {
        &self.header
    }

    pub fn stats(&self) -> &Stats {
        &self.stats
    }

    /// Its records, in their order, the header and the end aside, from
    /// the bytes read when it was opened.
    pub fn records(&self) -> Records {
        Records {
            bytes: self.bytes.clone(),
            at: self.first,
        }
    }
}

/// A recording's records, in their order.
#[derive(Debug, Clone)]
pub struct Records {
    bytes: Arc<[u8]>,
    at: usize,
}

impl Iterator for Records {
    type Item = Record;

    fn next(&mut self) -> Option<Record> {
        if self.at >= self.bytes.len() {
            return None;
        }
        // Every record read when the recording was opened, from these
        // bytes, which nothing changes: none can fail now.
        match next(&self.bytes, &mut self.at).expect("read when opened") {
            Err(_) => {
                self.at = self.bytes.len();
                None
            }
            Ok((kind, body)) => Some(Record::decode(kind, body).expect("read when opened")),
        }
    }
}
