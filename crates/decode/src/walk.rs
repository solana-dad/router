//! **The calls as a tree, and what each one logged.**
//!
//! # Who called whom
//!
//! Each call but a top-level instruction has a caller: the last call
//! before it at a lower height whose own calls have not ended, the
//! chain's own stack. The heights of the calls under an instruction are
//! ([`Heights`]):
//!
//! - the transaction's, where every inner call has one and no `invoke`
//!   line says another depth for one of them;
//! - else the logs', where every inner call has its `invoke [<depth>]`
//!   line: the depth is the height;
//! - else none, and the instruction is read by **the last program before
//!   it**, and marked as guessed:
//!
//! - a call of one of the chain's own programs, which move what they are
//!   told to and are no caller of anything a decoder reads (System,
//!   Compute Budget, SPL Token, Token-2022, the associated token account
//!   program: [`LEAVES`]), is the last call before it of any other
//!   program, or the instruction's;
//! - an event a program logs by calling itself (an anchor event, its data
//!   starting with [`EVENT_TAG`]) is the last call before it of its own
//!   program;
//! - any other call is the instruction's.
//!
//! A guessed tree is wrong wherever a caller moves after another of its
//! calls has returned: a route's own fee after its last venue is read as
//! that venue's, and a venue's move after it called a program outside
//! [`LEAVES`] as that program's; a call two levels down is read as one
//! level down. A reader of who called whom, or of what a transfer is for,
//! sees the mark ([`crate::Decoded::heights`]) and flags or refuses what
//! stands on it.
//!
//! The call a transfer is **for** is the nearest caller up the tree that
//! is not one of [`LEAVES`]: the rent of an account the associated token
//! program opens under a venue's call is the venue's call's.
//!
//! # What each call logged
//!
//! The runtime writes `Program <address> invoke [<depth>]` when a call
//! starts and `Program <address> success` or `… failed: …` when it ends.
//! The walk follows them over the calls, in order: a line between is the
//! call's on top, and of its own lines a `Program log: ` line is text and
//! a `Program data: ` line is one payload a field, read as the runtime's
//! base64 ([`crate::base64`]). A top-level instruction the runtime does
//! not log (a precompile's) is passed over. Where the lines and the calls
//! stop agreeing (another program, another depth, `Log truncated`) the
//! walk stops: a call whose end it did not reach has no logs, rather than
//! some of them, and a call with a payload that does not read has none
//! either. A call whose height the transaction gives and whose `invoke`
//! line says another depth stops the walk too.

use solana_address::Address;

use crate::base64;
use crate::tx::{CallAt, Tx};

/// The System program.
pub const SYSTEM_PROGRAM: Address = Address::from_str_const("11111111111111111111111111111111");
/// The Compute Budget program.
pub const COMPUTE_BUDGET_PROGRAM: Address =
    Address::from_str_const("ComputeBudget111111111111111111111111111111");
/// SPL Token.
pub const TOKEN_PROGRAM: Address =
    Address::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
/// Token-2022.
pub const TOKEN_2022_PROGRAM: Address =
    Address::from_str_const("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb");
/// The associated token account program.
pub const ASSOCIATED_TOKEN_PROGRAM: Address =
    Address::from_str_const("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");

/// SPL Token's native mint: wrapped SOL, and the mint a side of a swap
/// paid in lamports is counted in.
pub const NATIVE_MINT: Address =
    Address::from_str_const("So11111111111111111111111111111111111111112");
/// The native mint's decimals.
pub const NATIVE_DECIMALS: u8 = 9;

/// **The chain's own programs**, which no call is read as being for.
pub const LEAVES: [Address; 5] = [
    SYSTEM_PROGRAM,
    COMPUTE_BUDGET_PROGRAM,
    TOKEN_PROGRAM,
    TOKEN_2022_PROGRAM,
    ASSOCIATED_TOKEN_PROGRAM,
];

/// **The first bytes of an anchor event's data**, which a program logs by
/// calling itself: the first eight bytes of the SHA-256 of
/// `anchor:event`, as a little-endian `u64`.
pub const EVENT_TAG: [u8; 8] = [0xe4, 0x45, 0xa5, 0x2e, 0x51, 0xcb, 0x9a, 0x1d];

