//! **A query runs in a process of its own**, which the machine holds to a
//! memory and which is killed at the end of its time: whatever a query does,
//! it ends that process alone.
//!
//! The process is this same program, started with [`ASKED`]. It is asked on
//! its input and answers on its output, one query after another, each with
//! the rows that are in no file and the names of the files of the others
//! ([`Moment`]); it ends when its input does. A message is its length in
//! eight bytes, then its bytes.

use std::io::{self, Read, Write};
use std::path::PathBuf;
use std::process::{ExitCode, Stdio};
use std::sync::{mpsc, Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use dash_model::query::Ask;
use dash_store::{stopped, threads, Engine, Moment, Store};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::http::to_read;
use crate::settings::Settings;
use crate::write::{write, Format};

/// The argument that makes the program a process of queries.
pub(crate) const ASKED: &str = "--queries";

/// The queries that run at once, each in its process: a viewer has one at
/// most, so that one who asks a lot leaves the other to the rest.
const TURNS: usize = 2;

/// The most bytes of why a query has no answer: an error repeats what the
/// query says, and a query can make its own as long as it likes.
const WHY: usize = 4_000;

/// Said of an answer there is no room for.
const UNREAD: &str = "the answers that wait to be read take all the memory they may: ask again \
                      in a while";

/// An answer of `bytes`, in the KiB it is counted in.
fn kib(bytes: usize) -> u32 {
    u32::try_from(bytes >> 10).unwrap_or(u32::MAX - 1) + 1
}

/// What a process is asked.
#[derive(Serialize, Deserialize)]
struct Asked {
    ask: Ask,
    format: Format,
    /// The most bytes of the answer.
    most: usize,
}

/// What it says before the bytes of its answer.
#[derive(Serialize, Deserialize)]
struct Said {
    /// Why there are none.
    why: Option<String>,
    /// The tables it read.
    tables: Vec<String>,
    /// It keeps too much of the memory it may have to be asked again.
    full: bool,
}

/// **An answer to be sent**, which is counted until it is dropped.
pub(crate) struct Written {
    pub bytes: Vec<u8>,
    pub tables: Vec<String>,
    /// [`Store::version`] of them, as the query read them.
    pub version: u64,
    /// The time it took, without that in which it waited for its turn.
    pub took: Duration,
    pub unread: OwnedSemaphorePermit,
}

/// The processes, started when a query needs one.
pub(crate) struct Workers {
    program: PathBuf,
    /// The most memory of each, and the most cores.
    memory: usize,
    pub cores: usize,
    /// The most time of a query.
    most: Duration,
    idle: Mutex<Vec<Worker>>,
    turns: Arc<Semaphore>,
    /// The bytes answers not yet sent may take, in KiB.
    unread: Arc<Semaphore>,
    /// The most bytes of one.
    answer: usize,
}

struct Worker {
    child: Child,
    asks: ChildStdin,
    says: ChildStdout,
}

impl Workers {
    pub fn new(settings: &Settings) -> Workers {
        let unread = settings.memory / 8;
        Workers {
            program: settings.program.clone(),
            memory: settings.memory / 8 * 3,
            cores: settings.limits.cores,
            most: settings.limits.query,
            idle: Mutex::default(),
            turns: Arc::new(Semaphore::new(TURNS)),
            unread: Arc::new(Semaphore::new(unread >> 10)),
            answer: unread / 2,
        }
    }

    /// **Runs `ask`** on the rows held now, in its turn: its answer is
    /// written after `head`. Dropped before it answers, the query stops.
    pub async fn answer(
        &self,
        store: &Store,
        ask: &Ask,
        format: Format,
        head: Vec<u8>,
    ) -> Result<Written, String> {
        let turn = self.turns.clone().acquire_owned().await;
        let turn = turn.map_err(|e| e.to_string())?;
        let began = Instant::now();
        let asked = Asked {
            ask: ask.clone(),
            format,
            most: self.answer,
        };
        let asked = serde_json::to_vec(&asked).map_err(|e| e.to_string())?;
        // The files stay for as long as the moment is held.
        let moment = store.moment(&ask.sql);
        // One that is dropped here is written to its end, and has its turn
        // until then.
        let written = tokio::task::spawn_blocking(move || (moment.write(), moment, turn));
        let (rows, moment, _turn) = written.await.map_err(|e| e.to_string())?;
        let rows = rows?;
        let mut worker = self.worker()?;
        let said = async {
            worker.ask(&asked).await?;
            worker.ask(&rows).await?;
            let said = worker.says.read_u64_le().await?;
            let mut page = vec![0; said as usize];
            worker.says.read_exact(&mut page).await?;
            let said: Said = serde_json::from_slice(&page)?;
            let length = worker.says.read_u64_le().await? as usize;
            let unread = self.unread.clone();
            let Ok(unread) = unread.try_acquire_many_owned(kib(length)) else {
                return Ok(Err(UNREAD.to_string()));
            };
            let mut bytes = head;
            let from = bytes.len();
            bytes.resize(from + length, 0);
            worker.says.read_exact(&mut bytes[from..]).await?;
            io::Result::Ok(Ok((said, bytes, unread)))
        };
        let (said, bytes, unread) = match tokio::time::timeout(self.most, said).await {
            Err(_) => return Err(stopped(self.most)),
            Ok(Err(_)) => {
                return Err(format!(
                    "the query was more than its process can do, and ended it: a query may take \
                     {} MB, and nest so deep; ask for a shorter range, or less at once",
                    self.memory >> 20
                ))
            }
            Ok(Ok(said)) => said?,
        };
        if !said.full {
            self.idle().push(worker);
        }
        match said.why {
            Some(why) => Err(why),
            None => Ok(Written {
                bytes,
                version: moment.version(&said.tables),
                tables: said.tables,
                took: began.elapsed(),
                unread,
            }),
        }
    }

    /// The room of a copy of an answer of `bytes`, once there is.
    pub async fn room(&self, bytes: usize) -> Result<OwnedSemaphorePermit, String> {
        let room = self.unread.clone().acquire_many_owned(kib(bytes));
        match tokio::time::timeout(to_read(0), room).await {
            Ok(Ok(room)) => Ok(room),
            _ => Err(UNREAD.to_string()),
        }
    }

    fn idle(&self) -> std::sync::MutexGuard<'_, Vec<Worker>> {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// One that waits, or a new one.
    fn worker(&self) -> Result<Worker, String> {
        while let Some(mut worker) = self.idle().pop() {
            if matches!(worker.child.try_wait(), Ok(None)) {
                return Ok(worker);
            }
        }
        let mut command = Command::new(&self.program);
        #[cfg(unix)]
        command.arg0("router-dashboard");
        // It is told nothing of this process: a key may be in its
        // environment.
        let mut child = command
            .arg(ASKED)
            .args([self.memory, self.cores].map(|n| n.to_string()))
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|e| format!("a query's process does not start: {e}"))?;
        match (child.stdin.take(), child.stdout.take()) {
            (Some(asks), Some(says)) => Ok(Worker { child, asks, says }),
            _ => Err("a query's process has no pipes".to_string()),
        }
    }
}

