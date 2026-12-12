//! **What a request may take of the service**: its head, its body, the
//! time a connection waits, the requests answered at once. The deadlines
//! of a quote and of a build are the router's settings
//! (`request.quote_ms`, 2 s, and `request.build_ms`, 5 s), and so is the
//! most requests in flight (`request.in_flight`, [`IN_FLIGHT`]): past them
//! a request is answered 503 `not_ready`, `request_deadline` or
//! `overloaded`. So are the connections open on each port
//! (`listen.max_connections`, [`CONNECTIONS`]).

use std::time::Duration;

/// A request's head, its blank line included, at most.
pub const HEAD_MOST: usize = 16 << 10;

/// A request's head, and its body, arrive within this of its first byte.
pub const HEAD_IN: Duration = Duration::from_secs(5);

/// A connection with no request waits this long, then is closed.
pub const IDLE: Duration = Duration::from_secs(60);

/// A request's body at most: past it, 413.
pub const BODY_MOST: usize = 256 << 10;

/// Connections open at once on each port at most, until the router's
/// settings say (`listen.max_connections`): past it, a connection accepted
/// is closed at once, unread, and counted
/// (`connections_refused_total{port}`).
pub const CONNECTIONS: usize = 4_096;

/// Requests of the request surface answered at once at most, until the
/// router's settings say (`request.in_flight`).
pub const IN_FLIGHT: usize = 4_096;
