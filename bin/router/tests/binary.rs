//! The binary, run as a process against a provider on loopback: a gRPC
//! endpoint that answers its version and streams nothing, and a JSON-RPC
//! endpoint that offers no discovery. It starts, says it is not ready,
//! opens no connection but to the two, names neither in any line or
//! series, and stops on a signal with status 0.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

const FEED_TOKEN: &str = "feedtokenmadeup0123456789";
const RPC_KEY: &str = "rpcpathkeymadeup0123456789";

/// A Yellowstone endpoint on loopback: `GetVersion` answered with a
/// version, as an endpoint that speaks the protocol answers it, a
/// subscription answered and held with nothing streamed.
fn grpc() -> u16 {
    grpc_with(None)
}

/// [`grpc`], `GetVersion` answered with `status`, its code and message,
/// in place of a version.
fn grpc_with(status: Option<(&'static str, &'static str)>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("its address").port();
    listener.set_nonblocking(true).expect("non-blocking");
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .expect("a runtime");
        rt.block_on(async move {
            let listener = tokio::net::TcpListener::from_std(listener).expect("a listener");
            loop {
                let Ok((socket, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let Ok(mut connection) = h2::server::handshake(socket).await else {
                        return;
                    };
                    let mut held = Vec::new();
                    while let Some(Ok((request, mut respond))) = connection.accept().await {
                        let version = request.uri().path().ends_with("/GetVersion");
                        let mut answer = http::Response::builder()
                            .status(200)
                            .header("content-type", "application/grpc");
                        if let (true, Some((code, message))) = (version, status) {
                            answer = answer
                                .header("grpc-status", code)
                                .header("grpc-message", message);
                        }
                        let said = version && status.is_none();
                        let answer = answer.body(()).expect("an answer");
                        let Ok(mut stream) = respond.send_response(answer, version && !said) else {
                            return;
                        };
                        if said {
                            // One message, not compressed: the response's
                            // first field, the version's text.
                            let text = br#"{"version":"1"}"#;
                            let mut message =
                                vec![0, 0, 0, 0, text.len() as u8 + 2, 0x0a, text.len() as u8];
                            message.extend_from_slice(text);
                            let mut status = http::HeaderMap::new();
                            status.insert("grpc-status", http::HeaderValue::from_static("0"));
                            if stream.send_data(message.into(), false).is_err()
                                || stream.send_trailers(status).is_err()
                            {
                                return;
                            }
                        }
                        held.push((stream, request.into_body()));
                    }
                });
            }
        });
    });
    port
}

/// A JSON-RPC endpoint on loopback that answers every call with the
/// error of a method it does not have, the id it was asked with.
fn rpc() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
    let port = listener.local_addr().expect("its address").port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else {
                return;
            };
            std::thread::spawn(move || {
                let mut got = Vec::new();
                let mut buf = [0u8; 4096];
                loop {
                    let Ok(n) = stream.read(&mut buf) else {
                        return;
                    };
                    if n == 0 {
                        return;
                    }
                    got.extend_from_slice(&buf[..n]);
                    let text = String::from_utf8_lossy(&got).to_string();
                    let Some(end) = text.find("\r\n\r\n") else {
                        continue;
                    };
                    let length: usize = text[..end]
                        .lines()
                        .find_map(|l| {
                            let l = l.to_ascii_lowercase();
                            l.strip_prefix("content-length:")
                                .map(|v| v.trim().parse().unwrap_or(0))
                        })
                        .unwrap_or(0);
                    if got.len() < end + 4 + length {
                        continue;
                    }
                    let id: String = text[end + 4..]
                        .split("\"id\":")
                        .nth(1)
                        .unwrap_or("0")
                        .chars()
                        .take_while(char::is_ascii_digit)
                        .collect();
                    let answer = format!(
                        "{{\"jsonrpc\":\"2.0\",\"id\":{id},\"error\":{{\"code\":-32601,\"message\":\"Method not found\"}}}}"
                    );
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n",
                        answer.len()
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(answer.as_bytes());
                    got.clear();
                }
            });
        }
    });
    port
}

/// The binary, running, and the lines it wrote so far.
struct Binary {
    child: Child,
    lines: Arc<Mutex<Vec<String>>>,
}

