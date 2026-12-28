//! **The stream's protocol, as a state machine**: a client's messages
//! answered with today's frames, byte for byte; a subscription's quote due
//! at once, at its ring or its refresh, never sooner than its step, and
//! not again while it is being made; pushed when what the client sees
//! changed, at the heartbeat, and always the first time, so that a late
//! subscriber gets the current quote; an answer only to the subscription
//! its quote was started for; a 400 ends its subscription.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::json;

use dad_api::codes::Code;
use dad_api::parse::{Refused, Reply, Written};
use dad_api::shapes::{ErrorBody, QuoteResponse};
use dad_api::stream::{Connection, Due, Frame, Priced, Rules, Seats};
use dad_api::{English, Said};

fn golden(path: &str) -> String {
    let at = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/golden")
        .join(path);
    std::fs::read_to_string(&at).unwrap_or_else(|e| panic!("{}: {e}", at.display()))
}

fn quote(name: &str) -> QuoteResponse {
    serde_json::from_str(&golden(&format!("answers/{name}"))).unwrap()
}

const SOL: &str = "So11111111111111111111111111111111111111112";
const USDC: &str = "EPjFWdd5AufqSSqeM2qN1xzybapC8G4wEGGkZwyTDt1v";

fn subscribe_for(id: &str, amount: &str) -> String {
    json!({"op": "subscribe", "id": id, "inputMint": SOL, "outputMint": USDC, "amount": amount})
        .to_string()
}

fn subscribe(id: &str) -> String {
    subscribe_for(id, "1000000000")
}

fn connection(rules: Rules) -> (Connection, Arc<Seats>) {
    let seats = Seats::new(rules.in_all);
    (Connection::new(rules, Arc::clone(&seats)), seats)
}

fn due(c: &Connection, now: u64) -> Vec<(String, Due)> {
    c.due(now).map(|(s, d)| (s.id().to_string(), d)).collect()
}

fn refusal(refused: Refused, quote_id: &str) -> Reply {
    refused.reply(&English, Some(quote_id))
}

/// When `id`'s quote is next due.
fn due_at(c: &Connection, id: &str) -> u64 {
    c.subscriptions()
        .iter()
        .find(|s| s.id() == id)
        .and_then(|s| s.next(c.rules()))
        .unwrap_or_else(|| panic!("{id} is not to be quoted"))
        .0
}

/// **A turn of `id`**: its quote started when it is next due, answered
/// `took` later. The frame pushed, and when it was answered.
fn turn(
    c: &mut Connection,
    id: &str,
    priced: Priced<'_>,
    slot: u64,
    took: u64,
) -> (Option<Frame>, u64) {
    let at = due_at(c, id);
    let run = c.start(id, at).unwrap();
    (c.answered(run, priced, slot, at + took), at + took)
}

