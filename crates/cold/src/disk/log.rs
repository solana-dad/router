//! **The logs**: what was noted and forgotten since the base, appended a
//! record at a time, and read back at the open.
//!
//! A log is `log.<n>`, its number written in twenty digits so that the
//! names sort as the numbers do. Notes go to the newest, which is closed
//! past [`LOG_BYTES`](super::LOG_BYTES) for the next; a merge folds the
//! older ones into the base, which says the last it holds. A record is
//! written with one call, so that a process killed mid-write leaves at
//! most that record torn: the open reads every log up to its first record
//! that does not read, and cuts the file there. A write that fails
//! part-way (a full disk) is cut back at once to the last whole record,
//! so that what is appended next follows it; where the cut fails too, the
//! caller starts a new log.

use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, Read, Write};
use std::path::{Path, PathBuf};

use super::record::{self, Said};

const PREFIX: &str = "log.";

/// The path of log `n` in `dir`.
pub(crate) fn path(dir: &Path, n: u64) -> PathBuf {
    dir.join(format!("{PREFIX}{n:020}"))
}

/// **The numbers of the logs in `dir`**, in order.
pub(crate) fn numbers(dir: &Path) -> io::Result<Vec<u64>> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        let name = entry?.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if let Some(n) = name
            .strip_prefix(PREFIX)
            .filter(|digits| digits.len() == 20)
            .and_then(|digits| digits.parse::<u64>().ok())
        {
            out.push(n);
        }
    }
    out.sort_unstable();
    Ok(out)
}

/// **The log notes are appended to.**
pub(crate) struct Log {
    file: File,
    pub n: u64,
    /// Its length, as written.
    pub bytes: u64,
    /// A test's fault: the next write puts this many bytes, then fails.
    #[cfg(test)]
    pub fail_after: Option<usize>,
}

impl Log {
    /// Log `n` of `dir`, made where it is not, appended to where it is.
    pub fn open(dir: &Path, n: u64) -> io::Result<Log> {
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(path(dir, n))?;
        let bytes = file.metadata()?.len();
        Ok(Log {
            file,
            n,
            bytes,
            #[cfg(test)]
            fail_after: None,
        })
    }

    fn write(&mut self, buf: &[u8]) -> io::Result<()> {
        #[cfg(test)]
        if let Some(put) = self.fail_after.take() {
            self.file.write_all(&buf[..put.min(buf.len())])?;
            return Err(io::Error::other("a write that failed part-way"));
        }
        self.file.write_all(buf)
    }

    /// **Appends one record of `payload`**, with one call. Where the write
    /// fails, the file is cut back to its last whole record, and the error
    /// says whether that held.
    pub fn append(&mut self, payload: &[u8], buf: &mut Vec<u8>) -> Result<(), Unwritten> {
        buf.clear();
        record::frame(payload, buf);
        match self.write(buf) {
            Ok(()) => {
                self.bytes += buf.len() as u64;
                Ok(())
            }
            Err(_) => Err(match self.file.set_len(self.bytes) {
                Ok(()) => Unwritten::CutBack,
                Err(_) => Unwritten::Broken,
            }),
        }
    }

    /// Its bytes synced to the disk.
    pub fn sync(&self) -> io::Result<()> {
        self.file.sync_data()
    }
}

/// **A record that was not written**: the log cut back to its last whole
/// record and still appended to, or not whole any more, a new log needed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Unwritten {
    CutBack,
    Broken,
}

/// **What a log reads as**: its records, and whether its end was torn
/// (bytes after the last record that read).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct Replayed {
    pub records: u64,
    pub torn: bool,
    /// The bytes of its whole records.
    pub whole: u64,
}

/// **Reads log `n` of `dir`** to its first record that does not read,
/// each handed to `each` in order, streamed (a buffer of 1 MiB, never the
/// file whole); with `cut`, the file is cut there, so that what is
/// appended next follows the last whole record.
pub(crate) fn replay(
    dir: &Path,
    n: u64,
    cut: bool,
    mut each: impl FnMut(Said),
) -> io::Result<Replayed> {
    let path = path(dir, n);
    let file = File::open(&path)?;
    let len = file.metadata()?.len();
    let mut reader = BufReader::with_capacity(READER, file);
    let mut out = Replayed::default();
    let mut buf = Vec::new();
    let mut head = [0u8; record::HEAD];
    loop {
        if out.whole == len {
            break;
        }
        let said = (|| {
            reader.read_exact(&mut head).ok()?;
            let size = u32::from_le_bytes(head[..4].try_into().ok()?) as usize;
            if size > record::MOST {
                return None;
            }
            buf.clear();
            buf.extend_from_slice(&head);
            buf.resize(record::HEAD + size, 0);
            reader.read_exact(&mut buf[record::HEAD..]).ok()?;
            let (bytes, _) = record::next(&buf, 0)?;
            record::read(bytes)
        })();
        let Some(said) = said else {
            out.torn = true;
            break;
        };
        out.whole += buf.len() as u64;
        out.records += 1;
        each(said);
    }
    if out.torn && cut {
        let file = OpenOptions::new().write(true).open(&path)?;
        file.set_len(out.whole)?;
        file.sync_all()?;
    }
    Ok(out)
}

/// What a replay's reader holds.
pub(crate) const READER: usize = 1 << 20;