/// No call.
pub(crate) const NONE: u32 = u32::MAX;

/// **Where the heights of an instruction's calls came from**, and so
/// whether who called whom under it is the chain's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Heights {
    /// The transaction's: the chain's stack.
    Given,
    /// Not in the transaction, and each call's `invoke` line says its
    /// depth: the chain's stack too.
    Logged,
    /// Neither: read by the last program before each call. A move a
    /// caller makes after another of its calls has returned is read as
    /// that other call's.
    Guessed,
}

/// How far the walk of the logs got with a call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Logged {
    /// No line opened it.
    Unseen,
    /// A line opened it and none ended it.
    Open,
    /// Its lines are all there.
    Closed,
    /// One of its payloads does not read.
    Unread,
}

/// One call, as the walk read it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Node {
    pub at: CallAt,
    pub height: u8,
    /// The depth its `invoke` line says; 0 where no line opened it.
    pub depth: u8,
    pub caller: u32,
    /// The nearest caller that is none of [`LEAVES`].
    pub for_call: u32,
    pub leaf: bool,
    pub event: bool,
    pub logged: Logged,
}

/// One `Program data:` field, decoded into [`Walk::bytes`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct PayloadAt {
    pub node: u32,
    pub start: u32,
    pub end: u32,
}

/// **What the walk read**, kept from one transaction to the next.
#[derive(Debug, Default)]
pub(crate) struct Walk {
    pub nodes: Vec<Node>,
    /// The node of each top-level instruction.
    pub starts: Vec<u32>,
    /// `(node, line)`: a `Program log:` line of the node's own.
    pub lines: Vec<(u32, u32)>,
    pub payloads: Vec<PayloadAt>,
    pub bytes: Vec<u8>,
    pub stack: Vec<u32>,
    /// The base58 text of each key a call runs, as the logs write it.
    pub names: Vec<Name>,
    /// Where the heights of each top-level instruction's calls came from.
    pub heights: Vec<Heights>,
    /// The top-level instruction one of whose calls the transaction gives
    /// a height its `invoke` line contradicts.
    pub disagree: Option<u16>,
}

/// An address as text, in place: base58 is at most 44 characters.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Name {
    text: [u8; 44],
    len: u8,
}

impl Default for Name {
    fn default() -> Name {
        Name {
            text: [0; 44],
            len: 0,
        }
    }
}

impl std::fmt::Write for Name {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let start = self.len as usize;
        let end = start + s.len();
        self.text
            .get_mut(start..end)
            .ok_or(std::fmt::Error)?
            .copy_from_slice(s.as_bytes());
        self.len = end as u8;
        Ok(())
    }
}

impl Name {
    fn is(&self, text: &str) -> bool {
        self.len > 0 && &self.text[..self.len as usize] == text.as_bytes()
    }
}

impl Walk {
    pub fn clear(&mut self) {
        self.nodes.clear();
        self.starts.clear();
        self.lines.clear();
        self.payloads.clear();
        self.bytes.clear();
        self.stack.clear();
        self.names.clear();
        self.heights.clear();
        self.disagree = None;
    }

    /// The node of the call at `at`.
    pub fn index(&self, at: CallAt) -> Option<u32> {
        let start = *self.starts.get(at.outer as usize)?;
        let i = start as usize + at.inner.map_or(0, |i| i as usize + 1);
        (self.nodes.get(i)?.at == at).then_some(i as u32)
    }

    pub fn node(&self, at: CallAt) -> Option<&Node> {
        self.nodes.get(self.index(at)? as usize)
    }

    pub fn at(&self, node: u32) -> Option<CallAt> {
        self.nodes.get(node as usize).map(|n| n.at)
    }

    /// The `Program log:` lines of node `i`'s own, by their places.
    pub fn lines_of(&self, i: u32) -> &[(u32, u32)] {
        let from = self.lines.partition_point(|&(n, _)| n < i);
        let to = self.lines.partition_point(|&(n, _)| n <= i);
        &self.lines[from..to]
    }

