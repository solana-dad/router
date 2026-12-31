//! **Every quote the router answers has its record, and none is served
//! without it**, end to end: ten thousand quotes, ten
//! thousand records, each with its fields; a journal with no room left
//! has each further quote answered 503 `log_behind`, and every quote
//! served is one the journal kept.

mod world;

use std::collections::BTreeSet;
use std::sync::atomic::Ordering;

use dad_api::Code;
use dad_router::Kind;
use dad_testkit::accounts::Chain;
use dad_testkit::vaults::VaultsSpec;
use serde_json::json;
use world::*;

/// Two coins: one a step from SOL, one two steps through USD; and a
/// coin of no pool at all.
fn pools() -> Vec<VaultsSpec> {
    vec![
        VaultsSpec::canonical(coin("near"), [1_000 * E9, 1_000 * E9]),
        pool("sol usd", SOL, USD, [1_000 * E9, 1_000 * E9], 30),
        pool("usd far", USD, coin("far"), [1_000 * E9, 1_000 * E9], 30),
    ]
}

/// **Ten thousand quotes, ten thousand records**, each with what it was
/// asked and what it answered: the route's pools, venues, amounts, fees
/// and state slots, the trade's fee and impact with its reference, the
/// flags, the head, the quotes spent, the time; a quote no route serves
/// with its code.
#[test]
fn every_quote_is_one_record_with_its_fields() {
    let w = world(kit(), pools(), &Chain::new());
    let outputs = [coin("near"), coin("far"), coin("nowhere")];
    let mut ids = BTreeSet::new();
    let mut served = 0;
    for n in 0..10_000u64 {
        let output = outputs[(n % 3) as usize];
        let asked = w.quote_ask(json!({
            "inputMint": SOL.to_string(),
            "outputMint": output.to_string(),
            "amount": (1_000_000 + n).to_string(),
        }));
        let quoted = block_on(w.router.quote_request(&asked))
            .unwrap_or_else(|e| panic!("quote {n} refused: {e:?}, {:?}", w.router.ready()));
        served += u64::from(quoted.answer.is_ok());
        assert!(ids.insert(quoted.quote_id), "an id twice");
    }
    let records = w.journal.records();
    assert_eq!(records.len(), 10_000);
    assert!(served > 6_000, "{served}");
    let kept: BTreeSet<u64> = records.iter().map(|r| r.quote_id).collect();
    assert_eq!(kept, ids, "a record for every quote, by its id");
    for record in &records {
        assert_eq!(record.kind, Kind::Quote);
        assert_eq!(record.ask.input, SOL);
        assert!(record.head > 0);
        match &record.answer {
            Ok(found) => {
                let steps: Vec<_> = found.routes.iter().flat_map(|r| r.steps.iter()).collect();
                assert!(!steps.is_empty());
                for step in &steps {
                    assert!(step.state_slot > 0 && step.amount_in > 0 && step.amount_out > 0);
                    let bps = dad_router::Record::step_fee_bps(step);
                    assert!((29..=30).contains(&bps), "{bps} {step:?}");
                }
                assert_eq!(
                    steps.len(),
                    if record.ask.output == coin("far") {
                        2
                    } else {
                        1
                    }
                );
                assert!(found.measured.fee_bps > 0);
                assert!(found.measured.impact.is_some());
                assert!(found.spent.quotes > 0);
                assert_eq!(record.refused(), None);
            }
            Err(_) => {
                assert_eq!(record.ask.output, coin("nowhere"));
                assert!(record.refused().is_some());
            }
        }
    }
    let report = {
        let mut text = dad_metrics::Text::new("t_");
        w.router.report(&mut text);
        text.finish().unwrap()
    };
    assert!(report.contains("t_quotes_answered_total 10000"), "{report}");
    w.router.stop();
}

/// **A journal with no room**: each quote past it is answered 503
/// `log_behind`, and none is served without its record.
#[test]
fn a_quote_the_journal_has_no_room_for_is_not_served() {
    let w = world(kit(), pools(), &Chain::new());
    w.journal.room.store(100, Ordering::Relaxed);
    let asked = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("near").to_string(),
        "amount": "1000000",
    }));
    let mut served = Vec::new();
    let mut behind = 0;
    for _ in 0..150 {
        match block_on(w.router.quote_request(&asked)) {
            Ok(quoted) => served.push(quoted.quote_id),
            Err(refused) => {
                assert_eq!(refused.code, Code::LogBehind);
                assert_eq!(refused.code.status(), 503);
                behind += 1;
            }
        }
    }
    assert_eq!((served.len(), behind), (100, 50));
    let kept: Vec<u64> = w.journal.records().iter().map(|r| r.quote_id).collect();
    assert_eq!(kept, served, "every quote served is one kept, in order");
    // Room again: served again.
    w.journal.room.store(u64::MAX, Ordering::Relaxed);
    assert!(block_on(w.router.quote_request(&asked)).is_ok());
    w.router.stop();
}

