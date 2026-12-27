//! `/api/live`: a board's queries on one WebSocket, each run again as its
//! tables change.
//!
//! **An open board is to cost next to nothing**, so that a router on the same
//! machine does not notice it:
//!
//! - what several pages ask alike is one query ([`Live`]), run once for all;
//! - it runs again when its tables have something new, and one cut in steps
//!   when the next step is over: until then it draws the same;
//! - all that run again take no more than [`SHARE`] of a core together,
//!   whatever is asked and however many pages are open: they take turns, and
//!   past it all are asked less often. A slow one pays for itself
//!   ([`LONG`]). A page that opens waits for none of this.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use dash_model::board::Range;
use dash_model::query::{Ask, Failed, Say};
use tokio::sync::{broadcast, mpsc, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;
use tokio::time::{sleep, sleep_until, timeout, Instant};

use crate::http::{few, to_read, App, SENT};
use crate::worker::Written;
use crate::write::Format;

/// The least time between two runs of a query.
const LEAST: Duration = Duration::from_millis(250);

/// A range that ends now moves on with nothing new, and a query that failed
/// may not fail again: both run again after this, or after so much of the
/// range as [`MOVED`].
const MOVES: Duration = Duration::from_secs(5);
const MOVED: u64 = 60;

/// One cut in long steps runs again after this, for its last point.
const POINT: Duration = Duration::from_secs(15);

/// The queries that run again have one part in so many of a core, all
/// together.
const SHARE: u32 = 10;

/// What a query takes past this it rests for alone, and the others do not
/// wait: one of 15 s would hold all the boards for minutes. Those that take
/// longer have as much as [`SHARE`] again, all together.
const LONG: Duration = Duration::from_secs(1);

/// The queries a connection keeps open at most.
const OPEN: usize = 100;

/// Said of a query there is no room to keep.
const FULL: &str = "the queries that the open pages keep take all the memory they may: close a \
                    page, or open this one again in a while";

/// **The queries the open pages ask**, by what they ask: each runs for as
/// long as a page has it open.
pub(crate) struct Live {
    all: Mutex<HashMap<String, Weak<Kept>>>,
    /// The turn of one that runs again, first come first served: it is had
    /// while it runs, and as many times longer as [`SHARE`] says.
    again: Arc<Semaphore>,
}

impl Default for Live {
    fn default() -> Live {
        Live {
            all: Mutex::default(),
            again: Arc::new(Semaphore::new(1)),
        }
    }
}

type Last = Result<Written, String>;

/// A query that runs for every page that has it open.
struct Kept {
    app: App,
    key: String,
    told: broadcast::Sender<Arc<Last>>,
    /// A page took the last answer.
    read: Arc<AtomicBool>,
    /// Asks for an answer now.
    now: mpsc::Sender<()>,
    _runs: Running,
}

impl Drop for Kept {
    fn drop(&mut self) {
        let mut all = self.app.live().all();
        // Another may have been opened in its place.
        if all.get(&self.key).is_some_and(|k| k.strong_count() == 0) {
            all.remove(&self.key);
        }
    }
}

impl Live {
    fn all(&self) -> MutexGuard<'_, HashMap<String, Weak<Kept>>> {
        self.all.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The one that asks `ask`, there already or not.
    fn kept(app: &App, ask: Ask, every: Duration) -> Arc<Kept> {
        let key = serde_json::to_string(&(&ask, every)).unwrap_or_default();
        let mut all = app.live().all();
        if let Some(kept) = all.get(&key).and_then(Weak::upgrade) {
            return kept;
        }
        let (told, _) = broadcast::channel(1);
        let (now, asked) = mpsc::channel(1);
        let read = Arc::new(AtomicBool::new(false));
        let tells = (told.clone(), read.clone());
        let runs = runs(app.clone(), ask, every, tells, asked);
        let kept = Arc::new(Kept {
            app: app.clone(),
            key: key.clone(),
            told,
            read,
            now,
            _runs: Running(tokio::spawn(runs)),
        });
        all.insert(key, Arc::downgrade(&kept));
        kept
    }
}

/// How long after `now_ms`, when `ask` was asked, it is worth asking again,
/// where a page asks it every `every`; and after how long it is asked with
/// nothing new.
fn paces(ask: &Ask, every: Duration, now_ms: i64) -> (Duration, Option<Duration>) {
    let every = every.max(LEAST);
    match ask.range {
        Range::Last { last_ms } => {
            let step = ask.step_ms(now_ms).map_or(LEAST, |step| {
                let left = step - now_ms.unsigned_abs() % step;
                // The step's last rows come a moment after its end.
                (Duration::from_millis(left) + LEAST).min(POINT)
            });
            let moved = Duration::from_millis(last_ms / MOVED);
            (every.max(step), Some(moved.max(MOVES)))
        }
        // It is over: a row of it can come late, and not much else.
        Range::Between { to_ms, .. } if to_ms < now_ms => (every.max(12 * MOVES), None),
        Range::Between { .. } => (every, None),
    }
}

/// How long a query that took `took` rests alone, one of `queries`.
fn rests(took: Duration, queries: usize) -> Duration {
    let queries = u32::try_from(queries).unwrap_or(u32::MAX);
    let past = took.saturating_sub(LONG);
    past.saturating_mul(SHARE.saturating_mul(queries))
}

/// Runs `ask`, tells its answer, and again: at once for a page that asks for
/// its first, else as [`paces`] says, where its tables have something new,
/// and in its turn.
async fn runs(
    app: App,
    ask: Ask,
    every: Duration,
    (told, read): (broadcast::Sender<Arc<Last>>, Arc<AtomicBool>),
    mut now: mpsc::Receiver<()>,
) {
    if now.recv().await.is_none() {
        return;
    }
    let (mut tables, mut version) = (Vec::new(), 0);
    let mut turn = None;
    loop {
        let began = Instant::now();
        let (every, mut moves) = paces(&ask, every, dash_store::now() / 1_000);
        // Before the answer, the room of the number it is told by.
        let answer = app.answer(&ask, Format::Arrow, vec![0; 4]).await;
        let took = match &answer {
            Ok(written) => {
                tables.clone_from(&written.tables);
                version = written.version;
                written.took
            }
            Err(_) => {
                moves = Some(MOVES);
                began.elapsed()
            }
        };
        // As if it had all the cores it may have.
        let took = took.saturating_mul(app.cores());
        if let Some(turn) = turn {
            tokio::spawn(async move {
                sleep(took.min(LONG) * (SHARE - 1)).await;
                drop(turn);
            });
        }
        // Who asked while it ran is told this one.
        while now.try_recv().is_ok() {}
        read.store(false, Ordering::Relaxed);
        let _ = told.send(Arc::new(answer));

        let ran = Instant::now();
        let rests = rests(took, app.live().all().len());
        let due = async {
            sleep(rests).await;
            sleep_until(began + every).await;
            // One that no page has taken yet is not followed by another: a
            // page that reads slowly passes over some.
            while !read.load(Ordering::Relaxed)
                || (app.store().version(&tables) == version
                    && moves.is_none_or(|m| ran.elapsed() < m))
            {
                sleep(LEAST).await;
            }
            app.live().again.clone().acquire_owned().await.ok()
        };
        turn = tokio::select! {
            asked = now.recv() => match asked {
                Some(()) => None,
                None => return,
            },
            turn = due => turn,
        };
    }
}

pub(crate) async fn open(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
    let Some(page) = app.page() else {
        let why = "too many pages are open here: close one\n";
        return (StatusCode::SERVICE_UNAVAILABLE, why).into_response();
    };
    let upgrade = upgrade.max_message_size(SENT).max_frame_size(SENT);
    upgrade.on_upgrade(move |socket| async move {
        serve(app, socket).await;
        drop(page);
    })
}

/// A task that ends when it is dropped.
struct Running(JoinHandle<()>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// A message, and what it takes of the memory of answers until it is sent.
type Counted = (Message, Option<OwnedSemaphorePermit>);

async fn serve(app: App, mut socket: WebSocket) {
    // Short on purpose: a browser that reads slowly slows its own queries.
    let (say, mut said) = mpsc::channel::<Counted>(4);
    // Its queries are answered the first time one after another.
    let one = Arc::new(Semaphore::new(1));
    let mut running: HashMap<u32, Running> = HashMap::new();
    loop {
        tokio::select! {
            answer = said.recv() => {
                let Some((answer, _unread)) = answer else { return };
                let length = match &answer {
                    Message::Binary(bytes) => bytes.len(),
                    _ => 0,
                };
                let time = to_read(length);
                if !matches!(timeout(time, socket.send(answer)).await, Ok(Ok(()))) {
                    return;
                }
            }
            asked = socket.recv() => {
                let Some(Ok(asked)) = asked else { return };
                let Message::Text(text) = asked else { continue };
                match serde_json::from_str::<Say>(&text) {
                    Ok(Say::Open { id, ask, every_ms }) => {
                        running.remove(&id);
                        if running.len() < OPEN {
                            let every = Duration::from_millis(every_ms.into());
                            let place = few(&ask).and_then(|()| {
                                app.keeps(text.len()).ok_or_else(|| FULL.to_string())
                            });
                            let (app, one, say) = (app.clone(), one.clone(), say.clone());
                            let runs = tokio::spawn(async move {
                                match place {
                                    Ok(_place) => {
                                        follow(&app, id, (ask, every), one, say).await;
                                    }
                                    Err(why) => {
                                        let _ = say.send((failed(id, &why), None)).await;
                                    }
                                }
                            });
                            running.insert(id, Running(runs));
                        }
                    }
                    Ok(Say::Close { id }) => {
                        running.remove(&id);
                    }
                    Err(_) => return,
                }
            }
        }
    }
}

fn failed(id: u32, why: &str) -> Message {
    let error = why.to_string();
    let failed = serde_json::to_string(&Failed { id, error });
    Message::Text(failed.unwrap_or_default().into())
}

/// The next answer, or the newest where some were passed over.
async fn next(told: &mut broadcast::Receiver<Arc<Last>>) -> Option<Arc<Last>> {
    loop {
        match told.recv().await {
            Ok(last) => return Some(last),
            Err(broadcast::error::RecvError::Lagged(_)) => {}
            Err(broadcast::error::RecvError::Closed) => return None,
        }
    }
}

/// Tells a page each answer of the query it calls `id`: the first in the
/// page's own turn (`one`), or before, where another page has it run.
async fn follow(
    app: &App,
    id: u32,
    (ask, every): (Ask, Duration),
    one: Arc<Semaphore>,
    say: mpsc::Sender<Counted>,
) {
    let kept = Live::kept(app, ask, every);
    let mut told = kept.told.subscribe();
    let mut last = tokio::select! {
        last = next(&mut told) => last,
        _one = one.acquire_owned() => {
            let _ = kept.now.try_send(());
            next(&mut told).await
        }
    };
    while let Some(answer) = last {
        kept.read.store(true, Ordering::Relaxed);
        let (message, had) = match Arc::try_unwrap(answer) {
            // Nobody else reads it.
            Ok(Ok(written)) => (numbered(id, written.bytes, Some(written.unread)), true),
            Ok(Err(why)) => ((failed(id, &why), None), true),
            Err(answer) => match &*answer {
                Ok(written) => match app.room(written.bytes.len()).await {
                    Ok(room) => (numbered(id, written.bytes.clone(), Some(room)), true),
                    Err(why) => ((failed(id, &why), None), false),
                },
                Err(why) => ((failed(id, why), None), true),
            },
        };
        if say.send(message).await.is_err() {
            return;
        }
        if !had {
            // The query has its answer, and may have no other for long.
            sleep(MOVES).await;
            let _ = kept.now.try_send(());
        }
        last = next(&mut told).await;
    }
}

/// An answer after the number a page calls it by.
fn numbered(id: u32, mut bytes: Vec<u8>, room: Option<OwnedSemaphorePermit>) -> Counted {
    if let Some(at) = bytes.first_chunk_mut::<4>() {
        *at = id.to_le_bytes();
    }
    (Message::Binary(Bytes::from(bytes)), room)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(sql: &str, range: Range) -> Ask {
        let ask = serde_json::json!({"sql": sql, "range": range, "points": 150});
        serde_json::from_value(ask).expect("an ask")
    }

    #[test]
    fn a_query_is_asked_no_more_often_than_its_answer_can_change() {
        let (second, now) = (Duration::from_secs(1), 10_003_000);
        let quarter = Range::Last { last_ms: 900_000 };
        let every = |sql: &str, range| paces(&ask(sql, range), second, now);
        let moved = Some(Duration::from_secs(15));
        assert_eq!(every("select 1", quarter), (second, moved));
        // 900 s in 150 points at most: steps of 10 s, and this one has 7 left.
        assert_eq!(every("select $step", quarter), (7 * second + LEAST, moved));
        // Steps of 10 minutes.
        let day = Range::Last {
            last_ms: 86_400_000,
        };
        assert_eq!(every("select $step", day).0, POINT);
        let over = Range::Between {
            from_ms: 0,
            to_ms: 9_000_000,
        };
        assert_eq!(every("select $step", over), (60 * second, None));
    }

    #[test]
    fn a_slow_query_rests_for_itself() {
        let (short, long) = (Duration::from_millis(900), Duration::from_secs(3));
        assert_eq!(rests(short, 20), Duration::ZERO);
        // Twenty such take a tenth of a core together, past the first second.
        assert_eq!(rests(long, 20), Duration::from_secs(400));
    }
}
