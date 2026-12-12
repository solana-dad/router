//! **The OpenAPI file and the reference generated from it.**
//!
//! `crates/api/openapi.yaml` describes every path the service answers:
//!
//! - its paths, methods and ports are the table the service routes by
//!   ([`dad_api::paths::PATHS`]), and back (red: a path undocumented, or
//!   documented and not routed);
//! - its codes are [`Code::ALL`]'s words, and back;
//! - every field of the golden requests and answers is a property of the
//!   schema documented for it, down through every object it nests;
//! - `docs/reference/http.md` is generated from it, and is what is
//!   committed: `DAD_WRITE_REFERENCE=1 cargo test -p dad-api --test
//!   openapi` writes it again.
//!
//! The file is read by a reader of the YAML it is written in, here: block
//! maps and lists, plain or double-quoted scalars, and lists of plain
//! words in brackets. Anything else stops the test, named.

use std::collections::BTreeMap;
use std::path::Path;

use dad_api::paths::{Port, PATHS};
use dad_api::Code;
use serde_json::{Map, Value};

const SPEC: &str = "openapi.yaml";
const REFERENCE: &str = "../../docs/reference/http.md";

// ----------------------------------------------------------- the reader

/// One line of the file: its indent and what follows it.
struct Line<'a> {
    number: usize,
    indent: usize,
    text: &'a str,
}

fn lines(text: &str) -> Vec<Line<'_>> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty() && !l.trim_start().starts_with('#'))
        .map(|(n, l)| {
            let indent = l.len() - l.trim_start_matches(' ').len();
            Line {
                number: n + 1,
                indent,
                text: &l[indent..],
            }
        })
        .collect()
}

/// A scalar: a double-quoted string, a list of plain words in brackets,
/// `true`, `false`, or plain text.
fn scalar(text: &str, line: usize) -> Value {
    let text = text.trim();
    if let Some(inner) = text.strip_prefix('"') {
        let inner = inner
            .strip_suffix('"')
            .unwrap_or_else(|| panic!("line {line}: a quote not closed"));
        return Value::String(inner.replace("\\\"", "\"").replace("\\\\", "\\"));
    }
    if let Some(inner) = text.strip_prefix('[') {
        let inner = inner
            .strip_suffix(']')
            .unwrap_or_else(|| panic!("line {line}: a list not closed"));
        return Value::Array(
            inner
                .split(',')
                .map(str::trim)
                .filter(|w| !w.is_empty())
                .map(|w| Value::String(w.to_string()))
                .collect(),
        );
    }
    assert!(
        !text.starts_with(['\'', '{', '|', '>', '&', '*', '!']),
        "line {line}: a scalar this reader does not read: {text}"
    );
    match text {
        "true" => Value::Bool(true),
        "false" => Value::Bool(false),
        _ => Value::String(text.to_string()),
    }
}

/// `key: rest` of a map's line.
fn entry(text: &str, line: usize) -> (String, &str) {
    let (key, rest) = if let Some(quoted) = text.strip_prefix('"') {
        let end = quoted
            .find('"')
            .unwrap_or_else(|| panic!("line {line}: a key's quote not closed"));
        let rest = quoted[end + 1..]
            .strip_prefix(':')
            .unwrap_or_else(|| panic!("line {line}: no colon after the key"));
        (quoted[..end].to_string(), rest)
    } else {
        let at = text
            .find(": ")
            .or_else(|| text.strip_suffix(':').map(|t| t.len()))
            .unwrap_or_else(|| panic!("line {line}: not key: value: {text}"));
        (text[..at].to_string(), &text[at + 1..])
    };
    (key, rest.trim())
}