/// **Every frame is written as it was**: the client's golden messages
/// answered, and quotes and a refusal pushed, give the golden frames byte
/// for byte; a quote's `data` is `/quote`'s body as it was written.
#[test]
fn every_frame_is_written_as_today() {
    let frames = golden("answers/stream-frames.jsonl");
    let frames: Vec<&str> = frames.lines().collect();
    let asked = golden("requests/stream-client.jsonl");
    let asked: Vec<&str> = asked.lines().collect();
    let (mut c, _) = connection(Rules {
        per_connection: 2,
        ..Rules::DEFAULT
    });

    let subscribed = c.receive(asked[0], 0);
    assert_eq!(subscribed.op, "subscribed");
    assert_eq!(subscribed.text, frames[0]);
    let s1 = &c.subscriptions()[0];
    assert_eq!((s1.id(), s1.step_ms()), ("s1", 250));
    assert_eq!(s1.ask().amount, 1_000_000_000);
    assert_eq!(s1.ask().include_dex, ["Kit Vaults"]);

    let exact_in = quote("quote-exact-in.json");
    let (pushed, _) = turn(&mut c, "s1", Priced::Quote(&exact_in), 412_000_123, 5);
    let pushed = pushed.unwrap();
    assert_eq!(pushed.op, "quote");
    assert_eq!(pushed.text, frames[1]);
    // The refusal as a stream writes it, with no code: its bytes
    // are the frame's data as they are.
    let no_route = Reply {
        status: 404,
        code: Code::NoPool,
        body: Written::Error(ErrorBody {
            error: "declined".into(),
            reason: "no_route".into(),
            quote_id: Some("5f3c2a1000000010".into()),
            code: None,
            account: None,
            accounts: None,
            venue: None,
            measure: None,
            limit: None,
            against: None,
        }),
    };
    let (pushed, _) = turn(&mut c, "s1", Priced::Refused(&no_route), 412_000_130, 5);
    let pushed = pushed.unwrap();
    assert_eq!(pushed.op, "no_quote");
    assert_eq!(pushed.text, frames[2]);

    // An id with a quote in it, its seventh push.
    let mut two: serde_json::Value = serde_json::from_str(asked[1]).unwrap();
    two["id"] = json!("s\"2");
    assert_eq!(
        c.receive(&two.to_string(), 400).text,
        r#"{"op":"subscribed","id":"s\"2"}"#
    );
    assert_eq!(c.subscriptions()[1].step_ms(), 150);
    let exact_out = quote("quote-exact-out.json");
    for n in 1..7u64 {
        let mut earlier = exact_out.clone();
        earlier.in_amount = (608_581_331 + n).to_string();
        let (pushed, _) = turn(&mut c, "s\"2", Priced::Quote(&earlier), 412_000_131 + n, 5);
        assert!(pushed.is_some());
    }
    let (seventh, _) = turn(&mut c, "s\"2", Priced::Quote(&exact_out), 412_000_140, 5);
    assert_eq!(c.subscriptions()[1].seq(), 7);
    assert_eq!(seventh.unwrap().text, frames[3]);

    // Two live on a connection that holds two: the third is refused.
    assert_eq!(c.receive(asked[2], 9_000).text, frames[6]);
    assert_eq!(c.receive(asked[3], 9_000).text, frames[4]);
    assert_eq!(c.receive(asked[4], 9_000).text, frames[5]);
    assert_eq!(c.receive("hello", 9_000).text, frames[7]);
    assert_eq!(
        c.subscriptions().iter().map(|s| s.id()).collect::<Vec<_>>(),
        ["s\"2"]
    );
    // The third subscription of the golden reads, its step as asked.
    let (mut other, _) = connection(Rules::DEFAULT);
    assert_eq!(other.receive(asked[2], 0).op, "subscribed");
    assert_eq!(other.subscriptions()[0].step_ms(), 400);
    assert_eq!(other.subscriptions()[0].ask().amount, 7);
}

/// **A late subscriber gets the current quote**: a subscription is due as
/// soon as it is made, and its first quote is pushed whether or not
/// anything moved since another subscriber was answered the same; so is a
/// subscription that replaced its id, its `seq` from one again.
#[test]
fn a_late_subscriber_gets_the_current_quote() {
    let seats = Seats::new(16);
    let mut early = Connection::new(Rules::DEFAULT, Arc::clone(&seats));
    let current = quote("quote-exact-in.json");
    early.receive(&subscribe("s1"), 0);
    assert_eq!(due(&early, 0), [("s1".to_string(), Due::Search)]);
    let (first, _) = turn(&mut early, "s1", Priced::Quote(&current), 412_000_123, 10);
    let first = first.unwrap();
    // The same offer again, nothing changed: nothing is pushed.
    let (again, _) = turn(&mut early, "s1", Priced::Quote(&current), 412_000_123, 10);
    assert!(again.is_none());

    // Another connection, subscribed later to the same quote, which has
    // not changed since: it is due at once and gets it.
    let mut late = Connection::new(Rules::DEFAULT, Arc::clone(&seats));
    assert_eq!(late.receive(&subscribe("s1"), 2_000).op, "subscribed");
    assert_eq!(late.next_due(), Some(2_000));
    assert_eq!(due(&late, 2_000), [("s1".to_string(), Due::Search)]);
    let run = late.start("s1", 2_000).unwrap();
    let got = late
        .answered(run, Priced::Quote(&current), 412_000_123, 2_010)
        .expect("a late subscriber gets the current quote");
    assert_eq!(got.text, first.text);
    assert_eq!(late.subscriptions()[0].seq(), 1);

    // A subscription replaced on its id is a new one: due at once, its
    // quote pushed though it did not change, its seq from one.
    assert_eq!(early.receive(&subscribe("s1"), 3_000).op, "subscribed");
    assert_eq!(early.subscriptions().len(), 1);
    assert_eq!(seats.taken(), 2);
    assert_eq!(due(&early, 3_000), [("s1".to_string(), Due::Search)]);
    let run = early.start("s1", 3_000).unwrap();
    let replaced = early
        .answered(run, Priced::Quote(&current), 412_000_123, 3_010)
        .expect("a replaced subscription gets the current quote");
    assert_eq!(replaced.text, first.text);
}

