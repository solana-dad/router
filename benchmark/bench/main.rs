#![forbid(unsafe_code)]

use anyhow::{bail, ensure, Context, Result};
use futures_util::{future::join_all, stream::FuturesUnordered, StreamExt};
use reqwest::{Client, Url};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, BufWriter, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use tokio::time::{sleep_until, Instant};

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Mode {
    Paired,
    Open,
    Closed,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    /// The name the user gives this router; rows and reports carry it.
    router: String,
    /// The router's base URL: quotes are read from `<url>/quote`.
    url: String,
    version: String,
    #[serde(default)]
    filters: BTreeMap<String, String>,
    /// The environment variable holding this target's API key, if it takes one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_env: Option<String>,
    /// The header the key is sent in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    key_header: Option<String>,
    /// Least time between paired rounds this target allows, with its key and without one.
    #[serde(default)]
    interval_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    keyless_interval_ms: Option<u64>,
}

impl Target {
    fn quote_url(&self) -> Result<Url> {
        Ok(Url::parse(&format!(
            "{}/quote",
            self.url.trim_end_matches('/')
        ))?)
    }

    /// Anything but loopback is hosted: no load ramps against it.
    fn remote(&self) -> bool {
        let url = self.quote_url().ok();
        let host = url.as_ref().and_then(|u| u.host_str()).unwrap_or("");
        !(host == "localhost"
            || host == "[::1]"
            || host
                .parse::<std::net::Ipv4Addr>()
                .is_ok_and(|ip| ip.is_loopback()))
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    name: String,
    mode: Mode,
    targets: Vec<Target>,
    count: usize,
    #[serde(default)]
    rps: u64,
    #[serde(default)]
    concurrency: usize,
    timeout_ms: u64,
    #[serde(default)]
    warmup: usize,
    #[serde(default)]
    allowed_pools: BTreeSet<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Case {
    id: String,
    category: String,
    input: String,
    output: String,
    atoms: String,
    usd: u64,
}

#[derive(Deserialize)]
struct Dataset {
    seed: u64,
    cases: Vec<Case>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Row {
    router: String,
    version: String,
    sent_unix_ns: Option<u64>,
    received_unix_ns: Option<u64>,
    queue_us: u64,
    latency_us: Option<u64>,
    scheduled_to_complete_us: u64,
    status: Option<u16>,
    result: String,
    output_atoms: Option<String>,
    min_output_atoms: Option<String>,
    slot: Option<u64>,
    pools: Vec<String>,
    server_timing: Option<String>,
    response: Value,
}

#[derive(Serialize, Deserialize)]
struct Group {
    index: usize,
    case: Case,
    rows: Vec<Row>,
}

fn now_ns() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos() as u64
}

fn mix(mut x: u64) -> u64 {
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58476d1ce4e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d049bb133111eb);
    x ^ (x >> 31)
}

fn order(n: usize, seed: u64) -> Vec<usize> {
    let mut ids: Vec<_> = (0..n).collect();
    for i in (1..n).rev() {
        ids.swap(
            i,
            (mix(seed.wrapping_add(i as u64)) % (i as u64 + 1)) as usize,
        );
    }
    ids
}

fn uint(v: &Value) -> Option<u64> {
    v.as_u64().or_else(|| v.as_str()?.parse().ok())
}

fn normalize(case: &Case, status: u16, row: &mut Row, allowed: &BTreeSet<String>) {
    let v = &row.response;
    if !(200..300).contains(&status) {
        let msg = [
            &v["code"],
            &v["reason"],
            &v["error"],
            &v["errorCode"],
            &v["message"],
        ]
        .iter()
        .filter_map(|s| s.as_str())
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase();
        let no_route = [
            "no_route",
            "no_routes_found",
            "could_not_find_any_route",
            "no route",
            "no routes found",
            "route not found",
            "could not find any route",
            "not_tradable",
            "not routable",
            "liquidity",
        ]
        .iter()
        .any(|needle| msg.contains(needle));
        row.result = if status == 429 {
            "rate_limited"
        } else if status == 503 {
            "unavailable"
        } else if (400..500).contains(&status) && no_route {
            "no_route"
        } else if (400..500).contains(&status) && matches!(v["error"].as_str(), Some("declined")) {
            "declined"
        } else {
            "http_error"
        }
        .into();
        return;
    }
    // Compatible quote APIs differ only in names: `inAmount`/`outAmount`/`otherAmountThreshold`
    // or `amountIn`/`amountOut`/`minAmountOut`, and a step's pool as `swapInfo.ammKey` or `pool`.
    // Whichever is present is read.
    let field = |a: &str, b: &str| if v.get(a).is_some() { a } else { b }.to_owned();
    let (inp, out, min) = (
        field("inAmount", "amountIn"),
        field("outAmount", "amountOut"),
        field("otherAmountThreshold", "minAmountOut"),
    );
    row.slot = uint(&v["contextSlot"]);
    let steps = v["routePlan"].as_array();
    if let Some(steps) = steps {
        row.pools = steps
            .iter()
            .filter_map(|s| s["pool"].as_str().or(s["swapInfo"]["ammKey"].as_str()))
            .map(str::to_owned)
            .collect();
    }
    let (input, output) = (uint(&v[&inp]), uint(&v[&out]));
    let asked = case.atoms.parse().ok();
    if v["inputMint"].as_str() != Some(&case.input)
        || v["outputMint"].as_str() != Some(&case.output)
        || input.is_none()
        || output.is_none_or(|x| x == 0)
        || steps.is_none_or(Vec::is_empty)
    {
        row.result = "invalid_quote".into();
    } else if input != asked || v["partialFill"] == true {
        row.result = "different_input".into();
    } else if !allowed.is_empty()
        && (steps.map(Vec::len) != Some(row.pools.len())
            || row.pools.iter().any(|p| !allowed.contains(p)))
    {
        row.result = "outside_universe".into();
    } else {
        row.result = "ok".into();
        row.output_atoms = output.map(|x| x.to_string());
        row.min_output_atoms = uint(&v[&min]).map(|x| x.to_string());
    }
}

fn scrub_text(mut s: String, secrets: &[String]) -> String {
    for secret in secrets {
        s = s.replace(secret, "[redacted]");
    }
    s
}

fn scrub(v: &mut Value, secrets: &[String]) {
    match v {
        Value::Object(m) => {
            for (key, value) in m {
                let k = key.to_ascii_lowercase();
                if [
                    "apikey",
                    "api_key",
                    "token",
                    "authorization",
                    "routeticket",
                    "quoteid",
                    "secret",
                ]
                .iter()
                .any(|s| k.contains(s))
                {
                    *value = Value::String("[redacted]".into());
                } else {
                    scrub(value, secrets);
                }
            }
        }
        Value::Array(a) => a.iter_mut().for_each(|v| scrub(v, secrets)),
        Value::String(s) => *s = scrub_text(std::mem::take(s), secrets),
        _ => (),
    }
}

fn blank(target: &Target, clock: Instant) -> Row {
    let delay = clock.elapsed().as_micros() as u64;
    Row {
        router: target.router.clone(),
        version: target.version.clone(),
        sent_unix_ns: None,
        received_unix_ns: None,
        queue_us: delay,
        latency_us: None,
        scheduled_to_complete_us: delay,
        status: None,
        result: "client_queue_full".into(),
        output_atoms: None,
        min_output_atoms: None,
        slot: None,
        pools: Vec::new(),
        server_timing: None,
        response: Value::Null,
    }
}

fn url(target: &Target, case: &Case) -> Url {
    let mut url = target.quote_url().expect("validated");
    url.query_pairs_mut()
        .extend_pairs([
            ("inputMint", case.input.as_str()),
            ("outputMint", case.output.as_str()),
            ("amount", case.atoms.as_str()),
            ("slippageBps", "50"),
        ])
        .extend_pairs(&target.filters);
    url
}

struct Runner {
    client: Client,
    plan: Plan,
    dataset: Dataset,
    order: Vec<usize>,
    /// Each target's key, by target name, when its `key_env` is set.
    keys: BTreeMap<String, String>,
    secrets: Vec<String>,
}

impl Runner {
    async fn request(&self, target: &Target, case: &Case, clock: Instant) -> Row {
        let mut req = self.client.get(url(target, case));
        if let Some(key) = self.keys.get(&target.router) {
            req = req.header(target.key_header.as_deref().unwrap_or("x-api-key"), key);
        }
        let mut row = blank(target, clock);
        let start = Instant::now();
        row.sent_unix_ns = Some(now_ns());
        let mut complete_body = None;
        match req.send().await {
            Ok(mut resp) => {
                row.status = Some(resp.status().as_u16());
                row.server_timing = resp
                    .headers()
                    .get("server-timing")
                    .and_then(|v| v.to_str().ok())
                    .map(|s| scrub_text(s.to_owned(), &self.secrets));
                let mut body = Vec::new();
                loop {
                    match resp.chunk().await {
                        Ok(Some(bytes)) if body.len() + bytes.len() <= 512 * 1024 => {
                            body.extend(bytes)
                        }
                        Ok(Some(_)) => {
                            row.result = "body_too_large".into();
                            break;
                        }
                        Ok(None) => {
                            complete_body = Some(body);
                            break;
                        }
                        Err(e) => {
                            row.result = if e.is_timeout() {
                                "timeout"
                            } else {
                                "body_error"
                            }
                            .into();
                            break;
                        }
                    }
                }
            }
            Err(e) => {
                row.result = if e.is_timeout() {
                    "timeout"
                } else {
                    "transport_error"
                }
                .into()
            }
        }
        row.received_unix_ns = Some(now_ns());
        row.latency_us = Some(start.elapsed().as_micros() as u64);
        row.scheduled_to_complete_us = clock.elapsed().as_micros() as u64;
        if let Some(body) = complete_body {
            row.response = serde_json::from_slice(&body)
                .unwrap_or_else(|_| json!({"non_json": String::from_utf8_lossy(&body)}));
            normalize(
                case,
                row.status.unwrap(),
                &mut row,
                &self.plan.allowed_pools,
            );
        }
        scrub(&mut row.response, &self.secrets);
        row
    }