/// The block at `at` whose lines are indented `indent`: a map, or a list
/// where its first line is an item.
fn block(lines: &[Line<'_>], at: &mut usize, indent: usize) -> Value {
    if lines[*at].text.starts_with("- ") {
        let mut items = Vec::new();
        while *at < lines.len() && lines[*at].indent == indent && lines[*at].text.starts_with("- ")
        {
            let line = &lines[*at];
            let item = &line.text[2..];
            if item.starts_with('"')
                || item.starts_with('[')
                || !item.contains(": ") && !item.ends_with(':')
            {
                items.push(scalar(item, line.number));
                *at += 1;
            } else {
                // A map whose first entry is on the dash's line.
                let mut map = Map::new();
                let (key, rest) = entry(item, line.number);
                *at += 1;
                value(lines, at, indent + 2, key, rest, line.number, &mut map);
                while *at < lines.len() && lines[*at].indent == indent + 2 {
                    let line = &lines[*at];
                    let (key, rest) = entry(line.text, line.number);
                    *at += 1;
                    value(lines, at, indent + 2, key, rest, line.number, &mut map);
                }
                items.push(Value::Object(map));
            }
        }
        return Value::Array(items);
    }
    let mut map = Map::new();
    while *at < lines.len() && lines[*at].indent == indent {
        let line = &lines[*at];
        assert!(
            !line.text.starts_with("- "),
            "line {}: an item in a map",
            line.number
        );
        let (key, rest) = entry(line.text, line.number);
        *at += 1;
        value(lines, at, indent, key, rest, line.number, &mut map);
    }
    if *at < lines.len() && lines[*at].indent > indent {
        panic!("line {}: indented past its block", lines[*at].number);
    }
    Value::Object(map)
}

/// The value of `key` in `map`: `rest` where it is given, else the block
/// that follows, indented past `indent`.
fn value(
    lines: &[Line<'_>],
    at: &mut usize,
    indent: usize,
    key: String,
    rest: &str,
    number: usize,
    map: &mut Map<String, Value>,
) {
    let v = if !rest.is_empty() {
        scalar(rest, number)
    } else if *at < lines.len() && lines[*at].indent > indent {
        let inner = lines[*at].indent;
        block(lines, at, inner)
    } else if *at < lines.len() && lines[*at].indent == indent && lines[*at].text.starts_with("- ")
    {
        block(lines, at, indent)
    } else {
        Value::Null
    };
    assert!(
        map.insert(key.clone(), v).is_none(),
        "line {number}: {key} twice"
    );
}

/// **The OpenAPI file, read.**
fn spec() -> Value {
    let text = std::fs::read_to_string(SPEC).expect("the OpenAPI file");
    let lines = lines(&text);
    let mut at = 0;
    let spec = block(&lines, &mut at, 0);
    assert_eq!(at, lines.len(), "lines left unread");
    spec
}

// ------------------------------------------------------------ the checks

const METHODS: [&str; 5] = ["get", "post", "put", "delete", "patch"];

/// **Every path the service routes is documented, with its methods and
/// ports, and every path documented is routed** (red: a path the table
/// has and the file does not).
#[test]
fn every_path_is_documented_with_its_methods_and_ports_and_back() {
    let spec = spec();
    let documented: BTreeMap<String, Vec<String>> = spec["paths"]
        .as_object()
        .expect("paths")
        .iter()
        .map(|(path, ops)| {
            let mut methods: Vec<String> = ops
                .as_object()
                .expect("a path's operations")
                .keys()
                .filter(|k| METHODS.contains(&k.as_str()))
                .map(|k| k.to_ascii_uppercase())
                .collect();
            methods.sort();
            (path.clone(), methods)
        })
        .collect();
    let routed: BTreeMap<String, Vec<String>> = PATHS
        .iter()
        .map(|p| {
            let mut methods: Vec<String> = p.methods.iter().map(|m| m.to_string()).collect();
            methods.sort();
            (p.path.to_string(), methods)
        })
        .collect();
    assert_eq!(
        documented, routed,
        "the paths documented against the paths routed"
    );
    for path in PATHS {
        let ports: Vec<&str> = spec["x-ports"][path.path]
            .as_array()
            .unwrap_or_else(|| panic!("{}: no x-ports", path.path))
            .iter()
            .map(|p| p.as_str().unwrap())
            .collect();
        let want: Vec<&str> = path
            .ports
            .iter()
            .map(|p| match p {
                Port::Api => "api",
                Port::Metrics => "metrics",
            })
            .collect();
        assert_eq!(ports, want, "{}", path.path);
        for (method, op) in spec["paths"][path.path].as_object().unwrap() {
            if !METHODS.contains(&method.as_str()) {
                continue;
            }
            assert!(
                op["summary"].is_string(),
                "{method} {}: no summary",
                path.path
            );
            // What it answers is what the table says the service answers,
            // which the service is held to on every answer it gives.
            let mut statuses: Vec<u16> = op["responses"]
                .as_object()
                .unwrap_or_else(|| panic!("{method} {}: no answer", path.path))
                .keys()
                .map(|k| {
                    k.parse()
                        .unwrap_or_else(|_| panic!("{method} {}: {k}", path.path))
                })
                .collect();
            statuses.sort_unstable();
            assert_eq!(statuses, path.answers(), "{method} {}", path.path);
        }
    }
}

/// **Every code an answer can carry is documented, and no other.**
#[test]
fn the_codes_documented_are_the_codes() {
    let spec = spec();
    let documented: Vec<&str> = spec["components"]["schemas"]["Code"]["enum"]
        .as_array()
        .expect("the codes")
        .iter()
        .map(|c| c.as_str().unwrap())
        .collect();
    let mut codes: Vec<&str> = Vec::new();
    for code in Code::ALL {
        if !codes.contains(&code.code()) {
            codes.push(code.code());
        }
    }
    assert_eq!(documented, codes);
}

/// The schema `$ref` names.
fn resolve<'a>(spec: &'a Value, schema: &'a Value) -> &'a Value {
    match schema["$ref"].as_str() {
        Some(r) => {
            let name = r
                .strip_prefix("#/components/schemas/")
                .expect("a schema's ref");
            let found = &spec["components"]["schemas"][name];
            assert!(found.is_object(), "{r}: no such schema");
            found
        }
        None => schema,
    }
}

/// Every field of `value` is a property of `schema`, down through each
/// object and list it nests where the schema says what they are.
fn fits(spec: &Value, schema: &Value, value: &Value, at: &str) {
    let schema = resolve(spec, schema);
    if let Some(choices) = schema["oneOf"].as_array() {
        let fit = choices.iter().any(|c| {
            let c = resolve(spec, c);
            value
                .as_object()
                .is_some_and(|o| o.keys().all(|k| c["properties"].get(k).is_some()))
        });
        assert!(fit, "{at}: fits none of its schemas");
        return;
    }
    match value {
        Value::Object(fields) => {
            let Some(properties) = schema["properties"].as_object() else {
                return;
            };
            for (key, v) in fields {
                let property = properties
                    .get(key)
                    .unwrap_or_else(|| panic!("{at}.{key}: not documented"));
                fits(spec, property, v, &format!("{at}.{key}"));
            }
        }
        Value::Array(items) if schema["items"].is_object() => {
            for (i, v) in items.iter().enumerate() {
                fits(spec, &schema["items"], v, &format!("{at}[{i}]"));
            }
        }
        _ => {}
    }
}

fn schema<'a>(spec: &'a Value, name: &str) -> &'a Value {
    let found = &spec["components"]["schemas"][name];
    assert!(found.is_object(), "{name}: no schema");
    found
}

