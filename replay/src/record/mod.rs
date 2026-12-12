//! **The recorder**: a provider's frames and answers, written as they
//! came. A stream's messages are kept as their bytes and a call's answer
//! as its status, headers and body; nothing is decoded but to answer a
//! ping, with the published types. What a provider is asked is the
//! caller's: an endpoint, a token read from the environment, a request.
//! An endpoint's address is never written, as it may hold a key.

pub mod grpc;
pub mod http;
pub mod raw;
pub mod rpc;

use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};
use std::time::Instant;

use dad_source_replay::{Header, Record, Writer};

/// Where the recorder's tasks put what came: a writer of its own, on a
/// thread of its own, takes the records in the order they are put.
#[derive(Debug, Clone)]
pub struct Put {
    tx: mpsc::Sender<Record>,
    started: Instant,
}

impl Put {
    /// Microseconds since the recording began.
    pub fn at_us(&self) -> u64 {
        u64::try_from(self.started.elapsed().as_micros()).unwrap_or(u64::MAX)
    }

    /// Puts `r` after what was put before it. A writer that failed takes
    /// nothing more, and its recording says why when it is finished.
    pub fn put(&self, r: Record) {
        let _ = self.tx.send(r);
    }
}

/// A recording being made.
#[derive(Debug)]
pub struct Recorder {
    put: Put,
    writing: JoinHandle<io::Result<PathBuf>>,
}

impl Recorder {
    /// A recording in `dir`, of raw frames and answers: its header says no
    /// ability, as its frames say what they say.
    pub fn create(dir: &Path) -> io::Result<Recorder> {
        let mut w = Writer::create(dir, &Header::default())?;
        let (tx, rx) = mpsc::channel::<Record>();
        let writing = thread::spawn(move || {
            for r in rx {
                w.put(&r)?;
            }
            w.finish()
        });
        Ok(Recorder {
            put: Put {
                tx,
                started: Instant::now(),
            },
            writing,
        })
    }

    /// Where to put records; every copy is dropped before [`Recorder::finish`].
    pub fn put(&self) -> Put {
        self.put.clone()
    }

    /// Writes what was put and names the file by its hash: its path.
    pub fn finish(self) -> io::Result<PathBuf> {
        drop(self.put);
        self.writing
            .join()
            .map_err(|_| io::Error::other("the recording's writer panicked"))?
    }
}
