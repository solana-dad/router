use super::*;

fn case() -> Case {
    Case {
        id: "test".into(),
        category: "smoke".into(),
        input: "left".into(),
        output: "right".into(),
        atoms: "9007199254740993".into(),
        usd: 1,
    }
}

#[test]
fn adapters_and_integer_atoms() {
    for router in [
        Router::Dad,
        Router::Raptor,
        Router::RaptorHosted,
        Router::Jupiter,
    ] {
        let t = Target {
            router,
            version: "test".into(),
            filters: BTreeMap::new(),
        };
        let c = case();
        assert_eq!(
            url(&t, &c)
                .query_pairs()
                .find(|(k, _)| k == "amount")
                .unwrap()
                .1,
            c.atoms
        );
        let mut row = blank(&t, Instant::now());
        row.response = if matches!(router, Router::Raptor | Router::RaptorHosted) {
            json!({"inputMint":"left","outputMint":"right","amountIn":c.atoms,"amountOut":"9007199254740995","minAmountOut":"1","routePlan":[{"pool":"a"}]})
        } else {
            json!({"inputMint":"left","outputMint":"right","inAmount":c.atoms,"outAmount":"9007199254740995","otherAmountThreshold":"1","routePlan":[{"swapInfo":{"ammKey":"a"}}]})
        };
        normalize(router, &c, 200, &mut row, &BTreeSet::from(["a".into()]));
        assert_eq!(row.result, "ok");
        assert_eq!(row.output_atoms.as_deref(), Some("9007199254740995"));
        normalize(router, &c, 200, &mut row, &BTreeSet::from(["b".into()]));
        assert_eq!(row.result, "outside_universe");
    }
}

#[test]
fn rate_limit_is_not_no_route() {
    let t = Target {
        router: Router::Jupiter,
        version: "test".into(),
        filters: BTreeMap::new(),
    };
    let mut row = blank(&t, Instant::now());
    row.response = json!({"errorCode":"NO_ROUTES_FOUND"});
    normalize(t.router, &case(), 400, &mut row, &BTreeSet::new());
    assert_eq!(row.result, "no_route");
    normalize(t.router, &case(), 429, &mut row, &BTreeSet::new());
    assert_eq!(row.result, "rate_limited");
}

#[test]
fn redaction_is_recursive() {
    let mut v = json!({"routeTicket":"opaque","nested":["text secret",{"x-token":"any"}]});
    scrub(&mut v, &["secret".into()]);
    assert_eq!(
        v,
        json!({"routeTicket":"[redacted]","nested":["text [redacted]",{"x-token":"[redacted]"}]})
    );
}

#[test]
fn seeded_order_replays_and_covers_all_cases() {
    let ids = order(120, 2929);
    assert_eq!(ids, order(120, 2929));
    assert_ne!(ids, order(120, 1824));
    assert_eq!(ids.into_iter().collect::<BTreeSet<_>>().len(), 120);
}

#[test]
fn resume_retains_complete_groups_and_drops_only_an_unfinished_line() {
    let path = env::temp_dir().join(format!(
        "router-bench-resume-{}-{}",
        std::process::id(),
        now_ns()
    ));
    let (mut out, completed) = open_output(&path).unwrap();
    assert!(completed.is_empty());
    save(
        &mut out,
        Group {
            index: 8,
            case: case(),
            rows: Vec::new(),
        },
    )
    .unwrap();
    out.write_all(b"{\"interrupted\":").unwrap();
    out.flush().unwrap();
    drop(out);
    let (out, ids) = open_output(&path).unwrap();
    assert_eq!(ids, BTreeSet::from([8]));
    drop(out);
    assert_eq!(fs::read_to_string(&path).unwrap().lines().count(), 1);
    fs::remove_file(path).unwrap();
}

#[test]
fn load_test_rejects_hosted_adapters() {
    let mut plan = Plan {
        name: "load".into(),
        mode: Mode::Open,
        targets: vec![Target {
            router: Router::Jupiter,
            version: "test".into(),
            filters: BTreeMap::new(),
        }],
        count: 1,
        rps: 5,
        concurrency: 1,
        timeout_ms: 1000,
        warmup: 0,
        allowed_pools: BTreeSet::new(),
    };
    let dataset = Dataset {
        seed: 1,
        cases: vec![case()],
    };
    assert!(validate(&plan, &dataset).is_err());
    plan.targets[0].router = Router::Raptor;
    assert!(validate(&plan, &dataset).is_ok());
}