/// **Every field of the golden requests and answers is documented**, in
/// the schema of what it is (red: a field the wire writes or reads that the
/// file does not have).
#[test]
fn every_field_of_the_goldens_is_documented() {
    let spec = spec();
    let golden = Path::new("tests/golden");
    let of = |file: &str| -> &str {
        match file {
            // Fields no router reads, sent on purpose: they are ignored.
            "quote-post-lenient.json" => "",
            f if f.starts_with("quote-post") => "QuoteRequest",
            f if f.starts_with("build-") && f.ends_with(".json") && !f.contains("serialized") => {
                "BuildRequest"
            }
            "txv1.json" => "TxV1Request",
            "stream-client.jsonl" => "StreamAsk",
            _ => "",
        }
    };
    let mut seen = 0;
    for (folder, answers) in [("requests", false), ("answers", true)] {
        let mut files: Vec<_> = std::fs::read_dir(golden.join(folder))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        files.sort();
        for file in files {
            let name = if answers {
                match file.as_str() {
                    f if f.starts_with("quote-") => "QuoteResponse",
                    f if f.starts_with("build-") => "BuildResponse",
                    "error-not-ready.json" => "NotReadyBody",
                    "error-low-liquidity.json" => "LowLiquidityBody",
                    f if f.starts_with("error-") => "ErrorBody",
                    f if f.starts_with("ready-") => "ReadyBody",
                    "venues.json" => "VenuesBody",
                    "txv1.json" => "TxV1Response",
                    "stream-frames.jsonl" => "StreamMessage",
                    // A ticket's body is the ticket's own, not the wire's.
                    _ => continue,
                }
            } else {
                match of(&file) {
                    "" => continue,
                    name => name,
                }
            };
            let text = std::fs::read_to_string(golden.join(folder).join(&file)).unwrap();
            let values: Vec<Value> = if file.ends_with(".jsonl") {
                text.lines()
                    .map(|l| serde_json::from_str(l).unwrap())
                    .collect()
            } else {
                vec![serde_json::from_str(&text).unwrap()]
            };
            for v in values {
                let v = if name == "StreamAsk" {
                    // A subscription's other fields are a quote request's.
                    let mut v = v;
                    let rest: Map<String, Value> = v
                        .as_object_mut()
                        .unwrap()
                        .iter()
                        .filter(|(k, _)| !["op", "id", "minIntervalMs"].contains(&k.as_str()))
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    fits(
                        &spec,
                        schema(&spec, "QuoteRequest"),
                        &Value::Object(rest),
                        &file,
                    );
                    let own: Map<String, Value> = v
                        .as_object()
                        .unwrap()
                        .iter()
                        .filter(|(k, _)| ["op", "id", "minIntervalMs"].contains(&k.as_str()))
                        .map(|(k, v)| (k.clone(), v.clone()))
                        .collect();
                    Value::Object(own)
                } else {
                    v
                };
                fits(&spec, schema(&spec, name), &v, &file);
                seen += 1;
            }
        }
    }
    // The clients' requests the service's tests send, as clients write
    // them, and what /venues answers them.
    let clients = Path::new("../service/tests/golden/clients");
    let quote = std::fs::read_to_string(golden.join("answers/quote-exact-in.json")).unwrap();
    let mut files: Vec<_> = std::fs::read_dir(clients)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    for file in files {
        let name = match file.as_str() {
            f if f.starts_with("quote-") && f.ends_with(".json") => "QuoteRequest",
            f if f.starts_with("build-") => "BuildRequest",
            "tx-v1.json" => "TxV1Request",
            "venues.json" => "VenuesBody",
            _ => continue,
        };
        let mut text = std::fs::read_to_string(clients.join(&file))
            .unwrap()
            .replace("{QUOTE}", quote.trim());
        for place in ["SOL", "COIN", "USD", "WALLET", "FEE", "TIP", "HASH"] {
            text = text.replace(&format!("{{{place}}}"), "x");
        }
        let v: Value = serde_json::from_str(&text).unwrap_or_else(|e| panic!("{file}: {e}"));
        fits(&spec, schema(&spec, name), &v, &file);
        seen += 1;
    }
    assert!(seen >= 33, "{seen} goldens");
}