/// **A flood of refused quotes never makes a served one wait**: with the
/// journal down to the room it keeps for served quotes, refused quotes
/// are answered as they are, their records dropped and counted, and a
/// served quote is still recorded and answered; only a journal with no
/// room at all answers a served quote 503.
#[test]
fn refused_quotes_never_take_a_served_quotes_room() {
    let w = world(kit(), pools(), &Chain::new());
    w.journal.room.store(200, Ordering::Relaxed);
    w.journal.reserve.store(20, Ordering::Relaxed);
    let nowhere = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("nowhere").to_string(),
        "amount": "1000000",
    }));
    for _ in 0..1_000 {
        let quoted = block_on(w.router.quote_request(&nowhere)).expect("answered, refused");
        assert!(quoted.answer.is_err());
    }
    let kept = w.journal.records().len();
    assert_eq!(kept, 180, "refused records only up to the reserve");
    let near = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("near").to_string(),
        "amount": "1000000",
    }));
    for n in 0..20 {
        let quoted = block_on(w.router.quote_request(&near)).expect("served and recorded");
        assert!(quoted.answer.is_ok());
        let records = w.journal.records();
        assert_eq!(records.len(), kept + n + 1);
        assert_eq!(records.last().map(|r| r.quote_id), Some(quoted.quote_id));
    }
    // No room at all: a served quote is 503, a refused one still answered.
    assert_eq!(
        block_on(w.router.quote_request(&near)).unwrap_err().code,
        Code::LogBehind
    );
    assert!(block_on(w.router.quote_request(&nowhere)).is_ok());
    let report = {
        let mut text = dad_metrics::Text::new("t_");
        w.router.report(&mut text);
        text.finish().unwrap()
    };
    assert!(
        report.contains("t_quotes_refused_unrecorded_total 821"),
        "{report}"
    );
    w.router.stop();
}

/// **The first journal takes a record once**, in the quotes' order, while
/// the second is full and offered it again until the wait is over. If the
/// first cannot take the record, the second is not offered it at all.
///
/// Red (every journal offered the record again at each try): the first
/// keeps a quote's record more than once.
#[test]
fn the_journals_take_a_record_in_order_without_duplicates() {
    let second = Kept::new(0);
    let w = world_journalled(kit(), pools(), Box::new(Shared(second.clone())));
    let near = |amount: u64| {
        w.quote_ask(json!({
            "inputMint": SOL.to_string(),
            "outputMint": coin("near").to_string(),
            "amount": amount.to_string(),
        }))
    };
    // How often the second is offered a record within the wait is the
    // machine's to say: several quotes, so that some are offered again.
    let asked: Vec<u64> = (1_000_000..1_000_020).collect();
    for amount in &asked {
        let refused = block_on(w.router.quote_request(&near(*amount))).unwrap_err();
        assert_eq!(refused.code, Code::LogBehind);
    }
    assert!(second.records().is_empty(), "the second is full");
    let kept = w.journal.records();
    let kept: Vec<u64> = kept.iter().map(|r| r.ask.amount).collect();
    assert_eq!(kept, asked, "the first takes each record once, in order");
    let nowhere = w.quote_ask(json!({
        "inputMint": SOL.to_string(),
        "outputMint": coin("nowhere").to_string(),
        "amount": "1000000",
    }));
    assert!(block_on(w.router.quote_request(&nowhere))
        .unwrap()
        .answer
        .is_err());
    assert_eq!(
        w.journal.records().len(),
        asked.len(),
        "respect the second journal's reserve"
    );

    second.room.store(10, Ordering::Relaxed);
    w.journal.room.store(1, Ordering::Relaxed);
    assert_eq!(
        block_on(w.router.quote_request(&near(1_000_000)))
            .unwrap_err()
            .code,
        Code::LogBehind
    );
    assert!(second.records().is_empty(), "do not skip the first journal");

    w.journal.room.store(100, Ordering::Relaxed);
    let id = block_on(w.router.quote_request(&near(1_000_000)))
        .unwrap()
        .quote_id;
    assert_eq!(w.journal.records().last().unwrap().quote_id, id);
    let recorded: Vec<_> = second
        .records()
        .iter()
        .map(|record| record.quote_id)
        .collect();
    assert_eq!(recorded, vec![id]);
    w.router.stop();
}