impl Worker {
    async fn ask(&mut self, message: &[u8]) -> io::Result<()> {
        self.asks.write_u64_le(message.len() as u64).await?;
        self.asks.write_all(message).await
    }
}

/// **The process**: `arguments` are the most bytes of memory it may take,
/// and the cores.
pub(crate) fn work(arguments: &[String]) -> ExitCode {
    let numbers: Vec<usize> = arguments.iter().filter_map(|n| n.parse().ok()).collect();
    let [memory, cores] = numbers[..] else {
        eprintln!("{ASKED} is for the dashboard itself");
        return ExitCode::FAILURE;
    };
    match hold(memory).and_then(|()| serve(memory, cores)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("router-dashboard: a query's process: {why}");
            ExitCode::FAILURE
        }
    }
}

/// Holds this process to `memory` bytes: what asks for more ends it.
fn hold(memory: usize) -> Result<(), String> {
    #[cfg(unix)]
    {
        use rustix::process::{setrlimit, Resource, Rlimit};
        let most = |n| Rlimit {
            current: Some(n),
            maximum: Some(n),
        };
        setrlimit(Resource::Data, most(memory as u64)).map_err(|e| e.to_string())?;
        setrlimit(Resource::Core, most(0)).map_err(|e| e.to_string())?;
    }
    // Where the machine's memory ends, it is the first to go; and it has a
    // name of its own in the lists of what runs.
    #[cfg(target_os = "linux")]
    for (what, is) in [("oom_score_adj", "1000"), ("comm", "dashboard-query")] {
        let _ = std::fs::write(format!("/proc/self/{what}"), is);
    }
    Ok(())
}