    /// The payloads of node `i`, and the place of the first.
    pub fn payloads_of(&self, i: u32) -> (usize, &[PayloadAt]) {
        let from = self.payloads.partition_point(|p| p.node < i);
        let to = self.payloads.partition_point(|p| p.node <= i);
        (from, &self.payloads[from..to])
    }

    pub fn payload(&self, p: &PayloadAt) -> &[u8] {
        self.bytes
            .get(p.start as usize..p.end as usize)
            .unwrap_or_default()
    }
}

/// **A node for each of `tx`'s calls**, which [`Tx::check`] has passed,
/// with no caller yet.
pub(crate) fn nodes(tx: &Tx<'_>, w: &mut Walk) {
    for (i, call) in tx.calls.iter().enumerate() {
        if call.inner.is_none() {
            w.starts.push(i as u32);
        }
        w.nodes.push(Node {
            at: call.at(),
            height: 1,
            depth: 0,
            caller: NONE,
            for_call: NONE,
            leaf: tx
                .keys
                .get(call.program as usize)
                .is_some_and(|p| LEAVES.contains(p)),
            event: false,
            logged: Logged::Unseen,
        });
    }
}

/// **Who called whom**, over the nodes [`nodes`] made and the depths
/// [`logs`] read.
pub(crate) fn tree(tx: &Tx<'_>, w: &mut Walk) {
    let program = |i: usize| tx.keys.get(tx.calls[i].program as usize);
    let mut group = 0usize;
    let mut heights = Heights::Given;
    // Guessed: the last call that is neither a leaf nor an event.
    let mut last_mover = 0usize;
    for (i, call) in tx.calls.iter().enumerate() {
        if call.inner.is_none() {
            group = i;
            last_mover = i;
            let under = tx.calls[i + 1..]
                .iter()
                .take_while(|c| c.inner.is_some())
                .count();
            let inner = i + 1..i + 1 + under;
            heights = if tx.calls[inner.clone()]
                .iter()
                .all(|c| c.height.is_some_and(|h| h >= 2))
                && w.disagree != Some(call.outer)
            {
                Heights::Given
            } else if w.nodes[inner].iter().all(|n| n.depth >= 2) {
                Heights::Logged
            } else {
                Heights::Guessed
            };
            w.heights.push(heights);
            w.stack.clear();
            w.stack.push(i as u32);
            continue;
        }
        let mut node = w.nodes[i];
        let event_shaped = call.data.starts_with(&EVENT_TAG);
        if heights != Heights::Guessed {
            let h = match heights {
                Heights::Given => call.height.unwrap_or(2),
                _ => node.depth,
            };
            node.height = h;
            while let Some(&top) = w.stack.last() {
                if w.nodes[top as usize].height >= h {
                    w.stack.pop();
                } else {
                    break;
                }
            }
            let caller = w.stack.last().map_or(group, |&c| c as usize);
            node.caller = caller as u32;
            node.event = event_shaped && program(caller) == program(i);
            w.stack.push(i as u32);
        } else {
            // The last call of its own program before it, not an event.
            let own = event_shaped
                .then(|| {
                    (group..i)
                        .rev()
                        .find(|&j| !w.nodes[j].event && program(j) == program(i))
                })
                .flatten();
            if let Some(caller) = own {
                node.caller = caller as u32;
                node.event = true;
            } else if node.leaf {
                node.caller = last_mover as u32;
            } else {
                node.caller = group as u32;
                last_mover = i;
            }
            node.height = w.nodes[node.caller as usize].height.saturating_add(1);
        }
        let caller = w.nodes[node.caller as usize];
        node.for_call = if caller.leaf {
            caller.for_call
        } else {
            node.caller
        };
        w.nodes[i] = node;
    }
    w.stack.clear();
}

