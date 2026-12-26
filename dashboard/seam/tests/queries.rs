//! **Whatever a query does, it ends its own process alone**, and the others
//! are answered: the program asked over HTTP what once ended it.

use std::io::Write as _;
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use dash_server::{Settings, Site};
use dash_store::Store;
use serde_json::{json, Value};

/// The program's paths on a port of this machine, held to a memory and a
/// time of a test.
async fn serve() -> String {
    let settings = ["--data", "none", "--memory", "0.5"].map(String::from);
    let mut settings = Settings::read(settings).expect("reads");
    settings.program = PathBuf::from(env!("CARGO_BIN_EXE_dash-seam"));
    settings.limits.query = Duration::from_secs(3);
    let store = Store::open(settings.limits.clone()).expect("opens");
    let app = dash_server::start(dash_seam::parts(Site(&[])), &settings, &store).expect("starts");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await;
    let listener = listener.expect("a port");
    let at = format!("http://{}", listener.local_addr().expect("an address"));
    tokio::spawn(async move { axum::serve(listener, app).await });
    at
}

async fn ask(at: &str, sql: &str, rows: u32) -> (u16, String) {
    ask_with(at, sql, rows, json!({})).await
}

async fn ask_with(at: &str, sql: &str, rows: u32, variables: Value) -> (u16, String) {
    let ask = json!({"sql": sql, "rows": rows, "variables": variables});
    let to = reqwest::Client::new().post(format!("{at}/api/query?format=csv"));
    let answer = to.json(&ask).send().await.expect("answers");
    let status = answer.status().as_u16();
    (status, answer.text().await.expect("whole"))
}

#[tokio::test]
async fn a_query_that_ends_its_process_or_never_stops_leaves_the_others_theirs() {
    let at = serve().await;
    let doubled = |n: usize| {
        let more = (1..n).map(|i| {
            format!(
                ", t{i} as (select * from t{0} union all select * from t{0})",
                i - 1
            )
        });
        format!(
            "with t0 as (select 1){} select count(*) from t{}",
            more.collect::<String>(),
            n - 1
        )
    };
    let ends = [
        // More than the engine counts.
        "select sum(value) over () from generate_series(1, 2000000000)".to_string(),
        "select repeat('x', 2000000000)".to_string(),
        doubled(24),
        // Deeper than a thread's stack.
        format!("select 1{}", " + 1".repeat(60_000)),
        // More than a time, with no pause to be stopped in.
        "select count(*) from generate_series(1, 20000000) a join generate_series(1, 8192) b \
         on a.value * b.value = -1"
            .to_string(),
    ];
    for sql in ends {
        let began = Instant::now();
        let (status, why) = ask(&at, &sql, 10).await;
        let sql = &sql[..sql.len().min(60)];
        assert_eq!(status, 400, "{sql}: {why}");
        let said = ["its process", "was stopped", "more memory"];
        assert!(said.iter().any(|s| why.contains(s)), "{sql}: {why}");
        assert!(began.elapsed() < Duration::from_secs(20), "{sql}");
        let next = ask(&at, "select 1 as one", 10).await;
        assert_eq!(next, (200, "one\n1\n".to_string()), "after {sql}");
    }

    let long = "select repeat('x', 1000000) as wide from generate_series(1, 40)";
    let (status, why) = ask(&at, long, 100).await;
    assert!(status == 400 && why.contains("over 32 MB"), "{why}");
    let (status, whole) = ask(&at, long, 20).await;
    assert_eq!((status, whole.lines().count()), (200, 21));

    // An error is as long as what it repeats, and is said in part.
    let (status, why) = ask(&at, "select cast(repeat('x', 9000000) as int)", 1).await;
    assert!(status == 400 && why.len() < 8_000, "{} bytes", why.len());
}

#[tokio::test]
async fn a_variable_is_a_value_or_a_flat_list_and_a_query_has_a_few() {
    let at = serve().await;
    let sql = "select array_has($those, 'b') as there";
    let those = |v: Value| json!({ "those": v });
    let found = ask_with(&at, sql, 1, those(json!(["a", "b"]))).await;
    assert_eq!(found, (200, "there\ntrue\n".to_string()));
    for refused in [json!(vec!["b"; 101]), json!([["b"]]), json!({"b": 1})] {
        let (status, why) = ask_with(&at, sql, 1, those(refused)).await;
        assert!(status == 400 && why.contains("100 variables"), "{why}");
    }
}

#[tokio::test]
async fn a_request_past_the_most_that_wait_is_refused_and_takes_no_memory() {
    let at = serve().await;
    let begun = "POST /api/query HTTP/1.1\r\nhost: 127.0.0.1\r\n\
                 content-type: application/json\r\ncontent-length: 9\r\n\r\n";
    let mut wait = Vec::new();
    for _ in 0..64 {
        let mut one = TcpStream::connect(&at["http://".len()..]).expect("connects");
        one.write_all(begun.as_bytes()).expect("asks");
        wait.push(one);
    }
    let until = Instant::now() + Duration::from_secs(10);
    while ask(&at, "select 1 as one", 1).await.0 != 503 {
        assert!(Instant::now() < until, "none is refused");
    }
    // A board opens all the same.
    let board = reqwest::get(format!("{at}/api/boards/quotes")).await;
    assert_eq!(board.expect("answers").status(), 200);
    drop(wait);
    while ask(&at, "select 1 as one", 1).await.0 != 200 {
        assert!(Instant::now() < until, "all are refused");
    }
}