/// The bytes this process is held to and has: none where it cannot tell.
fn taken() -> usize {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let data = status.lines().find_map(|l| l.strip_prefix("VmData:"));
    let kib = data.and_then(|d| d.trim().trim_end_matches(" kB").parse::<usize>().ok());
    kib.unwrap_or(0) << 10
}

fn message(from: &mut impl Read) -> io::Result<Vec<u8>> {
    let mut length = [0; 8];
    from.read_exact(&mut length)?;
    let mut message = vec![0; u64::from_le_bytes(length) as usize];
    from.read_exact(&mut message)?;
    Ok(message)
}

fn serve(memory: usize, cores: usize) -> Result<(), String> {
    // The rest is for what the engine does not count.
    let engine = Engine::new(memory / 3 * 2, cores)?;
    let threads = threads(cores)?;
    let (ask, asked) = mpsc::channel();
    std::thread::spawn(move || {
        let mut from = io::stdin().lock();
        while let (Ok(asked), Ok(rows)) = (message(&mut from), message(&mut from)) {
            if ask.send((asked, rows)).is_err() {
                break;
            }
        }
        // The dashboard is gone, and a query may be running.
        std::process::exit(0);
    });
    for (asked, rows) in asked {
        let asked: Asked = serde_json::from_slice(&asked).map_err(|e| e.to_string())?;
        let engine = engine.clone();
        let ran = threads.spawn(async move {
            let moment = Moment::read(&rows)?;
            drop(rows);
            let answer = engine.answer(&asked.ask, moment).await?;
            let mut out = Most {
                bytes: Vec::new(),
                most: asked.most,
            };
            let written = write(&answer, asked.format, &mut out);
            if out.bytes.len() > out.most {
                return Err(format!(
                    "the answer is over {} MB: ask for fewer rows or columns, or start the \
                     dashboard with more --memory",
                    out.most >> 20
                ));
            }
            written.map_err(|e| e.to_string())?;
            Ok((out.bytes, answer.tables))
        });
        let ran = threads.block_on(ran);
        let ran = ran.unwrap_or_else(|_| Err("the query broke the engine".to_string()));
        let (why, (bytes, tables)) = match ran {
            Ok(answer) => (None, answer),
            Err(mut why) => {
                if why.len() > WHY {
                    why.truncate(why.floor_char_boundary(WHY));
                    why.push('…');
                }
                (Some(why), Default::default())
            }
        };
        let full = taken() > memory / 2;
        let said = Said { why, tables, full };
        let said = serde_json::to_vec(&said).map_err(|e| e.to_string())?;
        let mut to = io::stdout().lock();
        for message in [&said, &bytes] {
            let sent = to.write_all(&(message.len() as u64).to_le_bytes());
            sent.and_then(|()| to.write_all(message))
                .map_err(|e| e.to_string())?;
        }
        to.flush().map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Bytes, up to a number of them.
struct Most {
    bytes: Vec<u8>,
    most: usize,
}

impl Write for Most {
    fn write(&mut self, more: &[u8]) -> io::Result<usize> {
        if self.bytes.len() > self.most {
            return Err(io::ErrorKind::FileTooLarge.into());
        }
        self.bytes.extend_from_slice(more);
        Ok(more.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
