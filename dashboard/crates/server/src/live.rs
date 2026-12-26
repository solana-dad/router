//! `/api/live`: a board's queries on one WebSocket, each run again as its
//! tables change.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use axum::body::Bytes;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::Response;
use dash_model::board::Range;
use dash_model::query::{Ask, Failed, Say};
use tokio::sync::{mpsc, OwnedSemaphorePermit, Semaphore};
use tokio::task::JoinHandle;

use crate::http::{to_read, App, SENT};
use crate::write::Format;

/// The least time between two runs of a query.
const LEAST: Duration = Duration::from_millis(250);

/// A range that ends now moves on with nothing new, and a query that failed
/// may not fail again: both run again after this.
const MOVES: Duration = Duration::from_secs(5);

/// A query rests this many times what it took: the slowest one leaves most
/// of a thread to the others.
const RESTS: u32 = 4;

/// The queries a connection keeps open at most.
const OPEN: usize = 100;

pub(crate) async fn open(State(app): State<App>, upgrade: WebSocketUpgrade) -> Response {
    let upgrade = upgrade.max_message_size(SENT);
    upgrade.on_upgrade(move |socket| serve(app, socket))
}

/// A query that runs until it is dropped.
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
    // Its queries run one after another.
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
                if !matches!(tokio::time::timeout(time, socket.send(answer)).await, Ok(Ok(()))) {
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
                            let every = Duration::from_millis(every_ms.into()).max(LEAST);
                            let keep = keep(app.clone(), one.clone(), id, ask, every, say.clone());
                            running.insert(id, Running(tokio::spawn(keep)));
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

/// Runs `ask`, and again each time its tables have something new.
async fn keep(
    app: App,
    one: Arc<Semaphore>,
    id: u32,
    ask: Ask,
    every: Duration,
    say: mpsc::Sender<Counted>,
) {
    let mut tables = Vec::new();
    loop {
        // Taken before the query: a row that comes while it runs is new.
        let before = app.store().version(&tables);
        let mut again = matches!(ask.range, Range::Last { .. });
        let began = tokio::time::Instant::now();
        let head = id.to_le_bytes().to_vec();
        let (message, took) = match app.answer(&one, &ask, Format::Arrow, head).await {
            Ok(written) => {
                tables = written.tables;
                let answer = Message::Binary(Bytes::from(written.bytes));
                ((answer, Some(written.unread)), written.took)
            }
            Err(error) => {
                again = true;
                let failed = Failed { id, error };
                let failed = serde_json::to_string(&failed).unwrap_or_default();
                ((Message::Text(failed.into()), None), began.elapsed())
            }
        };
        let ran = tokio::time::Instant::now();
        let every = every.max(took * RESTS);
        if say.send(message).await.is_err() {
            return;
        }
        loop {
            tokio::time::sleep(every).await;
            if app.store().version(&tables) != before || (again && ran.elapsed() >= MOVES) {
                break;
            }
        }
    }
}