    fn case(&self, i: usize) -> &Case {
        &self.dataset.cases[self.order[i % self.order.len()]]
    }

    async fn group(&self, i: usize, clock: Instant) -> Group {
        let case = self.case(i);
        let r = order(self.plan.targets.len(), self.dataset.seed ^ i as u64);
        let rows = join_all(
            r.into_iter()
                .map(|j| self.request(&self.plan.targets[j], case, clock)),
        )
        .await;
        Group {
            index: i,
            case: case.clone(),
            rows,
        }
    }
}

fn validate(plan: &Plan, ds: &Dataset) -> Result<()> {
    ensure!(
        !ds.cases.is_empty() && plan.count > 0 && plan.timeout_ms > 0,
        "empty run or zero timeout"
    );
    ensure!(
        !plan.targets.is_empty()
            && plan
                .targets
                .iter()
                .map(|t| &t.router)
                .collect::<BTreeSet<_>>()
                .len()
                == plan.targets.len(),
        "targets missing or repeated"
    );
    if plan.mode != Mode::Paired {
        ensure!(
            plan.targets.len() == 1
                && !plan.targets[0].remote()
                && (1..=4096).contains(&plan.concurrency),
            "load test: one localhost target, concurrency 1..4096"
        );
    }
    if plan.mode == Mode::Open {
        ensure!(
            (1..=5000).contains(&plan.rps),
            "open-loop rps must be 1..5000"
        );
    }
    for t in &plan.targets {
        ensure!(
            !t.router.is_empty()
                && t.quote_url()
                    .is_ok_and(|u| matches!(u.scheme(), "http" | "https")),
            "target {:?}: a name and an http(s) base URL",
            t.router
        );
        ensure!(
            t.key_header.is_none() || t.key_env.is_some(),
            "target {:?}: key_header without key_env",
            t.router
        );
    }
    ensure!(
        plan.targets.iter().all(|t| !t.version.is_empty()
            && t.filters.keys().all(|k| [
                "includeDex",
                "dexes",
                "pools",
                "onlyDirectRoutes",
                "maxHops",
                "allowSplit",
                "jitRouting"
            ]
            .contains(&k.as_str()))),
        "invalid version or unsupported filter"
    );
    ensure!(
        ds.cases
            .iter()
            .all(|c| c.atoms.parse::<u64>().is_ok_and(|x| x > 0)),
        "invalid atomic input"
    );
    Ok(())
}

fn save(out: &mut BufWriter<File>, g: Group) -> Result<()> {
    let mut data = serde_json::to_vec(&g)?;
    data.push(b'\n');
    out.write_all(&data)?;
    Ok(())
}

fn open_output(path: &Path) -> Result<(BufWriter<File>, BTreeSet<usize>)> {
    let f = OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)?;
    let mut completed = BTreeSet::new();
    let mut end = 0;
    let mut reader = BufReader::new(&f);
    let mut line = Vec::new();
    while reader.read_until(b'\n', &mut line)? != 0 {
        if !line.ends_with(b"\n") {
            f.set_len(end)?; // Only a partial final line from interruption is discarded.
            break;
        }
        let g: Group = serde_json::from_slice(&line)
            .with_context(|| format!("invalid raw JSONL at byte {end}"))?;
        ensure!(
            completed.insert(g.index),
            "duplicate completed group {}",
            g.index
        );
        end += line.len() as u64;
        line.clear();
    }
    Ok((BufWriter::new(f), completed))
}

