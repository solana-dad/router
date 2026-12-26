//! The made-up build runs, its parts beside the public ones, asked over
//! HTTP as the browser and any other program ask it.

use std::time::Duration;

use dash_server::{Settings, Site};
use dash_store::Store;
use serde_json::{json, Value};

#[tokio::test]
async fn a_build_adds_a_table_and_a_board_and_patches_nothing() {
    let mut settings = Settings::read(["--data", "none"].map(String::from)).expect("reads");
    settings.program = env!("CARGO_BIN_EXE_dash-seam").into();
    let store = Store::open(settings.limits.clone()).expect("opens");
    let app = dash_server::start(dash_seam::parts(Site(&[])), &settings, &store).expect("starts");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
        .await
        .expect("a port");
    let at = format!("http://{}", listener.local_addr().expect("an address"));
    tokio::spawn(async move { axum::serve(listener, app).await });

    let get = |path: &str| {
        let url = format!("{at}{path}");
        async move { reqwest::get(url).await.expect("answers") }
    };
    let boards: Value = get("/api/boards").await.json().await.expect("reads");
    let names: Vec<&str> = (boards.as_array().expect("a list").iter())
        .filter_map(|b| b["name"].as_str())
        .collect();
    assert_eq!(names[..2], ["tides", "monitoring"], "its own come first");
    assert_eq!(get("/api/boards/none").await.status(), 404);

    tokio::time::sleep(Duration::from_millis(1_200)).await;
    let ask =
        json!({"sql": "select router, port, height from tides where at between $from and $to"});
    let answer = reqwest::Client::new()
        .post(format!("{at}/api/query?format=json"))
        .json(&ask)
        .send()
        .await
        .expect("answers");
    let rows: Vec<Value> = answer.json().await.expect("reads");
    assert!(rows.len() >= 2, "{rows:?}");
    assert_eq!(
        (&rows[0]["router"], &rows[0]["port"]),
        (&json!("sea"), &json!("north"))
    );
    let tables: Value = get("/api/tables").await.json().await.expect("reads");
    assert!(tables
        .as_array()
        .expect("a list")
        .iter()
        .any(|t| t["name"] == "tides"));
}
