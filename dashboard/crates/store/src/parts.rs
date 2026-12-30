//! **Parts**: the rows of a stretch of time, all tables together, closed. A
//! part is in memory until it is in files.
//!
//! ```text
//! <folder>/lock                       held while a dashboard uses the folder
//! <folder>/writing/                   a part not yet whole
//! <folder>/rows/<first>-<last>/       a part: the numbers it covers
//!     part.json                       its tables, and where each router's stream was
//!     quotes.parquet …                a file for each table with rows
//! ```
//!
//! A part appears whole or not at all: it is written beside, then renamed.
//! Its rows and the place of each router's stream are one part, so what a
//! dashboard that died had not written is asked of the router again, and
//! what it had written is not.

use std::collections::BTreeMap;
use std::fs::{self, File, TryLockError};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

use dash_model::table::Table;
use datafusion::arrow::array::RecordBatch;
use datafusion::arrow::datatypes::SchemaRef;
use datafusion::parquet::arrow::arrow_reader::ParquetRecordBatchReaderBuilder;
use datafusion::parquet::arrow::ArrowWriter;
use datafusion::parquet::basic::Compression;
use datafusion::parquet::file::properties::WriterProperties;
use serde::{Deserialize, Serialize};

use crate::rows::{bytes, fit};

/// The last event taken of each router: its run, and its number there.
pub(crate) type Cursors = BTreeMap<String, (String, u64)>;

/// What a part has of a table.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Span {
    pub table: Table,
    pub rows: u64,
    /// The first and the last `at`, Unix microseconds.
    pub from: i64,
    pub to: i64,
}

#[derive(Clone)]
pub(crate) struct Part {
    /// The numbers it covers: one, until parts are made one.
    pub first: u64,
    pub last: u64,
    pub spans: Arc<Vec<Span>>,
    pub cursors: Arc<Cursors>,
    pub memory: Option<Arc<Batches>>,
    pub files: Option<Arc<Files>>,
}

/// A part's rows in memory.
pub(crate) struct Batches {
    pub tables: BTreeMap<String, Vec<RecordBatch>>,
    pub bytes: usize,
}

/// The lock of a store's folder, none once the store has let go of it.
type Lock = Arc<RwLock<Option<File>>>;

/// A part's folder. One that is given up goes with its last reader, or, where
/// that one outlives the store, stays: another store may have it by then, and
/// holds it to its own ceiling.
pub(crate) struct Files {
    pub folder: PathBuf,
    pub bytes: u64,
    gone: AtomicBool,
    lock: Lock,
}

impl Files {
    pub fn give_up(&self) {
        self.gone.store(true, Ordering::Relaxed);
    }

    pub fn table(&self, name: &str) -> PathBuf {
        self.folder.join(format!("{name}.parquet"))
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        if self.gone.load(Ordering::Relaxed) {
            // Held until they are gone: no store opens the folder meanwhile.
            let lock = self.lock.read().unwrap_or_else(PoisonError::into_inner);
            if lock.is_some() {
                let _ = fs::remove_dir_all(&self.folder);
            }
        }
    }
}

/// `part.json`.
#[derive(Serialize, Deserialize)]
struct Page {
    format: u32,
    cursors: Cursors,
    tables: Vec<Span>,
}

const FORMAT: u32 = 1;

impl Part {
    /// A part of the rows `tables` had, in memory.
    pub fn new(number: u64, rows: Vec<(Span, Vec<RecordBatch>)>, cursors: Cursors) -> Part {
        let (mut spans, mut tables) = (Vec::new(), BTreeMap::new());
        for (span, batches) in rows {
            tables.insert(span.table.name.clone(), batches);
            spans.push(span);
        }
        let bytes = tables.values().map(|b| bytes(b)).sum();
        Part {
            first: number,
            last: number,
            spans: Arc::new(spans),
            cursors: Arc::new(cursors),
            memory: Some(Arc::new(Batches { tables, bytes })),
            files: None,
        }
    }

    pub fn rows(&self) -> u64 {
        self.spans.iter().map(|s| s.rows).sum()
    }

    pub fn memory_bytes(&self) -> usize {
        self.memory.as_ref().map_or(0, |m| m.bytes)
    }

    pub fn disk_bytes(&self) -> u64 {
        self.files.as_ref().map_or(0, |f| f.bytes)
    }