/// **Who logged what**, and the depth each call's `invoke` line says,
/// over the nodes [`nodes`] made.
pub(crate) fn logs(tx: &Tx<'_>, lines: &[&str], w: &mut Walk) {
    w.stack.clear();
    // Each program's text once, rather than each line's address read.
    w.names.clear();
    w.names.resize(tx.keys.len(), Name::default());
    for call in tx.calls {
        let i = call.program as usize;
        if let (Some(name), Some(key)) = (w.names.get_mut(i), tx.keys.get(i)) {
            if name.len == 0 {
                let _ = std::fmt::Write::write_fmt(name, format_args!("{key}"));
            }
        }
    }
    let mut next = 0usize;
    for (n, line) in lines.iter().enumerate() {
        let Some(rest) = line.strip_prefix("Program ") else {
            if *line == "Log truncated" {
                break;
            }
            continue;
        };
        if rest.starts_with("log: ") {
            if let Some(&top) = w.stack.last() {
                w.lines.push((top, n as u32));
            }
            continue;
        }
        if let Some(fields) = rest.strip_prefix("data: ") {
            // A line with no field is no payload.
            if let (Some(&top), false) = (w.stack.last(), fields.is_empty()) {
                for field in fields.split(' ') {
                    if !payload(w, top, field.as_bytes()) {
                        w.nodes[top as usize].logged = Logged::Unread;
                    }
                }
            }
            continue;
        }
        if rest.starts_with("return: ") || rest.starts_with("consumption: ") {
            continue;
        }
        let Some((address, what)) = rest.split_once(' ') else {
            continue;
        };
        let opens = what
            .strip_prefix("invoke [")
            .and_then(|d| d.strip_suffix(']'));
        let ends = what == "success" || what.starts_with("failed");
        if opens.is_none() && !ends {
            continue;
        }
        let names = &w.names;
        let is = |i: usize| {
            names
                .get(tx.calls[i].program as usize)
                .is_some_and(|n| n.is(address))
        };
        if let Some(depth) = opens {
            let Some(depth) = depth
                .parse::<u8>()
                .ok()
                .filter(|&d| d as usize == w.stack.len() + 1)
            else {
                break;
            };
            let mut i = next;
            if w.stack.is_empty() {
                // A top-level instruction the runtime does not log, with
                // no call under it, is passed over.
                while i < tx.calls.len()
                    && tx.calls[i].inner.is_none()
                    && !is(i)
                    && tx.calls.get(i + 1).is_none_or(|c| c.inner.is_none())
                {
                    i += 1;
                }
                if i >= tx.calls.len() || tx.calls[i].inner.is_some() || !is(i) {
                    break;
                }
            } else {
                let under = w.nodes[w.stack[0] as usize].at.outer;
                if i >= tx.calls.len()
                    || w.nodes[i].at.outer != under
                    || w.nodes[i].at.inner.is_none()
                    || !is(i)
                {
                    break;
                }
            }
            // A height the transaction gives is the depth its line says:
            // where it is not, neither says who called whom.
            if tx.calls[i].height.is_some_and(|h| h != depth) {
                w.disagree = Some(tx.calls[i].outer);
                break;
            }
            w.nodes[i].logged = Logged::Open;
            w.nodes[i].depth = depth;
            w.stack.push(i as u32);
            next = i + 1;
        } else {
            let Some(top) = w.stack.pop() else {
                break;
            };
            if !is(top as usize) {
                break;
            }
            let node = &mut w.nodes[top as usize];
            if node.logged == Logged::Open {
                node.logged = Logged::Closed;
            }
        }
    }
    w.stack.clear();
    // Each node's own lines together, in the order logged.
    w.lines.sort_unstable();
    w.payloads.sort_unstable();
}

/// Decodes one field into the walk's bytes, for node `i`; `false` where
/// it does not read.
fn payload(w: &mut Walk, i: u32, text: &[u8]) -> bool {
    let Some(len) = base64::decoded_len(text) else {
        return false;
    };
    let start = w.bytes.len();
    w.bytes.resize(start + len, 0);
    match base64::decode(text, &mut w.bytes[start..]) {
        Some(_) if u32::try_from(start + len).is_ok() => {
            w.payloads.push(PayloadAt {
                node: i,
                start: start as u32,
                end: (start + len) as u32,
            });
            true
        }
        _ => {
            w.bytes.truncate(start);
            false
        }
    }
}