/// **An answer goes only to the subscription its quote was started
/// for**: a quote made for an ask the client replaced is not pushed for
/// the new one, whose own first quote is due at its `subscribed`; an old
/// ask's 400 ends nothing; a run answered twice, or for an id
/// unsubscribed and subscribed again, is dropped.
#[test]
fn an_answer_goes_only_to_the_subscription_it_was_started_for() {
    let (mut c, seats) = connection(Rules::DEFAULT);
    c.receive(&subscribe_for("s1", "1000000000"), 0);
    let old = c.start("s1", 0).unwrap();
    assert_eq!(c.of(&old).unwrap().ask().amount, 1_000_000_000);
    // The client changes the amount while the quote is made.
    assert_eq!(c.receive(&subscribe_for("s1", "7"), 10).op, "subscribed");
    assert!(c.of(&old).is_none());
    let first_ask = quote("quote-exact-in.json");
    assert!(c
        .answered(old, Priced::Quote(&first_ask), 412_000_123, 20)
        .is_none());
    // The new ask is due at its `subscribed`, and is pushed as itself.
    assert_eq!(c.next_due(), Some(10));
    assert_eq!(due(&c, 20), [("s1".to_string(), Due::Search)]);
    let run = c.start("s1", 20).unwrap();
    assert_eq!(c.of(&run).unwrap().ask().amount, 7);
    let mut seven = quote("quote-exact-out.json");
    seven.in_amount = "7".into();
    let pushed = c
        .answered(run, Priced::Quote(&seven), 412_000_124, 30)
        .unwrap();
    assert!(
        pushed.text.starts_with(r#"{"op":"quote","id":"s1","seq":1,"slot":412000124,"data":{"inputMint":"So11111111111111111111111111111111111111112","inAmount":"7","#),
        "{}",
        pushed.text
    );
    // The same run answered again is no answer, whatever it says.
    let mut other = seven.clone();
    other.in_amount = "8".into();
    assert!(c
        .answered(run, Priced::Quote(&other), 412_000_125, 40)
        .is_none());
    assert_eq!(c.subscriptions()[0].seq(), 1);
    assert_eq!(c.next_due(), Some(1_030));

    // A bad ask fixed while its 400 is in flight: the 400 ends nothing.
    let mut bad: serde_json::Value = serde_json::from_str(&subscribe_for("s2", "1000")).unwrap();
    bad["slippageBps"] = json!(20_000);
    c.receive(&bad.to_string(), 100);
    let wrong = c.start("s2", 100).unwrap();
    assert_eq!(
        c.receive(&subscribe_for("s2", "1000"), 110).op,
        "subscribed"
    );
    let said = refusal(Refused::bad("slippageBps above 10000"), "0000000000000003");
    assert!(c.answered(wrong, Priced::Refused(&said), 9, 120).is_none());
    assert_eq!(
        c.subscriptions().iter().map(|s| s.id()).collect::<Vec<_>>(),
        ["s1", "s2"]
    );
    assert_eq!(seats.taken(), 2);
    assert_eq!(due(&c, 120), [("s2".to_string(), Due::Search)]);

    // Unsubscribed and subscribed again while a quote is made: another
    // subscription, which the old run's answer does not reach.
    let gone = c.start("s2", 120).unwrap();
    c.receive(r#"{"op":"unsubscribe","id":"s2"}"#, 130);
    c.receive(&subscribe_for("s2", "1000"), 140);
    assert!(c
        .answered(gone, Priced::Quote(&first_ask), 9, 150)
        .is_none());
    assert_eq!(c.subscriptions()[1].seq(), 0);
    assert_eq!(c.next_due(), Some(140));
}

/// **A run reaches no subscription of another connection**: subscriptions
/// take their serials from the process's seats, so two connections'
/// subscriptions on the same id, both in flight, take only their own
/// runs.
#[test]
fn a_run_reaches_no_other_connection() {
    let seats = Seats::new(16);
    let mut a = Connection::new(Rules::DEFAULT, Arc::clone(&seats));
    let mut b = Connection::new(Rules::DEFAULT, Arc::clone(&seats));
    a.receive(&subscribe("s1"), 0);
    b.receive(&subscribe("s1"), 0);
    let of_a = a.start("s1", 0).unwrap();
    let of_b = b.start("s1", 0).unwrap();
    assert!(b.of(&of_a).is_none());
    let q = quote("quote-exact-in.json");
    assert!(b.answered(of_a, Priced::Quote(&q), 1, 10).is_none());
    assert_eq!(b.subscriptions()[0].seq(), 0);
    assert!(b.answered(of_b, Priced::Quote(&q), 1, 10).is_some());
    assert!(a.answered(of_b, Priced::Quote(&q), 1, 10).is_none());
    assert!(a.answered(of_a, Priced::Quote(&q), 1, 10).is_some());
}

/// **A subscription whose quote is being made is not due again**: `due`
/// and `next_due` skip it until its answer, `start` will not start it
/// twice, and its next due time is never before that answer, however
/// slow the quote was.
#[test]
fn a_subscription_is_not_due_while_its_quote_is_made() {
    let (mut c, _) = connection(Rules::DEFAULT);
    let q = quote("quote-exact-in.json");
    c.receive(&subscribe("s1"), 0);
    turn(&mut c, "s1", Priced::Quote(&q), 1, 10);
    c.ring("s1", 200);
    assert_eq!(due(&c, 200), [("s1".to_string(), Due::Reprice)]);
    let run = c.start("s1", 200).unwrap();
    assert_eq!(run.due, Due::Reprice);
    for now in [200, 201, 230, 279, 10_000] {
        assert!(due(&c, now).is_empty(), "{now}");
        assert_eq!(c.next_due(), None, "{now}");
        assert!(c.start("s1", now).is_none(), "{now}");
    }
    // Rung while it is made, and answered late: due at once, not before.
    c.ring("s1", 210);
    c.answered(run, Priced::Quote(&q), 2, 400);
    assert_eq!(c.next_due(), Some(400));
    assert_eq!(due(&c, 400), [("s1".to_string(), Due::Reprice)]);
    // Another subscription is listed while one is made.
    c.receive(&subscribe("s2"), 400);
    let made = c.start("s1", 400).unwrap();
    assert_eq!(due(&c, 400), [("s2".to_string(), Due::Search)]);
    assert_eq!(c.next_due(), Some(400));
    c.start("s2", 400).unwrap();
    assert_eq!(c.next_due(), None);
    c.answered(made, Priced::Quote(&q), 3, 450);
    assert!(c.next_due().is_some_and(|at| at >= 450));
}

/// **A 400 ends its subscription**: its `no_quote` is pushed and the
/// subscription is gone, its seat given back, nothing due for it; every
/// other refusal keeps it, and it is asked again.
#[test]
fn a_400_ends_a_subscription() {
    let (mut c, seats) = connection(Rules::DEFAULT);
    c.receive(&subscribe("s1"), 0);
    c.receive(&subscribe("s2"), 0);
    assert_eq!(seats.taken(), 2);
    let no_route = refusal(Refused::new(Code::NoPool, ""), "0000000000000001");
    let (pushed, _) = turn(&mut c, "s1", Priced::Refused(&no_route), 7, 10);
    let pushed = pushed.unwrap();
    assert!(pushed.text.contains(r#""status":404"#), "{}", pushed.text);
    let red = refusal(
        Refused::not_ready(vec![Said {
            code: Code::StoreCold,
            name: None,
            detail: String::new(),
        }]),
        "0000000000000002",
    );
    let (pushed, _) = turn(&mut c, "s1", Priced::Refused(&red), 8, 10);
    assert!(pushed.is_some());
    assert_eq!(c.subscriptions().len(), 2);

    let wrong = refusal(Refused::bad("slippageBps above 10000"), "0000000000000003");
    let (last, at) = turn(&mut c, "s1", Priced::Refused(&wrong), 9, 10);
    assert_eq!(
        last.unwrap().text,
        r#"{"op":"no_quote","id":"s1","seq":3,"slot":9,"status":400,"data":{"error":"bad_request","reason":"slippageBps above 10000","quoteId":"0000000000000003"}}"#
    );
    assert_eq!(
        c.subscriptions().iter().map(|s| s.id()).collect::<Vec<_>>(),
        ["s2"]
    );
    assert_eq!(seats.taken(), 1);
    assert!(due(&c, 99_999).iter().all(|(id, _)| id != "s1"));
    assert!(c.start("s1", at + 1_000).is_none());
    assert!(!c.ring("s1", at + 1_000));
    // A first answer that is a 400 is pushed, and ends it too.
    let (gone, _) = turn(&mut c, "s2", Priced::Refused(&wrong), 9, 10);
    assert!(gone
        .unwrap()
        .text
        .starts_with(r#"{"op":"no_quote","id":"s2","seq":1,"#));
    assert!(c.subscriptions().is_empty());
    assert_eq!(seats.taken(), 0);
    assert_eq!(c.next_due(), None);
}

/// **When a quote is due**: at a ring, never sooner than its step after
/// the last quote started, rings within the step made one; a full search
/// at the refresh after the last search, rung or not; a ring that came
/// while a quote was made kept for the next.
#[test]
fn a_quote_is_due_at_its_ring_or_its_refresh_never_sooner_than_its_step() {
    let (mut c, _) = connection(Rules::DEFAULT);
    let q = quote("quote-exact-in.json");
    c.receive(&subscribe("s1"), 0);
    turn(&mut c, "s1", Priced::Quote(&q), 1, 10);
    assert_eq!(c.next_due(), Some(1_010));
    assert!(due(&c, 1_009).is_empty());
    assert!(c.ring("s1", 20));
    assert!(c.ring("s1", 30));
    assert_eq!(c.next_due(), Some(150));
    assert!(due(&c, 149).is_empty());
    assert!(c.start("s1", 149).is_none());
    assert_eq!(due(&c, 150), [("s1".to_string(), Due::Reprice)]);
    let run = c.start("s1", 150).unwrap();
    assert_eq!(run.due, Due::Reprice);
    c.answered(run, Priced::Quote(&q), 2, 160);
    // Rung again and again, a full search still comes at the refresh after
    // the last search.
    for at in [200, 400, 600, 800] {
        c.ring("s1", at);
        let when = c.next_due().unwrap();
        assert!(when >= at && when < 1_010, "{at}: {when}");
        assert_eq!(due(&c, when), [("s1".to_string(), Due::Reprice)]);
        let run = c.start("s1", when).unwrap();
        c.answered(run, Priced::Quote(&q), 3, when + 5);
    }
    assert_eq!(c.next_due(), Some(1_010));
    assert_eq!(due(&c, 1_010), [("s1".to_string(), Due::Search)]);
    // A ring while the search runs is kept for after it.
    let search = c.start("s1", 1_010).unwrap();
    assert_eq!(search.due, Due::Search);
    c.ring("s1", 1_015);
    c.answered(search, Priced::Quote(&q), 4, 1_020);
    assert_eq!(c.next_due(), Some(1_160));
    assert_eq!(due(&c, 1_160), [("s1".to_string(), Due::Reprice)]);
    // A ring before the quote started is spent by it.
    c.ring("s1", 1_100);
    let run = c.start("s1", 1_160).unwrap();
    c.answered(run, Priced::Quote(&q), 5, 1_170);
    assert_eq!(c.next_due(), Some(2_020));
    // A step asked for holds rings back as long.
    let (mut slow, _) = connection(Rules::DEFAULT);
    let mut asked: serde_json::Value = serde_json::from_str(&subscribe("s1")).unwrap();
    asked["minIntervalMs"] = json!(60_000);
    slow.receive(&asked.to_string(), 0);
    assert_eq!(slow.subscriptions()[0].step_ms(), 5_000);
    turn(&mut slow, "s1", Priced::Quote(&q), 1, 10);
    slow.ring("s1", 20);
    assert_eq!(slow.next_due(), Some(5_000));
    assert_eq!(due(&slow, 5_000), [("s1".to_string(), Due::Search)]);
}

/// **What is pushed**: a change of what the client sees, at the heartbeat
/// an unchanged quote, and never a change of what every quote changes (its
/// id, ticket, time, slots), nor alone of what the stream has never looked
/// at (a step's `unverified`).
#[test]
fn a_quote_is_pushed_on_change_and_at_the_heartbeat() {
    let (mut c, _) = connection(Rules::DEFAULT);
    let q = quote("quote-exact-in.json");
    c.receive(&subscribe("s1"), 0);
    let (first, pushed_at) = turn(&mut c, "s1", Priced::Quote(&q), 1, 10);
    assert!(first.is_some());
    let mut same = q.clone();
    same.quote_id = Some("00000000000000ff".into());
    same.route_ticket = None;
    same.time_taken = 0.5;
    same.context_slot = Some(1);
    same.route_plan[0].swap_info.state_slot = Some(99);
    same.route_plan[1].swap_info.unverified = Some(true);
    let mut at = pushed_at;
    while due_at(&c, "s1") < pushed_at + 5_000 - 10 {
        let (pushed, now) = turn(&mut c, "s1", Priced::Quote(&same), 2, 10);
        assert!(pushed.is_none(), "{now}");
        at = now;
    }
    assert!(at > pushed_at + 3_000);
    let (beat, now) = turn(&mut c, "s1", Priced::Quote(&same), 3, 10);
    assert!(now - pushed_at >= 5_000);
    assert!(beat
        .unwrap()
        .text
        .starts_with(r#"{"op":"quote","id":"s1","seq":2,"slot":3,"#));
    type Change = fn(&mut QuoteResponse);
    let changes: [Change; 7] = [
        |q| q.out_amount = "1".into(),
        |q| q.other_amount_threshold = "1".into(),
        |q| q.price_impact_pct = "0.5".into(),
        |q| q.flags = Some(vec!["migrating".into()]),
        |q| {
            q.route_plan[0].swap_info.amm_key =
                "8QqvWRaWKB4vxn3UPzu2SNKTpnt5Bgnf3JYdZXFSm9ia".into()
        },
        |q| q.route_plan[1].swap_info.in_amount = "2".into(),
        |q| q.route_plan[0].bps = Some(9_999),
    ];
    let mut seq = 2;
    for (n, change) in changes.into_iter().enumerate() {
        let mut changed = same.clone();
        change(&mut changed);
        let (pushed, _) = turn(&mut c, "s1", Priced::Quote(&changed), 4, 10);
        assert!(pushed.is_some(), "{n}");
        seq += 1;
        assert_eq!(c.subscriptions()[0].seq(), seq);
        // Back to the offer before: a change again.
        let (pushed, _) = turn(&mut c, "s1", Priced::Quote(&same), 4, 10);
        assert!(pushed.is_some(), "{n}");
        seq += 1;
    }
    // A refusal is the same while its status and words are, whatever its
    // quote id.
    let first = refusal(Refused::new(Code::NoPool, ""), "0000000000000001");
    let second = refusal(Refused::new(Code::NoPool, ""), "0000000000000002");
    assert!(turn(&mut c, "s1", Priced::Refused(&first), 5, 10)
        .0
        .is_some());
    assert!(turn(&mut c, "s1", Priced::Refused(&second), 5, 10)
        .0
        .is_none());
    let other = refusal(Refused::new(Code::NoDepth, ""), "0000000000000003");
    assert!(turn(&mut c, "s1", Priced::Refused(&other), 5, 10)
        .0
        .is_some());
}

/// **Seats and a connection's own bound**: past the process's seats a
/// subscription is refused with its id, past the connection's too; a
/// replaced id takes no second seat; an unsubscribe or a dropped
/// connection gives its seats back; a message or a subscription that does
/// not read is answered in ASCII, a live id it named dropped.
#[test]
fn subscriptions_are_bounded_and_misread_messages_answered() {
    let rules = Rules {
        per_connection: 2,
        in_all: 3,
        ..Rules::DEFAULT
    };
    let seats = Seats::new(rules.in_all);
    let mut a = Connection::new(rules, Arc::clone(&seats));
    let mut b = Connection::new(rules, Arc::clone(&seats));
    assert_eq!(a.receive(&subscribe("1"), 0).op, "subscribed");
    assert_eq!(a.receive(&subscribe("2"), 0).op, "subscribed");
    assert_eq!(
        a.receive(&subscribe("3"), 0).text,
        r#"{"op":"error","id":"3","message":"too many subscriptions on this connection"}"#
    );
    assert_eq!(a.receive(&subscribe("2"), 0).op, "subscribed");
    assert_eq!(b.receive(&subscribe("1"), 0).op, "subscribed");
    assert_eq!(seats.taken(), 3);
    assert_eq!(
        b.receive(&subscribe("2"), 0).text,
        r#"{"op":"error","id":"2","message":"the router is at its stream capacity"}"#
    );
    assert_eq!(
        a.receive(r#"{"op":"unsubscribe","id":"1"}"#, 0).text,
        r#"{"op":"unsubscribed","id":"1"}"#
    );
    assert_eq!(b.receive(&subscribe("2"), 0).op, "subscribed");
    drop(b);
    assert_eq!(seats.taken(), 1);
    // An unsubscribe of an id that is not live is answered the same.
    assert_eq!(
        a.receive(r#"{"op":"unsubscribe","id":"9"}"#, 0).text,
        r#"{"op":"unsubscribed","id":"9"}"#
    );

    // A subscription whose fields do not read: its id named, and the one
    // it would have replaced is gone.
    let mut bad: serde_json::Value = serde_json::from_str(&subscribe("2")).unwrap();
    bad["amount"] = json!("x");
    let said = a.receive(&bad.to_string(), 0);
    assert_eq!(said.op, "error");
    assert!(
        said.text
            .starts_with(r#"{"op":"error","id":"2","message":"bad subscribe: "#),
        "{}",
        said.text
    );
    assert!(a.subscriptions().is_empty());
    assert_eq!(seats.taken(), 0);
    for text in [
        r#"{"op":"subscribe"}"#,
        // An op in another script, as JSON escapes it.
        r#"{"op":"d\u00e9part"}"#,
        r#"{"id":"1"}"#,
        "\u{e9}",
    ] {
        let said = a.receive(text, 0);
        assert!(
            said.text
                .starts_with(r#"{"op":"error","message":"bad message: "#),
            "{}",
            said.text
        );
        assert!(said.text.is_ascii(), "{}", said.text);
    }
    assert_eq!(
        a.receive(r#"{"op":"subscribe"}"#, 0).text,
        r#"{"op":"error","message":"bad message: missing field `id`"}"#
    );
}

/// **An SSE stream** is one subscription from the query, `minIntervalMs`
/// beside it, due at once; a query that does not read is its 400, a full
/// process its 503.
#[test]
fn an_sse_stream_is_one_subscription_from_the_query() {
    let seats = Seats::new(1);
    let pairs = [
        ("inputMint", SOL),
        ("outputMint", USDC),
        ("amount", "1000"),
        ("minIntervalMs", "400"),
    ];
    let c = Connection::sse(pairs, Rules::DEFAULT, Arc::clone(&seats), 0).unwrap();
    assert_eq!(c.subscriptions().len(), 1);
    let only = &c.subscriptions()[0];
    assert_eq!(
        (only.id(), only.step_ms(), only.ask().amount),
        ("sse", 400, 1_000)
    );
    assert_eq!(due(&c, 0), [("sse".to_string(), Due::Search)]);
    let full = Connection::sse(pairs, Rules::DEFAULT, Arc::clone(&seats), 0).unwrap_err();
    let reply = full.reply(&English, None);
    assert_eq!(
        (reply.status, String::from_utf8(reply.to_vec()).unwrap()),
        (
            503,
            r#"{"error":"stream_capacity","reason":"the router is at its stream capacity"}"#.into()
        )
    );
    drop(c);
    let wrong = Connection::sse(
        [("inputMint", SOL), ("outputMint", USDC), ("amount", "x")],
        Rules::DEFAULT,
        Arc::clone(&seats),
        0,
    )
    .unwrap_err();
    assert_eq!(wrong.code, Code::BadRequest);
    assert_eq!(wrong.reply(&English, None).status, 400);
    assert_eq!(seats.taken(), 0);
    let unread_step = [
        ("inputMint", SOL),
        ("outputMint", USDC),
        ("amount", "1000"),
        ("minIntervalMs", "soon"),
    ];
    let c = Connection::sse(unread_step, Rules::DEFAULT, seats, 0).unwrap();
    assert_eq!(c.subscriptions()[0].step_ms(), 150);
}