async fn run(r: &Runner, out: &mut BufWriter<File>, completed: &BTreeSet<usize>) -> Result<()> {
    let todo = (0..r.plan.count).filter(|i| !completed.contains(i));
    if r.plan.mode != Mode::Paired {
        for start in (0..r.plan.warmup).step_by(r.plan.concurrency.min(8)) {
            let end = (start + r.plan.concurrency.min(8)).min(r.plan.warmup);
            join_all((start..end).map(|i| r.group(i, Instant::now()))).await;
        }
    }
    let base = Instant::now();
    if r.plan.mode == Mode::Paired {
        // Each target's own spacing (its keyless one when its key is missing); hosted targets
        // that set none get 1.1 s, local ones the plan's rate.
        let spacing = |t: &Target| {
            let keyless = t.key_env.is_some() && !r.keys.contains_key(&t.router);
            let ms = if keyless {
                t.keyless_interval_ms.unwrap_or(t.interval_ms)
            } else {
                t.interval_ms
            };
            if ms == 0 && t.remote() {
                1100
            } else {
                ms
            }
        };
        let interval =
            r.plan
                .targets
                .iter()
                .map(spacing)
                .max()
                .unwrap_or(0)
                .max(if r.plan.rps > 0 {
                    1000_u64.div_ceil(r.plan.rps)
                } else {
                    0
                });
        let mut next = base;
        for i in todo {
            sleep_until(next).await;
            let start = Instant::now();
            next = start + Duration::from_millis(interval);
            save(out, r.group(i, start).await)?;
            out.flush()?;
        }
    } else {
        ensure!(
            completed.is_empty(),
            "restart load tests in a new file: mixing replications invalidates rates"
        );
        let mut active = FuturesUnordered::new();
        for i in todo {
            let clock = if r.plan.mode == Mode::Open {
                let due = base + Duration::from_nanos(i as u64 * 1_000_000_000 / r.plan.rps);
                loop {
                    if active.is_empty() {
                        sleep_until(due).await;
                        break;
                    }
                    tokio::select! {
                        biased;
                        _ = sleep_until(due) => break,
                        Some(g) = active.next() => save(out, g)?,
                    }
                }
                due
            } else {
                if active.len() >= r.plan.concurrency {
                    save(out, active.next().await.unwrap())?;
                }
                Instant::now()
            };
            if active.len() >= r.plan.concurrency {
                save(
                    out,
                    Group {
                        index: i,
                        case: r.case(i).clone(),
                        rows: vec![blank(&r.plan.targets[0], clock)],
                    },
                )?;
            } else {
                active.push(r.group(i, clock));
                // Poll once before scheduling the next arrival; FuturesUnordered is not a task pool.
                use futures_util::FutureExt;
                if let Some(Some(g)) = active.next().now_or_never() {
                    save(out, g)?;
                }
            }
        }
        while let Some(g) = active.next().await {
            save(out, g)?;
        }
    }
    out.flush()?;
    Ok(())
}