    fn name(&self) -> String {
        format!("{:010}-{:010}", self.first, self.last)
    }

    /// Hands `take` the rows of table `name`, from memory or its file.
    fn each(
        &self,
        name: &str,
        mut take: impl FnMut(&RecordBatch) -> Result<(), String>,
    ) -> Result<(), String> {
        if let Some(memory) = &self.memory {
            return match memory.tables.get(name) {
                Some(batches) => batches.iter().try_for_each(take),
                None => Ok(()),
            };
        }
        let Some(files) = &self.files else {
            return Ok(());
        };
        if !self.spans.iter().any(|s| s.table.name == name) {
            return Ok(());
        }
        let said = |e: &dyn std::fmt::Display| format!("{}: {e}", files.table(name).display());
        let file = File::open(files.table(name)).map_err(|e| said(&e))?;
        let rows = ParquetRecordBatchReaderBuilder::try_new(file).and_then(|b| b.build());
        for batch in rows.map_err(|e| said(&e))? {
            take(&batch.map_err(|e| said(&e))?)?;
        }
        Ok(())
    }

    /// **One part of several**, one after another: the same rows, in files
    /// of `folder`. Given up once `closing`: they stay as they are.
    pub fn one(
        folder: &Folder,
        parts: &[Part],
        schemas: &Schemas,
        closing: &AtomicBool,
    ) -> Result<Part, String> {
        let (Some(first), Some(last)) = (parts.first(), parts.last()) else {
            return Err("a part of nothing".to_string());
        };
        let mut spans: BTreeMap<&str, Span> = BTreeMap::new();
        for s in parts.iter().flat_map(|p| p.spans.iter()) {
            spans
                .entry(&s.table.name)
                .and_modify(|have| {
                    have.rows += s.rows;
                    have.from = have.from.min(s.from);
                    have.to = have.to.max(s.to);
                    // The later has every column of the earlier.
                    have.table = s.table.clone();
                })
                .or_insert_with(|| s.clone());
        }
        let mut part = Part {
            first: first.first,
            last: last.last,
            spans: Arc::new(spans.into_values().collect()),
            cursors: last.cursors.clone(),
            memory: None,
            files: None,
        };
        part.files = Some(Arc::new(folder.write(
            &part,
            parts,
            schemas,
            Some(closing),
        )?));
        Ok(part)
    }
}

/// The schema each table has by now.
pub(crate) type Schemas = BTreeMap<String, SchemaRef>;

/// The folder of a store's files, this process's alone.
pub(crate) struct Folder {
    at: PathBuf,
    lock: Lock,
}

impl Drop for Folder {
    /// Said, not left to the file's end: a process being started on another
    /// thread has the file too, until it is its own program.
    fn drop(&mut self) {
        let mut lock = self.lock.write().unwrap_or_else(PoisonError::into_inner);
        if let Some(file) = lock.take() {
            let _ = file.unlock();
        }
    }
}