// ------------------------------------------------------- the reference

fn text(v: &Value) -> String {
    v.as_str().unwrap_or("").to_string()
}

fn cell(v: &str) -> String {
    v.replace('|', "\\|")
}

/// What a schema is, written: a link to a named one, a list of it, or its
/// type.
fn kind(schema: &Value) -> String {
    if let Some(r) = schema["$ref"].as_str() {
        let name = r.rsplit('/').next().unwrap();
        return format!("[{name}](#{})", name.to_ascii_lowercase());
    }
    if let Some(choices) = schema["oneOf"].as_array() {
        return choices.iter().map(kind).collect::<Vec<_>>().join(" or ");
    }
    match schema["type"].as_str() {
        Some("array") => format!("list of {}", kind(&schema["items"])),
        Some(t) => t.to_string(),
        None => "any".to_string(),
    }
}

/// **The reference page of `spec`**: the paths, each with what it takes
/// and answers, then every schema, then the codes.
fn reference(spec: &Value) -> String {
    let mut out = String::new();
    out.push_str("# HTTP reference\n\n");
    out.push_str(
        "Generated from `crates/api/openapi.yaml` by `crates/api/tests/openapi.rs`; written again with \
         `DAD_WRITE_REFERENCE=1 cargo test -p dad-api --test openapi`. Do not edit it by hand.\n\n",
    );
    out.push_str(&text(&spec["info"]["description"]));
    out.push_str("\n\n## Paths\n\n| Method | Path | Port | What it is |\n|---|---|---|---|\n");
    let paths = spec["paths"].as_object().unwrap();
    for (path, ops) in paths {
        let ports: Vec<String> = spec["x-ports"][path]
            .as_array()
            .map(|a| a.iter().map(text).collect())
            .unwrap_or_default();
        for (method, op) in ops.as_object().unwrap() {
            out.push_str(&format!(
                "| `{}` | [`{path}`](#{}-{}) | {} | {} |\n",
                method.to_ascii_uppercase(),
                method,
                path.trim_start_matches('/').replace('/', ""),
                ports.join(", "),
                cell(&text(&op["summary"]))
            ));
        }
    }
    for (path, ops) in paths {
        for (method, op) in ops.as_object().unwrap() {
            out.push_str(&format!(
                "\n### {} {path}\n\n{}\n",
                method.to_ascii_uppercase(),
                text(&op["summary"])
            ));
            if op["description"].is_string() {
                out.push_str(&format!("\n{}\n", text(&op["description"])));
            }
            if let Some(params) = op["parameters"].as_array() {
                out.push_str(
                    "\n| Parameter | In | Required | Type | What it is |\n|---|---|---|---|---|\n",
                );
                for p in params {
                    out.push_str(&format!(
                        "| `{}` | {} | {} | {} | {} |\n",
                        text(&p["name"]),
                        text(&p["in"]),
                        if p["required"] == Value::Bool(true) {
                            "yes"
                        } else {
                            "no"
                        },
                        kind(&p["schema"]),
                        cell(&text(&p["description"]))
                    ));
                }
            }
            if let Some(content) = op["requestBody"]["content"].as_object() {
                for (media, body) in content {
                    out.push_str(&format!("\nBody: `{media}`, {}.\n", kind(&body["schema"])));
                }
            }
            out.push_str("\n| Status | What it is | Body |\n|---|---|---|\n");
            for (status, answer) in op["responses"].as_object().unwrap() {
                let answer = match answer["$ref"].as_str() {
                    Some(r) => &spec["components"]["responses"][r.rsplit('/').next().unwrap()],
                    None => answer,
                };
                let body = answer["content"]
                    .as_object()
                    .and_then(|c| c.iter().next())
                    .map(|(media, b)| format!("`{media}` {}", kind(&b["schema"])))
                    .unwrap_or_default();
                out.push_str(&format!(
                    "| {status} | {} | {body} |\n",
                    cell(&text(&answer["description"]))
                ));
            }
        }
    }
    out.push_str("\n## Schemas\n");
    for (name, schema) in spec["components"]["schemas"].as_object().unwrap() {
        out.push_str(&format!("\n### {name}\n"));
        if schema["description"].is_string() {
            out.push_str(&format!("\n{}\n", text(&schema["description"])));
        }
        if let Some(properties) = schema["properties"].as_object() {
            let required: Vec<String> = schema["required"]
                .as_array()
                .map(|r| r.iter().map(text).collect())
                .unwrap_or_default();
            out.push_str("\n| Field | Type | Required | What it is |\n|---|---|---|---|\n");
            for (field, p) in properties {
                out.push_str(&format!(
                    "| `{field}` | {} | {} | {} |\n",
                    kind(p),
                    if required.contains(field) {
                        "yes"
                    } else {
                        "no"
                    },
                    cell(&text(&p["description"]))
                ));
            }
        }
        if let Some(words) = schema["enum"].as_array() {
            out.push('\n');
            let words: Vec<String> = words.iter().map(|w| format!("`{}`", text(w))).collect();
            out.push_str(&words.join(", "));
            out.push('\n');
        }
    }
    out
}

/// **The reference is the one the file gives**, as committed (red: the
/// file changed and the page not written again, or the page edited by
/// hand).
#[test]
fn the_reference_is_generated_from_the_file() {
    let page = reference(&spec());
    if std::env::var_os("DAD_WRITE_REFERENCE").is_some() {
        std::fs::write(REFERENCE, &page).expect("the reference written");
    }
    let committed = std::fs::read_to_string(REFERENCE).unwrap_or_default();
    if committed != page {
        for (i, (a, b)) in committed.lines().zip(page.lines()).enumerate() {
            assert_eq!(a, b, "{REFERENCE}:{}", i + 1);
        }
    }
    assert!(
        committed == page,
        "{REFERENCE} is not the page the file gives: write it again with DAD_WRITE_REFERENCE=1"
    );
    // Every path is on the page.
    for path in PATHS {
        assert!(page.contains(&format!(" {}\n", path.path)), "{}", path.path);
    }
}
