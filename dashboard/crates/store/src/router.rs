//! A router, as a source: its `GET /events`, read for as long as the
//! process runs.

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use dash_model::event::{Line, FORMAT};
use futures_util::StreamExt;

use crate::{now, Source, Store};

/// Between two tries to reach a router.
const AGAIN: Duration = Duration::from_secs(2);

/// A router says something every second: silent this long, it is asked anew.
const SILENT: Duration = Duration::from_secs(5);

/// The most bytes a line may take.
const LINE_MOST: usize = 4 << 20;

/// **A router's events**, by the name its rows carry and the address its
/// `listen.events` answers on (`http://127.0.0.1:9105`).
#[derive(Debug, Clone)]
pub struct Router {
    pub name: String,
    pub url: String,
}

impl Source for Router {
    fn run(self: Box<Self>, store: Store) -> Pin<Box<dyn Future<Output = ()> + Send>> {
        Box::pin(async move {
            loop {
                let why = self.follow(&store).await;
                store.report(&self.name, |s| {
                    s.connected = false;
                    s.why = why;
                });
                tokio::time::sleep(AGAIN).await;
            }
        })
    }
}

impl Router {
    /// Reads one stream to its end; why it ended.
    async fn follow(&self, store: &Store) -> String {
        let mut url = format!("{}/events", self.url.trim_end_matches('/'));
        // Where the store is: what a file or the memory has is not asked.
        if let Some((run, n)) = store.cursor(&self.name) {
            url = format!("{url}?after={run}:{n}");
        }
        let response = match tokio::time::timeout(SILENT, reqwest::get(&url)).await {
            Ok(Ok(r)) if r.status().is_success() => r,
            Ok(Ok(r)) => return format!("the router answers {}", r.status()),
            _ => return "the router does not answer".to_string(),
        };
        let mut stream = response.bytes_stream();
        let mut text: Vec<u8> = Vec::new();
        let mut run = String::new();
        loop {
            let chunk = match tokio::time::timeout(SILENT, stream.next()).await {
                Err(_) => return "the router went silent".to_string(),
                Ok(None) => return "the router closed the stream".to_string(),
                Ok(Some(Err(_))) => return "the stream broke".to_string(),
                Ok(Some(Ok(chunk))) => chunk,
            };
            text.extend_from_slice(&chunk);
            let mut begins = 0;
            while let Some(ends) = text[begins..].iter().position(|b| *b == b'\n') {
                let line = String::from_utf8_lossy(&text[begins..begins + ends]);
                begins += ends + 1;
                if let Err(why) = self.take(store, &line, &mut run) {
                    return why;
                }
            }
            text.drain(..begins);
            if text.len() > LINE_MOST {
                return "a line of the stream has no end".to_string();
            }
        }
    }

    fn take(&self, store: &Store, line: &str, run: &mut String) -> Result<(), String> {
        let line = Line::read(line).map_err(|e| format!("a line does not read: {e}"))?;
        let heard = |s: &mut dash_model::query::Status| s.heard_ms = now() / 1_000;
        match line {
            Line::Hello(hello) => {
                if hello.format != FORMAT {
                    return Err(format!(
                        "the router speaks format {}, and this dashboard {FORMAT}",
                        hello.format
                    ));
                }
                for table in &hello.tables {
                    store.announce(table)?;
                }
                run.clone_from(&hello.run);
                store.report(&self.name, |s| {
                    s.connected = true;
                    s.why.clear();
                    s.version = hello.version;
                    heard(s);
                });
            }
            Line::Event(event) => {
                store.put(&self.name, run, &event);
                store.report(&self.name, |s| {
                    s.events += 1;
                    heard(s);
                });
            }
            Line::Lost(lost) => {
                store.lost(&self.name, run, lost);
                store.report(&self.name, |s| {
                    s.lost += lost.events();
                    heard(s);
                });
            }
            Line::Beat(_) => store.report(&self.name, heard),
            Line::Other => {}
        }
        Ok(())
    }
}
