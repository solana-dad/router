//! A router's stream, from its lines to an answer: a made-up router on
//! loopback writes what `CONTRACT.md` says one writes.

use std::time::Duration;

use dash_model::board::Range;
use dash_model::query::Ask;
use dash_store::{Answer, Limits, Router, Source, Store};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const HELLO: &str = r#"{"hello":{"format":1,"version":"0","run":"a","tables":[
{"name":"quotes","columns":[{"name":"quote_id","type":"text","unit":"id"},{"name":"amount_in","type":"u64","unit":"atoms"}]},
{"name":"swells","about":"Heard of nowhere else.","columns":[{"name":"height","type":"f64","unit":"m"}]}]}}"#;

fn ask(sql: &str) -> Ask {
    Ask {
        sql: sql.to_string(),
        range: Range::Between {
            from_ms: 0,
            to_ms: 10,
        },
        points: 10,
        variables: [("ids".to_string(), serde_json::json!(["x", "z"]))].into(),
        rows: 100_000,
    }
}

/// The answer's rows, each value in the engine's own words.
fn rows(answer: &Answer) -> Vec<Vec<String>> {
    use datafusion::arrow::util::display::array_value_to_string;
    let mut out = Vec::new();
    for b in &answer.batches {
        for r in 0..b.num_rows() {
            let value = |c: usize| array_value_to_string(b.column(c), r).expect("a value");
            out.push((0..b.num_columns()).map(value).collect());
        }
    }
    out
}

/// A connection taken, and the path it asked.
async fn taken(listener: &TcpListener) -> (TcpStream, String) {
    let (mut socket, _) = listener.accept().await.expect("a reader");
    let mut head = [0u8; 2_048];
    let n = socket.read(&mut head).await.expect("a head");
    let head = String::from_utf8_lossy(&head[..n]).into_owned();
    let path = head.split(' ').nth(1).unwrap_or_default().to_string();
    let answer = "HTTP/1.1 200 OK\r\nconnection: close\r\n\r\n";
    let hello = format!("{answer}{}\n", HELLO.replace('\n', ""));
    socket.write_all(hello.as_bytes()).await.expect("written");
    (socket, path)
}

async fn until(mut done: impl FnMut() -> bool) {
    for _ in 0..500 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("it did not come");
}

#[tokio::test]
async fn events_are_kept_once_losses_are_counted_and_a_stream_goes_on() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let url = format!("http://{}", listener.local_addr().expect("an address"));
    let store = Store::open(Limits::default()).expect("opens");
    let name = "main".to_string();
    tokio::spawn(Box::new(Router { name, url }).run(store.clone()));

    let (mut socket, path) = taken(&listener).await;
    assert_eq!(path, "/events");
    let most = u64::MAX;
    let lines = format!(
        r#"{{"n":1,"at":1000,"rows":{{"quotes":[{{"quote_id":"x","amount_in":{most}}}],"swells":[{{"height":1.5}},{{"height":2}}]}}}}
{{"lost":{{"from":2,"to":4}}}}
{{"n":5,"at":2000,"rows":{{"quotes":[{{"quote_id":"y","amount_in":"not a number","new":1}}],"unheard":[{{}}]}}}}
"#
    );
    // Cut where no line ends: a line is read once it is whole.
    let (one, two) = lines.split_at(40);
    socket.write_all(one.as_bytes()).await.expect("written");
    tokio::time::sleep(Duration::from_millis(30)).await;
    socket.write_all(two.as_bytes()).await.expect("written");
    until(|| store.status()[0].events == 2).await;
    drop(socket);

    // It comes back, and asks to go on after the last event it took.
    let (mut socket, path) = taken(&listener).await;
    assert_eq!(path, "/events?after=a:5");
    let line = "{\"n\":6,\"at\":3000,\"rows\":{\"quotes\":[{\"quote_id\":\"z\"}]}}\n";
    socket.write_all(line.as_bytes()).await.expect("written");
    until(|| store.status()[0].events == 3).await;

    let quotes = store
        .query(&ask(
            "select router, run, event, quote_id, amount_in from quotes order by event",
        ))
        .await
        .expect("answers");
    assert_eq!(quotes.tables, ["quotes"]);
    assert_eq!(
        rows(&quotes),
        [
            ["main", "a", "1", "x", most.to_string().as_str()],
            ["main", "a", "5", "y", ""],
            ["main", "a", "6", "z", ""],
        ]
    );
    // The unit goes with the column, renamed too.
    let named = store
        .query(&ask("select amount_in as paid from quotes"))
        .await;
    let named = named.expect("answers");
    assert_eq!(named.schema.field(0).metadata()["unit"], "atoms");

    let one = |sql: &'static str| {
        let store = store.clone();
        async move { rows(&store.query(&ask(sql)).await.expect(sql))[0][0].clone() }
    };
    assert_eq!(one("select sum(height) from swells").await, "3.5");
    assert_eq!(one("select sum(events) from losses").await, "3");
    assert_eq!(
        one("select count(*) from trades").await,
        "0",
        "known, and empty"
    );
    // The range, the step and a variable, each a value of the query.
    assert_eq!(
        one("select count(*) from quotes where at between $from and $to and array_has($ids, quote_id)").await,
        "2"
    );
    assert_eq!(
        one("select count(distinct date_bin($step, at)) from quotes").await,
        "1",
        "steps of 100 ms"
    );
}

#[tokio::test]
async fn a_dashboard_that_comes_late_is_told_what_it_missed() {
    let listener = TcpListener::bind("127.0.0.1:0").await.expect("a port");
    let url = format!("http://{}", listener.local_addr().expect("an address"));
    let store = Store::open(Limits::default()).expect("opens");
    let name = "main".to_string();
    tokio::spawn(Box::new(Router { name, url }).run(store.clone()));
    let lost = || store.status().first().map_or(0, |router| router.lost);

    // The router's oldest event is its ninth, then it is quiet.
    let (mut socket, _) = taken(&listener).await;
    let lines = "{\"n\":9,\"at\":1000,\"rows\":{}}\n{\"beat\":{\"n\":9,\"at\":2000}}\n";
    socket.write_all(lines.as_bytes()).await.expect("written");
    until(|| lost() == 8).await;
    drop(socket);

    // It comes back at the next: nothing is missed, and nothing said twice.
    let (mut socket, path) = taken(&listener).await;
    assert_eq!(path, "/events?after=a:9");
    let lines = "{\"n\":10,\"at\":3000,\"rows\":{}}\n{\"lost\":{\"from\":11,\"to\":12}}\n";
    socket.write_all(lines.as_bytes()).await.expect("written");
    until(|| lost() == 10).await;
    let losses = ask("select from_event, to_event from losses order by 1");
    assert_eq!(
        rows(&store.query(&losses).await.expect("answers")),
        [["1", "8"], ["11", "12"]]
    );
}

#[tokio::test]
async fn a_query_reads_the_tables_and_nothing_else() {
    let store = Store::open(Limits::default()).expect("opens");
    for sql in [
        "create table t as select 1",
        "create external table t stored as csv location '/etc/passwd'",
        "copy (select 1) to '/tmp/dash-seen.csv'",
        "insert into quotes select * from quotes",
        "set datafusion.execution.batch_size = 1",
        "select * from '/etc/passwd'",
        "select 1; select 2",
    ] {
        assert!(store.query(&ask(sql)).await.is_err(), "{sql}");
    }
    let why = store.query(&ask("select nothing from quotes")).await.err();
    assert!(why.is_some_and(|w| w.contains("nothing")));
}