impl Binary {
    /// The binary with these variables alone.
    fn start(vars: &[(&str, String)]) -> Binary {
        let mut command = Command::new(env!("CARGO_BIN_EXE_dad-router"));
        command
            .env_clear()
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for (k, v) in vars {
            command.env(k, v);
        }
        let mut child = command.spawn().expect("the binary runs");
        let lines = Arc::new(Mutex::new(Vec::new()));
        let out = child.stdout.take().expect("its output");
        let err = child.stderr.take().expect("its errors");
        for pipe in [Box::new(out) as Box<dyn Read + Send>, Box::new(err)] {
            let lines = lines.clone();
            std::thread::spawn(move || {
                for line in BufReader::new(pipe).lines() {
                    let Ok(line) = line else { return };
                    lines
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .push(line);
                }
            });
        }
        Binary { child, lines }
    }

    fn lines(&self) -> Vec<String> {
        self.lines
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The first line that holds `what`, within `within`.
    fn line(&self, what: &str, within: Duration) -> String {
        let deadline = Instant::now() + within;
        loop {
            if let Some(l) = self.lines().into_iter().find(|l| l.contains(what)) {
                return l;
            }
            assert!(
                Instant::now() < deadline,
                "no line with {what}:\n{}",
                self.lines().join("\n")
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Sends `signal`, and waits for the end: its status's code.
    fn signal(mut self, signal: &str) -> (Option<i32>, Vec<String>) {
        let pid = self.child.id().to_string();
        let sent = Command::new("kill")
            .args([&format!("-{signal}"), &pid])
            .status()
            .expect("kill runs");
        assert!(sent.success());
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            if let Some(status) = self.child.try_wait().expect("its status") {
                // What it wrote last is read to its end.
                std::thread::sleep(Duration::from_millis(100));
                return (status.code(), self.lines());
            }
            if Instant::now() >= deadline {
                let _ = self.child.kill();
                panic!("not stopped within 15 s:\n{}", self.lines().join("\n"));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for Binary {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `"<key>":<number>` of a JSON line.
fn number(line: &str, key: &str) -> u16 {
    line.split(&format!("\"{key}\":"))
        .nth(1)
        .and_then(|t| {
            t.split(|c: char| !c.is_ascii_digit())
                .next()
                .and_then(|n| n.parse().ok())
        })
        .unwrap_or_else(|| panic!("no {key} in {line}"))
}

/// A request to `port`: its status and its body.
fn get(port: u16, path: &str) -> (u16, String) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the port");
    let ask = format!("GET {path} HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n");
    stream.write_all(ask.as_bytes()).expect("sent");
    let mut answer = String::new();
    stream.read_to_string(&mut answer).expect("answered");
    let status = answer[9..12].parse().expect("a status");
    let body = answer
        .split_once("\r\n\r\n")
        .map_or(String::new(), |(_, b)| b.to_string());
    (status, body)
}

/// A socket of the network, as the kernel lists it: its protocol, its
/// state, its local port, its remote port.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Socket {
    protocol: &'static str,
    listening: bool,
    local: u16,
    remote: u16,
}

/// The network sockets the process `pid` holds, by the inodes of its
/// open files and the kernel's tables of TCP and UDP.
fn sockets(pid: u32) -> Vec<Socket> {
    let mut inodes = Vec::new();
    for entry in std::fs::read_dir(format!("/proc/{pid}/fd")).expect("its files") {
        let Ok(entry) = entry else { continue };
        let Ok(link) = std::fs::read_link(entry.path()) else {
            continue;
        };
        let link = link.to_string_lossy().to_string();
        if let Some(inode) = link
            .strip_prefix("socket:[")
            .and_then(|l| l.strip_suffix(']'))
        {
            inodes.push(inode.to_string());
        }
    }
    let mut table: BTreeMap<String, Socket> = BTreeMap::new();
    for (protocol, file) in [
        ("tcp", "/proc/net/tcp"),
        ("tcp", "/proc/net/tcp6"),
        ("udp", "/proc/net/udp"),
        ("udp", "/proc/net/udp6"),
        ("raw", "/proc/net/raw"),
        ("raw", "/proc/net/raw6"),
    ] {
        let Ok(text) = std::fs::read_to_string(file) else {
            continue;
        };
        for line in text.lines().skip(1) {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 10 {
                continue;
            }
            let port = |a: &str| {
                a.rsplit(':')
                    .next()
                    .and_then(|p| u16::from_str_radix(p, 16).ok())
                    .unwrap_or(0)
            };
            table.insert(
                f[9].to_string(),
                Socket {
                    protocol,
                    listening: protocol == "tcp" && f[3] == "0A",
                    local: port(f[1]),
                    remote: port(f[2]),
                },
            );
        }
    }
    inodes
        .iter()
        .filter_map(|inode| table.get(inode).cloned())
        .collect()
}

/// **The binary, end to end**: it starts on a provider that answers, says
/// `/health` ok and `/ready` 503 on both ports, opens no connection but to
/// the provider's two addresses, names no host and no key in a line or a
/// series, and stops on `SIGTERM` with status 0.
#[test]
fn the_binary_serves_connects_only_to_its_provider_names_no_host_and_stops_on_sigterm() {
    let (feed, node) = (grpc(), rpc());
    let binary = Binary::start(&[
        ("DAD_ROUTER_FEED_URL", format!("http://127.0.0.1:{feed}")),
        ("DAD_ROUTER_FEED_TOKEN", FEED_TOKEN.to_string()),
        (
            "DAD_ROUTER_RPC_URL",
            format!("http://127.0.0.1:{node}/{RPC_KEY}"),
        ),
        ("DAD_ROUTER_LISTEN_API", "127.0.0.1:0".to_string()),
        ("DAD_ROUTER_LISTEN_METRICS", "127.0.0.1:0".to_string()),
    ]);
    let listening = binary.line("\"event\":\"listening\"", Duration::from_secs(30));
    let (api, metrics) = (
        number(&listening, "api_port"),
        number(&listening, "metrics_port"),
    );
    assert_eq!(get(api, "/health"), (200, "ok".to_string()));
    binary.line("\"event\":\"started\"", Duration::from_secs(30));
    let mut series = String::new();
    for port in [api, metrics] {
        // The service logs the start before it hands its ports the
        // router: until then they say the router is starting.
        let deadline = Instant::now() + Duration::from_secs(10);
        let (status, body) = loop {
            let (status, body) = get(port, "/ready");
            if !body.contains("the router is starting") || Instant::now() >= deadline {
                break (status, body);
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        assert_eq!(status, 503, "{body}");
        // Nothing streamed, nothing answered: the store cold, neither
        // watched input held, the deploy of the `swap` program not read,
        // nor the venues' programs.
        assert!(
            body.contains(
                "\"codes\":[\"store_cold\",\"swap_config_unusable\",\"swap_program_unverified\",\"clock_missing\",\"rent_unreadable\",\"programs_unread\"]"
            ),
            "{body}"
        );
        series.push_str(&body);
    }
    // The feed's session, held.
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let (status, text) = get(metrics, "/metrics");
        assert_eq!(status, 200);
        if text.contains("\ndad_router_feed_sessions_total 1\n") {
            series.push_str(&text);
            break;
        }
        assert!(Instant::now() < deadline, "{text}");
        std::thread::sleep(Duration::from_millis(50));
    }

    // Every network socket it holds, looked at again and again: a port it
    // listens on, a connection to one of them, or one to the provider.
    let pid = binary.child.id();
    let mut seen_feed = false;
    for _ in 0..20 {
        for s in sockets(pid) {
            let ours = s.protocol == "tcp"
                && if s.listening {
                    s.local == api || s.local == metrics
                } else {
                    s.local == api || s.local == metrics || s.remote == feed || s.remote == node
                };
            assert!(ours, "a socket to nobody it was told of: {s:?}");
            seen_feed |= !s.listening && s.remote == feed;
        }
        let _ = get(api, "/ready");
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(seen_feed, "the feed's connection was never seen");

    let (code, lines) = binary.signal("TERM");
    assert_eq!(code, Some(0), "{}", lines.join("\n"));
    let all = lines.join("\n");
    for event in ["\"signal\":\"SIGTERM\"", "\"event\":\"stopped\""] {
        assert!(all.contains(event), "{event}:\n{all}");
    }
    for (what, text) in [("a line", &all), ("an answer", &series)] {
        for word in [
            "127.0.0.1".to_string(),
            format!(":{feed}"),
            format!(":{node}"),
            FEED_TOKEN.to_string(),
            RPC_KEY.to_string(),
        ] {
            assert!(!text.contains(&word), "{what} names {word}:\n{text}");
        }
    }
    assert!(
        lines
            .iter()
            .all(|l| l.starts_with("{\"ts\":\"") && l.ends_with('}')),
        "{all}"
    );
}

/// `SIGINT` stops it as `SIGTERM` does, also while its provider is not
/// reached yet.
#[test]
fn the_binary_stops_on_sigint_while_its_provider_is_not_reached() {
    let closed = TcpListener::bind("127.0.0.1:0").expect("a port");
    let nobody = closed.local_addr().expect("its address").port();
    drop(closed);
    let binary = Binary::start(&[
        ("DAD_ROUTER_FEED_URL", format!("http://127.0.0.1:{nobody}")),
        ("DAD_ROUTER_RPC_URL", format!("http://127.0.0.1:{nobody}")),
        ("DAD_ROUTER_LISTEN_API", "127.0.0.1:0".to_string()),
        ("DAD_ROUTER_LISTEN_METRICS", "127.0.0.1:0".to_string()),
    ]);
    let listening = binary.line("\"event\":\"listening\"", Duration::from_secs(30));
    let api = number(&listening, "api_port");
    let (status, body) = get(api, "/ready");
    assert_eq!(status, 503, "{body}");
    let (code, lines) = binary.signal("INT");
    assert_eq!(code, Some(0), "{}", lines.join("\n"));
    assert!(lines.iter().any(|l| l.contains("\"signal\":\"SIGINT\"")));
    assert!(
        lines
            .iter()
            .any(|l| l.contains("\"event\":\"stopped\",\"router\":false")),
        "{}",
        lines.join("\n")
    );
}

/// An argument, or a setting that does not read, stops it with status 1
/// and one line that says why.
#[test]
fn the_binary_refuses_an_argument_and_a_setting_that_does_not_read() {
    let status = Command::new(env!("CARGO_BIN_EXE_dad-router"))
        .env_clear()
        .arg("--help")
        .output()
        .expect("it runs");
    assert_eq!(status.status.code(), Some(1));
    let out = String::from_utf8_lossy(&status.stdout);
    assert!(out.contains("\"event\":\"refused\""), "{out}");
    let status = Command::new(env!("CARGO_BIN_EXE_dad-router"))
        .env_clear()
        .env("DAD_ROUTER_ROUTE_MAX_STEPS", "9")
        .output()
        .expect("it runs");
    assert_eq!(status.status.code(), Some(1));
    let out = String::from_utf8_lossy(&status.stdout);
    assert!(
        out.contains("\"event\":\"settings_refused\",\"variable\":\"DAD_ROUTER_ROUTE_MAX_STEPS\""),
        "{out}"
    );
}

/// A host the settings never named, in what the provider writes.
const OTHER_HOST: &str = "grpc-eu-7.provider-internal.example";

/// **What a provider writes is never written**: a feed answering its
/// version "unavailable" with a message naming another host is asked
/// again, logged as `failed`; one refusing the token stops the start,
/// naming `feed.token` and `token_refused`, with status 1. No line names
/// the host.
#[test]
fn a_providers_own_message_is_never_written() {
    let message = "use grpc-eu-7.provider-internal.example";
    for (code, refused) in [("14", false), ("16", true)] {
        let (feed, node) = (grpc_with(Some((code, message))), rpc());
        let binary = Binary::start(&[
            ("DAD_ROUTER_FEED_URL", format!("http://127.0.0.1:{feed}")),
            ("DAD_ROUTER_FEED_TOKEN", FEED_TOKEN.to_string()),
            ("DAD_ROUTER_RPC_URL", format!("http://127.0.0.1:{node}")),
            ("DAD_ROUTER_LISTEN_API", "127.0.0.1:0".to_string()),
            ("DAD_ROUTER_LISTEN_METRICS", "127.0.0.1:0".to_string()),
        ]);
        let lines = if refused {
            let line = binary.line("\"event\":\"fatal\"", Duration::from_secs(30));
            assert!(line.contains("feed.token"), "{line}");
            assert!(line.contains("token_refused"), "{line}");
            let mut binary = binary;
            let status = binary.child.wait().expect("it ends");
            assert_eq!(status.code(), Some(1));
            std::thread::sleep(Duration::from_millis(100));
            binary.lines()
        } else {
            let line = binary.line("\"event\":\"source_failed\"", Duration::from_secs(30));
            assert!(
                line.contains("\"source\":\"feed\",\"attempt\":1,\"failure\":\"failed\""),
                "{line}"
            );
            let (code, lines) = binary.signal("TERM");
            assert_eq!(code, Some(0));
            lines
        };
        let all = lines.join("\n");
        assert!(!all.contains(OTHER_HOST), "{all}");
        assert!(all.contains("\"event\":\"stopped\""), "{all}");
    }
}
