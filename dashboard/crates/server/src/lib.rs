//! **The dashboard's program.** [`main`] is the whole of it: a build hands
//! it its [`Parts`], as a build of the router hands `dad_service` its own.
//!
//! ```no_run
//! use dash_server::{Parts, Site};
//!
//! const SITE: Site = Site(&[]); // the build's browser half
//!
//! fn main() -> std::process::ExitCode {
//!     dash_server::main(Parts::public(SITE))
//! }
//! ```
//!
//! | Path | Answers |
//! |---|---|
//! | `GET /api/status` | every router, and how its stream does ([`dash_model::query::Status`]) |
//! | `GET /api/storage` | the rows kept, and the memory and disk they take ([`dash_model::query::Storage`]) |
//! | `GET /api/tables` | every table and its columns ([`dash_model::table::Table`]) |
//! | `GET /api/boards`, `GET /api/boards/<name>` | the boards' names and titles; one board's file |
//! | `PUT /api/boards/<name>`, `DELETE` | saves a board's file; deletes a saved one |
//! | `POST /api/query?format=arrow\|json\|csv\|parquet` | the answer to a [`dash_model::query::Ask`] |
//! | `GET /api/query?sql=…&format=…&rows=…` | the same, all in the address |
//! | `GET /api/live` | the WebSocket of a board's queries ([`dash_model::query::Say`]) |
//! | any other | the browser's half; a path with no file is its first page |
//!
//! It reads the routers and writes nothing to them.

mod boards;
mod http;
mod live;
mod settings;
mod worker;
mod write;

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use dash_store::{Names, Router, Source, Store};
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::sync::Semaphore;

pub use boards::NamedBoard;
pub use settings::Settings;

/// **What a build runs the dashboard with.** The tables a source announces
/// are the build's tables; its panels and pages are in its browser's half
/// (`dash_ui::Parts`), which `site` carries.
pub struct Parts {
    /// Read beside the routers the settings name.
    pub sources: Vec<Box<dyn Source>>,
    /// Shown in this order, the first when the dashboard is opened.
    pub boards: Vec<NamedBoard>,
    pub site: Site,
    around: Option<Around>,
}

/// What [`Parts::around`] was given.
type Around = Box<dyn FnOnce(axum::Router) -> axum::Router + Send>;

