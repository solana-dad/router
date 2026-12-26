//! The program's paths.

use std::collections::BTreeMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, Path, Query, Request, State};
use axum::http::{header, HeaderMap, HeaderValue, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use dash_model::board::Range;
use dash_model::query::{rows, Ask, Status, Storage};
use dash_model::table::Table;
use dash_store::Store;
use futures_util::stream;
use serde::Deserialize;
use tokio::sync::{mpsc, Semaphore};
use tokio::time::timeout;

use crate::boards::{Boards, Listed};
use crate::worker::{Workers, Written};
use crate::write::Format;
use crate::{Settings, Site};

/// The most bytes of what is sent here: a query and its variables, or a
/// board's file.
pub(crate) const SENT: usize = 256 << 10;

/// The bytes of an answer handed on at once.
const PIECE: usize = 64 << 10;

#[derive(Clone)]
pub(crate) struct App(Arc<Held>);

struct Held {
    store: Store,
    boards: Boards,
    site: Site,
    /// [`crate::Settings::public`].
    public: Option<String>,
    workers: Workers,
    /// The queries asked one by one are one viewer: nothing says whose each
    /// is.
    one: Semaphore,
}

impl App {
    pub fn new(store: Store, boards: Boards, site: Site, settings: &Settings) -> App {
        App(Arc::new(Held {
            store,
            boards,
            site,
            public: settings.public.clone(),
            workers: Workers::new(settings),
            one: Semaphore::new(1),
        }))
    }

    pub fn store(&self) -> &Store {
        &self.0.store
    }

    /// Runs `ask` for the viewer whose turn `one` is, its answer written
    /// after `head`.
    pub async fn answer(
        &self,
        one: &Semaphore,
        ask: &Ask,
        format: Format,
        head: Vec<u8>,
    ) -> Result<Written, String> {
        let _one = one.acquire().await.map_err(|e| e.to_string())?;
        let Held { store, workers, .. } = &*self.0;
        workers.answer(store, ask, format, head).await
    }
}

/// The time an answer of `bytes` has to be read: a reader that stops, or
/// reads less than 256 KB in a second, does not keep its memory from the
/// others.
pub(crate) fn to_read(bytes: usize) -> Duration {
    Duration::from_secs(30 + (bytes >> 18) as u64)
}

pub(crate) fn paths(app: App) -> Router {
    Router::new()
        .route("/api/status", get(status))
        .route("/api/storage", get(storage))
        .route("/api/tables", get(tables))
        .route("/api/boards", get(boards))
        .route("/api/boards/{name}", get(board).put(save).delete(delete))
        .route("/api/query", get(address).post(query))
        .route("/api/live", get(crate::live::open))
        .route("/api/{*other}", get(StatusCode::NOT_FOUND))
        .fallback(get(site))
        .layer(DefaultBodyLimit::max(SENT))
        .layer(middleware::from_fn_with_state(app.clone(), known))
        .with_state(app)
}

/// **A request names this machine**, or the public address the dashboard
/// was told, and a page that asks is the dashboard's own: a site open in
/// the same browser neither reads the tables, nor reaches them by a name it
/// points here, nor has a query run or a board saved.
async fn known(State(app): State<App>, request: Request, next: Next) -> Response {
    let headers = request.headers();
    // What a browser says of the page that asks; `none` is its own person.
    // Of a WebSocket it says the origin alone.
    let page = headers.get("sec-fetch-site").map(HeaderValue::as_bytes);
    let own = matches!(page, None | Some(b"same-origin" | b"none"));
    let public = app.0.public.as_deref();
    if is_known(headers, public) && (own || !request.uri().path().starts_with("/api/")) {
        return next.run(request).await;
    }
    (
        StatusCode::FORBIDDEN,
        "ask for 127.0.0.1 or localhost, from the dashboard's own page; \
         behind a server of yours, start it with --public <its address>\n",
    )
        .into_response()
}

fn is_known(headers: &HeaderMap, public: Option<&str>) -> bool {
    let text = |name| headers.get(name).and_then(|v| v.to_str().ok());
    let place = |origin: &str| Some(origin.split_once("://")?.1.to_string());
    let Some(host) = text(header::HOST) else {
        return false;
    };
    let name = host.rsplit_once(':').map_or(host, |(name, port)| {
        if port.bytes().all(|b| b.is_ascii_digit()) {
            name
        } else {
            host
        }
    });
    let here = matches!(name, "127.0.0.1" | "localhost" | "[::1]");
    let there = public.and_then(place).is_some_and(|p| p == host);
    let own = match text(header::ORIGIN) {
        None => !headers.contains_key(header::ORIGIN),
        origin if origin == public => true,
        Some(origin) => here && place(origin).is_some_and(|p| p == host),
    };
    own && (here || there)
}

async fn status(State(app): State<App>) -> Json<Vec<Status>> {
    Json(app.store().status())
}

async fn storage(State(app): State<App>) -> Json<Storage> {
    Json(app.store().storage())
}

async fn tables(State(app): State<App>) -> Json<Vec<Table>> {
    Json(app.store().tables())
}

async fn boards(State(app): State<App>) -> Json<Vec<Listed>> {
    Json(app.0.boards.list())
}

async fn board(State(app): State<App>, Path(name): Path<String>) -> Response {
    match app.0.boards.get(&name) {
        Some(Ok(board)) => Json(board).into_response(),
        Some(Err(why)) => (StatusCode::UNPROCESSABLE_ENTITY, why).into_response(),
        None => (StatusCode::NOT_FOUND, "no such board\n").into_response(),
    }
}

/// Saves a board's file as it is sent: what this build does not know of it
/// stays in it.
async fn save(State(app): State<App>, Path(name): Path<String>, text: String) -> Response {
    done(app.0.boards.save(&name, &text))
}

async fn delete(State(app): State<App>, Path(name): Path<String>) -> Response {
    done(app.0.boards.delete(&name))
}

fn done(what: Result<(), String>) -> Response {
    match what {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(why) => (StatusCode::BAD_REQUEST, why).into_response(),
    }
}

#[derive(Deserialize)]
struct As {
    #[serde(default)]
    format: Format,
}

async fn query(State(app): State<App>, Query(r#as): Query<As>, Json(ask): Json<Ask>) -> Response {
    answered(&app, &ask, r#as.format).await
}

/// A query in an address: for whoever reads one and cannot send another
/// thing, as a spreadsheet or another database.
#[derive(Deserialize)]
struct Address {
    sql: String,
    #[serde(default)]
    format: Format,
    #[serde(default = "rows")]
    rows: u32,
}

async fn address(State(app): State<App>, Query(asked): Query<Address>) -> Response {
    let ask = Ask {
        sql: asked.sql,
        range: Range::default(),
        points: 300,
        variables: BTreeMap::new(),
        rows: asked.rows,
    };
    answered(&app, &ask, asked.format).await
}

async fn answered(app: &App, ask: &Ask, format: Format) -> Response {
    let written = match app.answer(&app.0.one, ask, format, Vec::new()).await {
        Ok(written) => written,
        Err(why) => return (StatusCode::BAD_REQUEST, why).into_response(),
    };
    let length = written.bytes.len();
    let (send, mut sent) = mpsc::channel::<Bytes>(1);
    tokio::spawn(timeout(to_read(length), async move {
        for piece in written.bytes.chunks(PIECE) {
            // A copy: the whole goes when its time is over, or a piece is
            // not taken in the time of the smallest.
            let taken = send.send(Bytes::copy_from_slice(piece));
            if !matches!(timeout(to_read(0), taken).await, Ok(Ok(()))) {
                return;
            }
        }
        drop(written.unread);
    }));
    let pieces =
        stream::poll_fn(move |wake| sent.poll_recv(wake).map(|p| p.map(Ok::<_, Infallible>)));
    let headers = [
        (
            header::CONTENT_TYPE,
            HeaderValue::from_static(format.content_type()),
        ),
        // One that is not sent whole is not taken for whole.
        (header::CONTENT_LENGTH, HeaderValue::from(length)),
    ];
    (headers, Body::from_stream(pieces)).into_response()
}

async fn site(State(app): State<App>, request: Request) -> Response {
    let asked = request.uri().path().trim_start_matches('/');
    let find = |path: &str| app.0.site.0.iter().find(|(p, _)| *p == path);
    let Some((path, bytes)) = find(asked).or_else(|| find("index.html")) else {
        let why = "this build has no browser half: see dashboard/README.md\n";
        return (StatusCode::NOT_FOUND, why).into_response();
    };
    let kind = match path.rsplit_once('.').map_or("", |(_, e)| e) {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "wasm" => "application/wasm",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        _ => "application/octet-stream",
    };
    let headers = [
        (header::CONTENT_TYPE, kind),
        // The files change with the binary, and keep their names.
        (header::CACHE_CONTROL, "no-cache"),
        // No other site shows the page as a part of its own, for its
        // visitors to click on.
        (header::CONTENT_SECURITY_POLICY, "frame-ancestors 'self'"),
    ];
    (headers, *bytes).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_this_machine_and_its_own_page_are_answered() {
        let asked = |host: &str, origin: Option<&str>| {
            let mut headers = HeaderMap::new();
            headers.insert(header::HOST, host.parse().expect("a host"));
            if let Some(origin) = origin {
                headers.insert(header::ORIGIN, origin.parse().expect("an origin"));
            }
            is_known(&headers, Some("https://site.example"))
        };
        assert!(asked("127.0.0.1:4800", None));
        assert!(asked("localhost:4800", Some("http://localhost:4800")));
        assert!(asked("[::1]:4800", None));
        assert!(!asked("evil.example:4800", None), "a name pointed here");
        assert!(!asked("127.0.0.1:4800", Some("https://evil.example")));
        assert!(!asked("127.0.0.1:4800", Some("null")));

        let site = Some("https://site.example");
        assert!(asked("site.example", site) && asked("127.0.0.1:4800", site));
        assert!(asked("site.example", None));
        for other in ["https://evil.example", "http://site.example", "null"] {
            assert!(!asked("site.example", Some(other)), "{other}");
        }
    }
}