impl Folder {
    /// Opens the folder, made if it is not there: the parts in it, oldest
    /// first, the number of the next, and what does not read.
    pub fn open(at: &Path) -> Result<(Folder, Vec<Part>, u64, Vec<String>), String> {
        let said = |e: std::io::Error| format!("{}: {e}", at.display());
        let mut make = fs::DirBuilder::new();
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut make, 0o700);
        make.recursive(true).create(at).map_err(said)?;
        let lock = File::create(at.join("lock")).map_err(said)?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(format!(
                    "{}: another dashboard keeps its rows here; give this one a --data of its own",
                    at.display()
                ))
            }
            Err(TryLockError::Error(e)) => return Err(said(e)),
        }
        let folder = Folder {
            at: at.to_path_buf(),
            lock: Arc::new(RwLock::new(Some(lock))),
        };
        let _ = fs::remove_dir_all(folder.at.join("writing"));
        fs::create_dir_all(folder.at.join("rows")).map_err(said)?;

        let mut there: Vec<(u64, u64, PathBuf)> = Vec::new();
        for entry in fs::read_dir(folder.at.join("rows")).map_err(said)? {
            let entry = entry.map_err(said)?;
            let name = entry.file_name();
            let numbers = name.to_str().and_then(|n| n.split_once('-'));
            if let Some((Ok(first), Ok(last))) = numbers.map(|(a, b)| (a.parse(), b.parse())) {
                there.push((first, last, entry.path()));
            }
        }
        let next = there.iter().map(|(_, last, _)| last + 1).max();
        // Of two that cover one number, the wider was made of the other.
        there.sort_unstable_by_key(|(first, last, _)| (*first, std::cmp::Reverse(*last)));
        let (mut parts, mut unread, mut covered) = (Vec::<Part>::new(), Vec::new(), 0);
        for (first, last, path) in there {
            if last <= covered {
                let _ = fs::remove_dir_all(&path);
                continue;
            }
            match read(first, last, &path, &folder.lock) {
                Ok(part) => {
                    covered = last;
                    parts.push(part);
                }
                Err(why) => unread.push(format!("{}: {why}", path.display())),
            }
        }
        Ok((folder, parts, next.unwrap_or(1), unread))
    }

    /// Writes `of`, one after another, as the files of `part`; given up in
    /// the middle once `stop` is set.
    pub fn write(
        &self,
        part: &Part,
        of: &[Part],
        schemas: &Schemas,
        stop: Option<&AtomicBool>,
    ) -> Result<Files, String> {
        let said = |e: &dyn std::fmt::Display| format!("{}: {e}", self.at.display());
        let writing = self.at.join("writing");
        let _ = fs::remove_dir_all(&writing);
        fs::create_dir_all(&writing).map_err(|e| said(&e))?;
        let mut bytes = 0;
        for span in part.spans.iter() {
            let name = &span.table.name;
            let Some(schema) = schemas.get(name) else {
                continue;
            };
            let file = File::create(writing.join(format!("{name}.parquet")));
            let file = file.map_err(|e| said(&e))?;
            // Groups small enough that writing one takes little memory.
            let how = WriterProperties::builder()
                .set_compression(Compression::ZSTD(Default::default()))
                .set_max_row_group_row_count(Some(128 << 10))
                .set_max_row_group_bytes(Some(32 << 20))
                .build();
            let to = ArrowWriter::try_new(&file, schema.clone(), Some(how));
            let mut to = to.map_err(|e| said(&e))?;
            for p in of {
                p.each(name, |b| {
                    if stop.is_some_and(|s| s.load(Ordering::Relaxed)) {
                        return Err("the store is closing".to_string());
                    }
                    to.write(&fit(b, schema)).map_err(|e| said(&e))
                })?;
            }
            to.close().map_err(|e| said(&e))?;
            file.sync_all().map_err(|e| said(&e))?;
            bytes += file.metadata().map_err(|e| said(&e))?.len();
        }
        let page = Page {
            format: FORMAT,
            cursors: Cursors::clone(&part.cursors),
            tables: Vec::clone(&part.spans),
        };
        let page = serde_json::to_vec(&page).map_err(|e| said(&e))?;
        bytes += page.len() as u64;
        fs::write(writing.join("part.json"), page).map_err(|e| said(&e))?;
        let sync = |path: &Path| File::open(path).and_then(|f| f.sync_all());
        sync(&writing.join("part.json")).map_err(|e| said(&e))?;
        let rows = self.at.join("rows");
        let folder = rows.join(part.name());
        fs::rename(&writing, &folder).map_err(|e| said(&e))?;
        sync(&rows).map_err(|e| said(&e))?;
        Ok(Files {
            folder,
            bytes,
            gone: AtomicBool::new(false),
            lock: self.lock.clone(),
        })
    }
}

fn read(first: u64, last: u64, folder: &Path, lock: &Lock) -> Result<Part, String> {
    let page = fs::read(folder.join("part.json")).map_err(|e| e.to_string())?;
    let mut bytes = page.len() as u64;
    let page: Page = serde_json::from_slice(&page).map_err(|e| e.to_string())?;
    if page.format != FORMAT {
        return Err(format!(
            "format {}, and this dashboard {FORMAT}",
            page.format
        ));
    }
    let files = |bytes| Files {
        folder: folder.to_path_buf(),
        bytes,
        gone: AtomicBool::new(false),
        lock: lock.clone(),
    };
    for s in &page.tables {
        s.table.check()?;
        let file = fs::metadata(files(0).table(&s.table.name));
        bytes += file.map_err(|e| format!("{}: {e}", s.table.name))?.len();
    }
    Ok(Part {
        first,
        last,
        spans: Arc::new(page.tables),
        cursors: Arc::new(page.cursors),
        memory: None,
        files: Some(Arc::new(files(bytes))),
    })
}