/// The files of the browser's half, by path: `index.html`, and what it
/// loads.
#[derive(Debug, Clone, Copy)]
pub struct Site(pub &'static [(&'static str, &'static [u8])]);

impl Parts {
    /// The public boards, and no source but the routers.
    pub fn public(site: Site) -> Parts {
        Parts {
            sources: Vec::new(),
            boards: boards::public(),
            site,
            around: None,
        }
    }

    #[must_use]
    pub fn source(mut self, source: impl Source + 'static) -> Parts {
        self.sources.push(Box::new(source));
        self
    }

    /// Puts something around every path, before anything is read: who is let
    /// in, in a build that asks (`|app| app.layer(…)`).
    #[must_use]
    pub fn around(
        mut self,
        layer: impl FnOnce(axum::Router) -> axum::Router + Send + 'static,
    ) -> Parts {
        self.around = Some(match self.around.take() {
            Some(within) => Box::new(|app| layer(within(app))),
            None => Box::new(layer),
        });
        self
    }

    /// Adds a board, before the ones there.
    #[must_use]
    pub fn board(mut self, name: &'static str, text: &'static str) -> Parts {
        self.boards.insert(0, NamedBoard { name, text });
        self
    }
}

/// A layer around every path ([`Parts::around`]), of this same `axum`.
pub use axum;

/// **The program's `main`**: the settings of its arguments, `parts` until
/// `SIGTERM` or `SIGINT`. The processes of its queries are this program
/// too, which makes its `parts` and leaves them.
pub fn main(parts: Parts) -> ExitCode {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    if let Some((worker::ASKED, numbers)) = arguments.split_first().map(|(a, b)| (a.as_str(), b)) {
        return worker::work(numbers);
    }
    let settings = match Settings::read(arguments) {
        Ok(settings) => settings,
        Err(why) => {
            eprintln!("{why}");
            return ExitCode::FAILURE;
        }
    };
    let ran = tokio::runtime::Runtime::new()
        .map_err(|e| e.to_string())
        .and_then(|rt| rt.block_on(run(parts, settings)));
    match ran {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

/// **The program, from its settings to its end**: for a build that reads
/// arguments of its own before the dashboard's. Its `main` leaves those that
/// begin with `--queries` to [`main`].
pub async fn run(parts: Parts, settings: Settings) -> Result<(), String> {
    // Where the machine's memory ends, the kernel stops the dashboard before
    // the router beside it, and a query before the dashboard.
    #[cfg(target_os = "linux")]
    if let Err(e) = std::fs::write("/proc/self/oom_score_adj", "900") {
        eprintln!("router-dashboard: it is not the first to go when memory ends: {e}");
    }
    let listener = tokio::net::TcpListener::bind(settings.listen)
        .await
        .map_err(|e| format!("{} cannot be listened on: {e}", settings.listen))?;
    let mut limits = settings.limits.clone();
    // With no folder, files in memory that go with the program: a query's
    // process reads them there.
    let passing = match limits.folder {
        Some(_) => None,
        None => Some(passing()?),
    };
    if let Some(passing) = &passing {
        limits.folder = Some(passing.path().to_path_buf());
        limits.disk = settings.memory as u64 / 2;
    }
    let store = Store::open(limits)?;
    let app = start(parts, &settings, &store)?;
    println!("the dashboard is on http://{}", settings.listen);
    match &settings.limits.folder {
        Some(folder) => println!("its rows are in {}", folder.display()),
        None => println!("its rows go when it stops"),
    }
    // A browser that keeps its WebSocket open does not keep the program.
    tokio::select! {
        () = serve(listener, app) => {}
        () = stopped() => {}
    }
    store.flush();
    Ok(())
}

/// The connections open at once, those of pages open on a WebSocket not
/// counted: they have a limit of their own.
const CONNECTIONS: usize = 512;

/// The most bytes of a request's head.
const HEAD: usize = 128 << 10;

/// **Answers on `listener`**, for as long as it is waited for. Past the most
/// connections, one more is closed at once; one whose head does not come
/// whole in 30 seconds, or that asks nothing for as long, is closed too.
async fn serve(listener: tokio::net::TcpListener, app: axum::Router) {
    let mut http = hyper::server::conn::http1::Builder::new();
    http.timer(TokioTimer::new())
        .header_read_timeout(Duration::from_secs(30))
        .max_buf_size(HEAD);
    let seats = Arc::new(Semaphore::new(CONNECTIONS));
    loop {
        let Ok((stream, _)) = listener.accept().await else {
            // Out of descriptors, say: a moment, then again.
            tokio::time::sleep(Duration::from_millis(10)).await;
            continue;
        };
        let Ok(seat) = seats.clone().try_acquire_owned() else {
            continue;
        };
        let app = TowerToHyperService::new(app.clone());
        let answers = http.serve_connection(TokioIo::new(stream), app);
        tokio::spawn(async move {
            let _ = answers.with_upgrades().await;
            drop(seat);
        });
    }
}

/// A folder of this run's own, in memory where the machine has one there.
/// Those of runs that were killed go.
fn passing() -> Result<tempfile::TempDir, String> {
    const NAMED: &str = "router-dashboard-";
    let memory = std::path::Path::new("/dev/shm");
    let within = if memory.is_dir() {
        memory.to_path_buf()
    } else {
        std::env::temp_dir()
    };
    let mut new = tempfile::Builder::new();
    new.prefix(NAMED);
    // No other person of the machine reads the rows.
    #[cfg(unix)]
    new.permissions(std::os::unix::fs::PermissionsExt::from_mode(0o700));
    let new = new.tempdir_in(&within);
    let new = new.map_err(|e| format!("{}: {e}", within.display()))?;
    for there in std::fs::read_dir(&within).into_iter().flatten().flatten() {
        let named = there.file_name().to_string_lossy().starts_with(NAMED);
        // Anyone may leave a folder of that name there: one of this person
        // alone is opened.
        #[cfg(unix)]
        let named = named && {
            use std::os::unix::fs::MetadataExt;
            let whose = |of: std::io::Result<std::fs::Metadata>| of.ok().map(|m| m.uid());
            whose(there.metadata()) == whose(new.path().metadata())
        };
        let lock = there.path().join("lock");
        if !named || there.path() == new.path() || !lock.is_file() {
            continue;
        }
        // A run holds its own locked.
        if std::fs::File::open(lock).is_ok_and(|l| l.try_lock().is_ok()) {
            let _ = std::fs::remove_dir_all(there.path());
        }
    }
    Ok(new)
}

/// **The program's paths**, its sources running: what [`main`] serves, for
/// a test or a program that has its own listener. Called in a runtime.
pub fn start(parts: Parts, settings: &Settings, store: &Store) -> Result<axum::Router, String> {
    let folder = settings.limits.folder.as_ref();
    let saved = folder.map(|f| f.join("boards"));
    let boards = boards::Boards::new(&parts.boards, saved)?;
    for (name, url) in &settings.routers {
        store.report(name, |_| {});
        let router = Router {
            name: name.clone(),
            url: url.clone(),
        };
        tokio::spawn(Box::new(router).run(store.clone()));
    }
    if let Some(url) = settings.rpc.clone() {
        tokio::spawn(Box::new(Names { url }).run(store.clone()));
    }
    for source in parts.sources {
        tokio::spawn(source.run(store.clone()));
    }
    let app = http::paths(http::App::new(store.clone(), boards, parts.site, settings));
    Ok(match parts.around {
        Some(around) => around(app),
        None => app,
    })
}

async fn stopped() {
    let interrupted = tokio::signal::ctrl_c();
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut term) = signal(SignalKind::terminate()) {
            tokio::select! {
                _ = interrupted => {}
                _ = term.recv() => {}
            }
            return;
        }
    }
    let _ = interrupted.await;
}
