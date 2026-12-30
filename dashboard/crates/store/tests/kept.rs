//! What is kept: the rows of a stream that is cut, of a dashboard that dies
//! and starts again, and what the ceilings of memory, disk and time do.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use dash_model::board::Range;
use dash_model::event::{Event, Lost};
use dash_model::query::Ask;
use dash_store::{Engine, Limits, Moment, Store};
use datafusion::arrow::util::display::array_value_to_string;

fn ask(sql: &str) -> Ask {
    Ask {
        sql: sql.to_string(),
        range: Range::default(),
        points: 300,
        variables: Default::default(),
        rows: 100_000,
    }
}

/// The first row of an answer, as numbers.
async fn numbers(store: &Store, sql: &str) -> Vec<u64> {
    let answer = store.query(&ask(sql)).await.expect(sql);
    let batch = answer.batches.iter().find(|b| b.num_rows() > 0);
    let batch = batch.expect("a row");
    let value = |c| array_value_to_string(c, 0).expect("a value");
    let columns = batch.columns().iter();
    columns.map(|c| value(c).parse().unwrap_or(0)).collect()
}

/// An empty folder of this test's own.
fn folder(name: &str) -> PathBuf {
    let at = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = std::fs::remove_dir_all(&at);
    at
}

/// Opens the store of a folder whose last store is on its way out.
async fn open(limits: &Limits) -> Store {
    for _ in 0..500 {
        match Store::open(limits.clone()) {
            Ok(store) => return store,
            Err(why) => assert!(why.contains("another dashboard"), "{why}"),
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("the folder is still held");
}

/// Event `n`: a quote, and two steps of it.
fn event(n: u64) -> Event {
    let row = |v: serde_json::Value| v.as_object().cloned().expect("a row");
    let quote = row(serde_json::json!({"quote_id": format!("quote {n}"), "amount_in": n}));
    let step = row(serde_json::json!({"quote_id": format!("quote {n}"), "venue": "a venue"}));
    Event {
        n,
        at: 1_700_000_000_000_000 + n as i64 * 1_000,
        rows: [
            ("quotes".to_string(), vec![quote]),
            ("steps".to_string(), vec![step.clone(), step]),
        ]
        .into(),
    }
}

#[tokio::test]
async fn a_store_that_dies_goes_on_from_its_files_and_keeps_every_event_once() {
    let limits = Limits {
        folder: Some(folder("dies")),
        ..Limits::default()
    };
    let store = open(&limits).await;
    assert_eq!(store.cursor("r"), None);
    (1..=500).for_each(|n| store.put("r", "a", &event(n)));
    store.lost("r", "a", Lost { from: 501, to: 510 });
    store.flush();
    // These are in no file when it dies.
    (511..=600).for_each(|n| store.put("r", "a", &event(n)));
    let two = Store::open(limits.clone())
        .err()
        .expect("the folder is one's");
    assert!(two.contains("another dashboard"), "{two}");
    drop(store);

    let store = open(&limits).await;
    let cursor = store.cursor("r");
    assert_eq!(cursor, Some(("a".to_string(), 510)), "the loss too");
    (511..=700).for_each(|n| store.put("r", "a", &event(n)));
    let kept = "select count(*), count(distinct event), sum(amount_in) from quotes";
    let sum = (1..=700).sum::<u64>() - (501..=510).sum::<u64>();
    assert_eq!(numbers(&store, kept).await, [690, 690, sum]);
    let joined = "select count(*) from quotes join steps using (router, run, event)";
    assert_eq!(numbers(&store, joined).await, [1_380]);
    assert_eq!(
        numbers(&store, "select sum(events) from losses").await,
        [10]
    );
    let storage = store.storage();
    let quotes = storage.tables.iter().find(|t| t.table == "quotes");
    let quotes = quotes.expect("rows");
    assert_eq!((quotes.rows, quotes.from_ms), (690, 1_700_000_000_001));
    assert_eq!((storage.why.as_str(), storage.dropped), ("", 0));

    // A column of a newer router: none, in the files written before it.
    let mut wider = store.tables();
    let mut quotes = wider.remove(wider.iter().position(|t| t.name == "quotes").expect("it"));
    quotes.columns.drain(..4);
    quotes.columns.push(dash_model::table::Column {
        name: "mood".to_string(),
        kind: dash_model::table::Kind::Text,
        unit: String::new(),
        about: String::new(),
    });
    store.announce(&quotes).expect("a new column");
    let mut said = event(701);
    let row = &mut said.rows.get_mut("quotes").expect("a quote")[0];
    row.insert("mood".to_string(), "good".into());
    store.put("r", "a", &said);
    let moods = "select count(*), count(mood) from quotes";
    assert_eq!(numbers(&store, moods).await, [691, 1]);
    store.flush();
    drop(store);
    let store = open(&limits).await;
    assert_eq!(numbers(&store, moods).await, [691, 1], "from files alone");
}

#[tokio::test]
async fn the_ceilings_of_memory_and_disk_hold_and_the_oldest_rows_go() {
    let limits = Limits {
        folder: Some(folder("ceilings")),
        memory: 16 << 20,
        disk: 3 << 20,
        ..Limits::default()
    };
    let store = open(&limits).await;
    let (mut memory, mut disk) = (0, 0);
    for n in 1..=200_000 {
        store.put("r", "a", &event(n));
        if n % 500 == 0 {
            let s = store.storage();
            memory = memory.max(s.memory_bytes);
            disk = disk.max(s.disk_bytes);
        }
        // In turn: this loop is faster than a disk.
        if n % 2_000 == 0 {
            store.flush();
        }
    }
    store.flush();
    let s = store.storage();
    assert!(memory > 1 << 20 && memory <= s.memory_most, "{memory}");
    assert!(disk > 2 << 20 && disk <= s.disk_most, "{disk}");
    assert!(s.disk_bytes <= s.disk_most, "{s:?}");
    assert_eq!((s.why.as_str(), s.dropped), ("", 0));
    // What the folder has is what is said, and the files gone are gone.
    let mut there = 0;
    for part in std::fs::read_dir(limits.folder.clone().expect("one").join("rows")).expect("it") {
        for file in std::fs::read_dir(part.expect("a part").path()).expect("its files") {
            there += file.and_then(|f| f.metadata()).expect("a file").len();
        }
    }
    assert_eq!(there, s.disk_bytes);
    // The newest rows are whole, from the files and the memory together.
    let kept = numbers(
        &store,
        "select count(*), max(event) - min(event) + 1, max(event) from quotes",
    )
    .await;
    assert_eq!(kept[0], kept[1], "no hole");
    assert_eq!(kept[2], 200_000);
    assert!((10_000..200_000).contains(&kept[0]), "{}", kept[0]);
}

/// **What a store gave up is not deleted under the next one**: a reader that
/// outlives its store leaves the files to whoever opened the folder since.
/// One that ends before the store takes them with it.
#[tokio::test]
async fn a_reader_that_outlives_its_store_deletes_nothing_of_the_next() {
    let limits = Limits {
        folder: Some(folder("outlives")),
        // Less than a part is taken to need: each one written gives up those
        // before it.
        disk: 64 << 10,
        ..Limits::default()
    };
    let rows = limits.folder.clone().expect("one").join("rows");
    let parts = || std::fs::read_dir(&rows).expect("it").count();
    let store = open(&limits).await;
    let read = |store: &Store| store.moment("select * from quotes");
    let kept = "select count(*), min(event), max(event) from quotes";
    store.put("r", "a", &event(1));
    store.flush();
    let first = read(&store);
    store.put("r", "a", &event(2));
    store.flush();
    assert_eq!(
        numbers(&store, kept).await,
        [1, 2, 2],
        "the first is given up"
    );
    assert_eq!(parts(), 2, "its reader has it still");
    drop(first);
    assert_eq!(parts(), 1, "and it goes with its reader");

    let second = read(&store);
    store.put("r", "a", &event(3));
    store.flush();
    assert_eq!(numbers(&store, kept).await, [1, 3, 3], "the second is too");
    drop(store);
    let store = open(&limits).await;
    assert_eq!(numbers(&store, kept).await, [2, 2, 3], "both are its own");
    drop(second);
    assert_eq!(numbers(&store, kept).await, [2, 2, 3], "and stay");
    // They are held to the ceiling as any.
    store.put("r", "a", &event(4));
    store.flush();
    assert_eq!(numbers(&store, kept).await, [1, 4, 4]);
    assert_eq!(parts(), 1);
}

#[tokio::test]
async fn where_a_new_stream_is_goes_to_a_file_at_once() {
    let limits = Limits {
        folder: Some(folder("new")),
        ..Limits::default()
    };
    let store = open(&limits).await;
    store.put("r", "a", &event(7));
    let began = Instant::now();
    while store.storage().disk_bytes == 0 {
        assert!(began.elapsed() < Duration::from_secs(30), "no file");
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    drop(store);
    let store = open(&limits).await;
    assert_eq!(store.cursor("r"), Some(("a".to_string(), 7)));
}

#[tokio::test]
async fn with_no_folder_the_newest_rows_stay_in_memory() {
    let store = Store::open(Limits {
        memory: 16 << 20,
        ..Limits::default()
    })
    .expect("opens");
    (1..=100_000).for_each(|n| store.put("r", "a", &event(n)));
    let s = store.storage();
    assert!(s.memory_bytes <= s.memory_most, "{s:?}");
    assert_eq!((s.disk_bytes, s.dropped), (0, 0));
    let kept = numbers(&store, "select count(*), max(event) from quotes").await;
    assert!(kept[0] > 5_000 && kept[0] < 100_000, "{}", kept[0]);
    assert_eq!(kept[1], 100_000);
}

#[tokio::test]
async fn a_folder_that_cannot_be_written_is_told_and_rows_go_on() {
    let limits = Limits {
        folder: Some(folder("full")),
        ..Limits::default()
    };
    let store = open(&limits).await;
    // A file where the parts would be written: what a full disk does.
    let writing = limits.folder.expect("one").join("writing");
    std::fs::write(&writing, "").expect("a file");
    store.put("r", "a", &event(1));
    store.flush();
    let told = store.storage();
    assert!(!told.why.is_empty() && told.disk_bytes == 0, "{told:?}");
    assert_eq!(numbers(&store, "select count(*) from quotes").await, [1]);
    std::fs::remove_file(&writing).expect("room again");
    store.flush();
    let told = store.storage();
    assert!(told.why.is_empty() && told.disk_bytes > 0, "{told:?}");
}

#[tokio::test]
async fn a_query_is_held_to_its_memory_and_the_next_one_runs() {
    let limits = Limits {
        memory: 32 << 20,
        query: Duration::from_secs(600),
        ..Limits::default()
    };
    let store = Store::open(limits).expect("opens");
    store.put("r", "a", &event(1));
    let wide = "x".repeat(1_000);
    let wide = format!("select concat(value, '{wide}') from generate_series(1, 90000)");
    for large in [
        "select count(*) from (select distinct value * 7 % 4999999 from generate_series(1, 5000000))",
        &wide,
    ] {
        let why = store.query(&ask(large)).await.err().expect(large);
        assert!(why.contains("memory"), "{why}");
    }
    assert_eq!(numbers(&store, "select count(*) from quotes").await, [1]);
}

#[tokio::test]
async fn a_moment_goes_to_another_process_whole() {
    let limits = Limits {
        folder: Some(folder("moment")),
        ..Limits::default()
    };
    let store = open(&limits).await;
    (1..=500).for_each(|n| store.put("r", "a", &event(n)));
    store.flush();
    (501..=600).for_each(|n| store.put("r", "a", &event(n)));
    let sql = "select count(*), sum(amount_in) from quotes";
    let written = store.moment(sql).write().expect("writes");
    let there = Moment::read(&written).expect("reads");
    let engine = Engine::new(16 << 20, 1).expect("an engine");
    let answer = engine.answer(&ask(sql), there).await.expect("answers");
    let words = |c| array_value_to_string(answer.batches[0].column(c), 0).expect("a value");
    assert_eq!((words(0), words(1)), ("600".into(), "180300".into()));
    assert_eq!(answer.tables, ["quotes"]);
}

#[tokio::test]
async fn an_answer_is_cut_where_it_is_asked_to_be() {
    let store = Store::open(Limits::default()).expect("opens");
    let mut asked = ask("select value from generate_series(1, 150000)");
    let rows = |a: &dash_store::Answer| a.batches.iter().map(|b| b.num_rows()).sum::<usize>();
    let answer = store.query(&asked).await.expect("answers");
    assert_eq!((rows(&answer), answer.cut), (100_000, true));
    asked.rows = 200_000;
    let answer = store.query(&asked).await.expect("answers");
    assert_eq!((rows(&answer), answer.cut), (150_000, false));
}
