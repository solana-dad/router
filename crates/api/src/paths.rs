//! **Every path the service answers**, with its methods and the ports it
//! is on: one table, which the service routes by and the OpenAPI file
//! (`crates/api/openapi.yaml`) describes, the one held to the other by
//! the tests of both.
//!
//! A path answers its methods (`HEAD` too where it takes `GET`), and 405
//! with no body to any other; a path not in the table is 404,
//! `{"error":"not_found","reason":"no such route"}`, on the request port,
//! and 404 with no body on the metrics port.

/// **Which port** a path is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Port {
    /// `listen.api`: the requests.
    Api,
    /// `listen.metrics`: what watches the router.
    Metrics,
}

/// **One path**: what it is, the methods it takes, the ports it is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Path {
    pub path: &'static str,
    pub methods: &'static [&'static str],
    pub ports: &'static [Port],
    /// The statuses it answers of its own, beside [`CONNECTION`]'s.
    pub statuses: &'static [u16],
}

/// **What any path may be answered by its connection**: a head or a body
/// that does not read (400), another method (405), a body past 256 KiB
/// (413), a head past 16 KiB (431).
pub const CONNECTION: &[u16] = &[400, 405, 413, 431];

const API: &[Port] = &[Port::Api];
const METRICS: &[Port] = &[Port::Metrics];
const BOTH: &[Port] = &[Port::Api, Port::Metrics];

/// **Every path**, in the order the reference lists them.
pub const PATHS: &[Path] = &[
    Path {
        path: "/quote",
        methods: &["GET", "POST"],
        ports: API,
        statuses: &[200, 404, 409, 422, 500, 503],
    },
    Path {
        path: "/quote/stream",
        methods: &["GET"],
        ports: API,
        statuses: &[101, 200, 426, 503],
    },
    Path {
        path: "/swap-instructions",
        methods: &["POST"],
        ports: API,
        statuses: &[200, 404, 409, 422, 500, 503],
    },
    Path {
        path: "/swap",
        methods: &["POST"],
        ports: API,
        statuses: &[200, 404, 409, 422, 500, 503],
    },
    Path {
        path: "/tx/v1",
        methods: &["POST"],
        ports: API,
        statuses: &[200, 503],
    },
    Path {
        path: "/venues",
        methods: &["GET"],
        ports: API,
        statuses: &[200],
    },
    Path {
        path: "/health",
        methods: &["GET"],
        ports: API,
        statuses: &[200],
    },
    Path {
        path: "/ready",
        methods: &["GET"],
        ports: BOTH,
        statuses: &[200, 503],
    },
    Path {
        path: "/metrics",
        methods: &["GET"],
        ports: METRICS,
        statuses: &[200, 500],
    },
];

/// **The path `path` names on `port`**, where it has one.
pub fn find(port: Port, path: &str) -> Option<&'static Path> {
    PATHS
        .iter()
        .find(|p| p.path == path && p.ports.contains(&port))
}

impl Path {
    /// Whether it takes `method`: one of its own, or `HEAD` where it
    /// takes `GET`.
    pub fn takes(&self, method: &str) -> bool {
        self.methods.contains(&method) || (method == "HEAD" && self.methods.contains(&"GET"))
    }

    /// **Every status it may be answered**, in order: its own and its
    /// connection's.
    pub fn answers(&self) -> Vec<u16> {
        let mut all: Vec<u16> = self.statuses.iter().chain(CONNECTION).copied().collect();
        all.sort_unstable();
        all.dedup();
        all
    }

    /// **A 405's `Allow`**: its methods, `HEAD` after `GET`, as the
    /// router has always said them (`GET,HEAD,POST`).
    pub fn allow(&self) -> String {
        let mut methods = Vec::new();
        for method in self.methods {
            methods.push(*method);
            if *method == "GET" {
                methods.push("HEAD");
            }
        }
        methods.join(",")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_path_is_found_on_its_ports_only_and_head_goes_with_get() {
        assert_eq!(find(Port::Api, "/quote").map(|p| p.path), Some("/quote"));
        assert!(find(Port::Metrics, "/quote").is_none());
        assert!(find(Port::Api, "/metrics").is_none());
        assert!(find(Port::Metrics, "/ready").is_some());
        let ready = find(Port::Api, "/ready").unwrap();
        assert!(ready.takes("GET") && ready.takes("HEAD") && !ready.takes("POST"));
        let swap = find(Port::Api, "/swap").unwrap();
        assert!(swap.takes("POST") && !swap.takes("HEAD") && !swap.takes("GET"));
    }
}
