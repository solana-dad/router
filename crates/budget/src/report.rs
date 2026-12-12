//! What the ledger says of every part, for metrics and readiness.

use crate::ledger::Tier;

/// Every part's figures and the memory's, at one call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub memory: Memory,
    /// In the order the parts were given.
    pub parts: Vec<PartReport>,
}

/// The memory as a whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    /// The limit, in bytes; `None`: no limit was set.
    pub limit: Option<u64>,
    /// The bytes the parts share.
    pub budget: u64,
    /// The state tier's bound as it stands, the kernel's cut taken off;
    /// `u64::MAX` for none.
    pub state_bound: u64,
    /// What the state tier holds.
    pub state_bytes: u64,
    /// The kernel's last figure; `None`: none was fed, and the limit is
    /// held on what is counted alone.
    pub resident: Option<u64>,
    /// What the kernel's figure takes off the state tier's bound.
    pub cut: u64,
}

/// One part's figures. A part that holds its own figures (a module's
/// cache) fills one the same way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartReport {
    pub name: &'static str,
    pub tier: Tier,
    pub entries: u64,
    pub bytes: u64,
    /// The bytes it may hold; `u64::MAX` for none.
    pub bound: u64,
    /// Entries forgotten to make room, and their bytes.
    pub evicted: u64,
    pub evicted_bytes: u64,
    /// Entries it could not admit.
    pub refused: u64,
    /// The age of its least fresh entry, in slots; `None`: never said.
    pub oldest_slots: Option<u64>,
    /// Whether it ever said anything: charged, credited, refused or aged.
    pub reported: bool,
}

impl Report {
    /// The part named `name`.
    pub fn part(&self, name: &str) -> Option<&PartReport> {
        self.parts.iter().find(|p| p.name == name)
    }

    /// The parts that could not admit an entry: readiness is red, and
    /// names each.
    pub fn refusing(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.parts.iter().filter(|p| p.refused > 0).map(|p| p.name)
    }

    /// The parts that never said anything since the ledger was made. A
    /// structure declared and never charged is one whose bytes nobody
    /// counts: a test that runs the whole holds this empty.
    pub fn silent(&self) -> impl Iterator<Item = &'static str> + '_ {
        self.parts.iter().filter(|p| !p.reported).map(|p| p.name)
    }
}