#[tokio::main(worker_threads = 2)]
async fn main() -> Result<()> {
    let args: Vec<PathBuf> = env::args_os().skip(1).map(PathBuf::from).collect();
    if args.len() != 3 {
        bail!("usage: dad-router-benchmark PLAN.json DATASET.json RAW.jsonl")
    }
    let plan_json: Value = serde_json::from_slice(&fs::read(&args[0])?)?;
    let data_json: Value = serde_json::from_slice(&fs::read(&args[1])?)?;
    let plan: Plan = serde_json::from_value(plan_json.clone())?;
    let dataset: Dataset = serde_json::from_value(data_json.clone())?;
    validate(&plan, &dataset)?;
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .pool_max_idle_per_host(plan.concurrency.max(8))
        .timeout(Duration::from_millis(plan.timeout_ms))
        .build()?;
    let keys: BTreeMap<String, String> = plan
        .targets
        .iter()
        .filter_map(|t| {
            let key = env::var(t.key_env.as_ref()?)
                .ok()
                .filter(|s| !s.is_empty())?;
            Some((t.router.clone(), key))
        })
        .collect();
    let mut secrets: Vec<String> = [
        "RPC_TOKEN",
        "YELLOWSTONE_TOKEN",
        "RPC_URL",
        "YELLOWSTONE_ENDPOINT",
    ]
    .iter()
    .filter_map(|s| env::var(s).ok())
    .filter(|s| !s.is_empty())
    .collect();
    secrets.extend(keys.values().cloned());
    let output = &args[2];
    if let Some(parent) = output.parent().filter(|p| !p.as_os_str().is_empty()) {
        fs::create_dir_all(parent)?;
    }
    let meta = output.with_extension("meta.json");
    let authenticated: Vec<&String> = keys.keys().collect();
    let manifest =
        json!({"plan":plan_json,"dataset":data_json,"authenticated":authenticated,"schema":2});
    if meta.exists() {
        ensure!(
            serde_json::from_slice::<Value>(&fs::read(&meta)?)? == manifest,
            "resume manifest differs"
        );
    } else {
        ensure!(!output.exists(), "raw output exists without a manifest");
        let tmp = meta.with_extension("tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(&manifest)?)?;
        fs::rename(tmp, meta)?;
    }
    let (mut out, completed) = open_output(output)?;
    let order = order(dataset.cases.len(), dataset.seed);
    let runner = Runner {
        client,
        plan,
        dataset,
        order,
        keys,
        secrets,
    };
    let instant = Instant::now();
    run(&runner, &mut out, &completed).await?;
    eprintln!(
        "finished {} groups ({} already recorded), elapsed {:.3}s",
        runner.plan.count,
        completed.len(),
        instant.elapsed().as_secs_f64()
    );
    Ok(())
}

#[cfg(test)]
mod tests;
