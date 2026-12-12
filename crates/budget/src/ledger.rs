//! The ledger: parts, their bytes, their bounds.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::limit::{BudgetError, Limit, GIB};
use crate::report::{Memory, PartReport, Report};

/// What the process holds beside what is counted, over what is counted:
/// `F = 1.38`, as `(138, 100)`. Measured as 1.07 on a store just filled
/// and 1.38 after it was written over for hours.
pub const FACTOR: (u64, u64) = (138, 100);
/// The most names [`Ledger::undeclared`] keeps: past them, the first are
/// enough to say what is wrong.
pub const UNDECLARED_MOST: usize = 64;
/// The share of the limit kept for what no part counts: 5 %.
pub const HEADROOM_PERCENT: u64 = 5;
/// With no limit, the bounds that are not the state tier's are the ones
/// they have under this one.
pub const UNLIMITED_AS: u64 = 8 * GIB;
/// The most the memos take together: 3.5 % of the budget.
pub const MEMO_BPS_MAX: u32 = 350;
/// Work nobody asked for (reading ahead, loading a snapshot) is done only
/// while the state tier is under this share of its bound.
pub const ROOM_PERCENT: u64 = 90;
/// Above this share of the limit, the kernel's figure sets what the parts
/// may count together ([`Ledger::resident`]): so near the limit, what is
/// counted is most of what is held. Under it a figure is read only while
/// it cuts already.
pub const OBSERVE_FROM_PERCENT: u64 = 90;

/// How a part is bounded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tier {
    /// A bound of its own, in bytes, the same at any limit.
    Fixed,
    /// A share of the budget: what is cheap to compute again.
    Memo,
    /// The rest of the budget, one bound for every state part together.
    State,
}

impl Tier {
    /// Its name, as a report and a label say it.
    pub fn name(self) -> &'static str {
        match self {
            Tier::Fixed => "fixed",
            Tier::Memo => "memo",
            Tier::State => "state",
        }
    }
}

/// A part's bound.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bound {
    /// Bytes, for a fixed part.
    Bytes(u64),
    /// Basis points of the budget, for a memo, and at most `max` bytes.
    Share { bps: u16, max: Option<u64> },
    /// What the budget leaves, shared by the state tier.
    Rest,
}

/// A part, as the code that holds it declares it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PartSpec {
    /// Its name, unique: `store.rows`, `search.routes`.
    pub name: &'static str,
    pub tier: Tier,
    pub bound: Bound,
}

/// A part's number in its ledger.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PartId(u8);

impl PartId {
    /// Its place in the ledger's list, the order its specs were given in.
    pub fn index(self) -> usize {
        usize::from(self.0)
    }
}

/// No age is known: [`Ledger::oldest`] was never called.
const NO_AGE: u64 = u64::MAX;

/// A part's figures.
struct Part {
    spec: PartSpec,
    /// Its own bound, for a fixed part or a memo.
    bound: u64,
    entries: AtomicU64,
    bytes: AtomicU64,
    evicted: AtomicU64,
    evicted_bytes: AtomicU64,
    refused: AtomicU64,
    oldest: AtomicU64,
    reported: AtomicBool,
}

impl Part {
    fn new(spec: PartSpec, bound: u64) -> Part {
        Part {
            spec,
            bound,
            entries: AtomicU64::new(0),
            bytes: AtomicU64::new(0),
            evicted: AtomicU64::new(0),
            evicted_bytes: AtomicU64::new(0),
            refused: AtomicU64::new(0),
            oldest: AtomicU64::new(NO_AGE),
            reported: AtomicBool::new(false),
        }
    }
}

/// The ledger of every part a process holds.
///
/// Any thread charges and credits the parts it holds; the figures are
/// atomics, each exact, read together by [`Ledger::report`] without a lock
/// (a report taken while parts change is each figure at some moment of the
/// call).
pub struct Ledger {
    limit: Option<Limit>,
    /// The bytes shared, `B`; with no limit, the one at [`UNLIMITED_AS`].
    budget: u64,
    parts: Box<[Part]>,
    /// The state tier's bound before the kernel's figure cuts it;
    /// `u64::MAX` with no limit.
    state_bound: u64,
    state_bytes: AtomicU64,
    /// The kernel's last figure, with 0 for none yet.
    resident: AtomicU64,
    cut: AtomicU64,
    /// What every part may count together, by the kernel's figure; 0: the
    /// budget, no figure cut it.
    together: AtomicU64,
    /// The highest figure over the limit less the headroom that the parts
    /// were cut for; 0 since the last figure at or under it that gave room
    /// back.
    peak: AtomicU64,
    /// The names [`Ledger::part`] was asked for and has no part of.
    undeclared: Mutex<Vec<String>>,
}

impl Ledger {
    /// A ledger of `parts` under `limit`, and each part's number, in the
    /// order given. The parts are checked together: each named once; a
    /// fixed part bounded in bytes, a memo by a share, the state tier by
    /// the rest; the memos' shares at most [`MEMO_BPS_MAX`] together; and,
    /// under a limit, something left for the state tier.
    pub fn new(
        limit: Option<Limit>,
        parts: &[PartSpec],
    ) -> Result<(Ledger, Vec<PartId>), BudgetError> {
        if parts.len() > 256 {
            return Err(BudgetError::TooManyParts(parts.len()));
        }
        let budget = limit
            .unwrap_or(Limit::from_bytes(UNLIMITED_AS).expect("8 GiB is a limit"))
            .budget();
        let mut shares = 0u32;
        let mut others = 0u64;
        let mut made = Vec::with_capacity(parts.len());
        for (i, spec) in parts.iter().enumerate() {
            if spec.name.is_empty() {
                return Err(BudgetError::Unnamed);
            }
            if parts[..i].iter().any(|p| p.name == spec.name) {
                return Err(BudgetError::Twice(spec.name));
            }
            let bound = match (spec.tier, spec.bound) {
                (Tier::Fixed, Bound::Bytes(bytes)) => bytes,
                (Tier::Memo, Bound::Share { bps, max }) => {
                    shares += u32::from(bps);
                    let share = (u128::from(budget) * u128::from(bps) / 10_000) as u64;
                    max.map_or(share, |max| share.min(max))
                }
                (Tier::State, Bound::Rest) => 0,
                _ => return Err(BudgetError::Mismatched(spec.name)),
            };
            others = others.saturating_add(bound);
            made.push(Part::new(*spec, bound));
        }
        if shares > MEMO_BPS_MAX {
            return Err(BudgetError::Shares(shares));
        }
        let state_bound = match limit {
            None => u64::MAX,
            Some(_) if others >= budget => return Err(BudgetError::TooSmall { budget, others }),
            Some(_) => budget - others,
        };
        let ids = (0..made.len()).map(|i| PartId(i as u8)).collect();
        let ledger = Ledger {
            limit,
            budget,
            parts: made.into_boxed_slice(),
            state_bound,
            state_bytes: AtomicU64::new(0),
            resident: AtomicU64::new(0),
            cut: AtomicU64::new(0),
            together: AtomicU64::new(0),
            peak: AtomicU64::new(0),
            undeclared: Mutex::new(Vec::new()),
        };
        Ok((ledger, ids))
    }

    /// The part named `name`. A name no part has is remembered
    /// ([`Ledger::undeclared`]).
    pub fn part(&self, name: &str) -> Option<PartId> {
        let found = self
            .parts
            .iter()
            .position(|p| p.spec.name == name)
            .map(|i| PartId(i as u8));
        if found.is_none() {
            let mut names = self
                .undeclared
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            if names.len() < UNDECLARED_MOST && !names.iter().any(|n| n == name) {
                names.push(name.to_string());
            }
        }
        found
    }

    /// **The names a structure asked for and the ledger has no part of**
    /// ([`Ledger::part`] answered `None`), each once, in the order first
    /// asked, [`UNDECLARED_MOST`] at most. A structure that looks its part
    /// up by name and finds none counts nothing: whoever makes the ledger
    /// for a whole process holds this empty once every structure is made.
    pub fn undeclared(&self) -> Vec<String> {
        self.undeclared
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    /// The limit, if one was set.
    pub fn limit(&self) -> Option<Limit> {
        self.limit
    }

    /// The bytes the parts share, `B`.
    pub fn budget(&self) -> u64 {
        self.budget
    }

    /// `p` took `entries` more entries, of `bytes`.
    pub fn charge(&self, p: PartId, entries: u32, bytes: u64) {
        let Some(part) = self.parts.get(p.index()) else {
            return;
        };
        part.entries
            .fetch_add(u64::from(entries), Ordering::Relaxed);
        part.bytes.fetch_add(bytes, Ordering::Relaxed);
        if part.spec.tier == Tier::State {
            self.state_bytes.fetch_add(bytes, Ordering::Relaxed);
        }
        part.reported.store(true, Ordering::Relaxed);
    }

    /// `p` let go of `entries` entries, of `bytes`, as it was asked to or
    /// as they ended. Never below zero.
    pub fn credit(&self, p: PartId, entries: u32, bytes: u64) {
        let Some(part) = self.parts.get(p.index()) else {
            return;
        };
        let freed = sub(&part.bytes, bytes);
        sub(&part.entries, u64::from(entries));
        if part.spec.tier == Tier::State {
            sub(&self.state_bytes, freed);
        }
        part.reported.store(true, Ordering::Relaxed);
    }

    /// `p` forgot `entries` entries, of `bytes`, to make room: a credit,
    /// counted as an eviction.
    pub fn evicted(&self, p: PartId, entries: u32, bytes: u64) {
        let Some(part) = self.parts.get(p.index()) else {
            return;
        };
        self.credit(p, entries, bytes);
        part.evicted
            .fetch_add(u64::from(entries), Ordering::Relaxed);
        part.evicted_bytes.fetch_add(bytes, Ordering::Relaxed);
    }

    /// `p` could not admit an entry. It must never happen: a part forgets
    /// first. The report names a part that counted one, and readiness is
    /// red while any did.
    pub fn refused(&self, p: PartId) {
        let Some(part) = self.parts.get(p.index()) else {
            return;
        };
        part.refused.fetch_add(1, Ordering::Relaxed);
        part.reported.store(true, Ordering::Relaxed);
    }

    /// The age, in slots, of the least fresh entry `p` holds.
    pub fn oldest(&self, p: PartId, slots: u64) {
        let Some(part) = self.parts.get(p.index()) else {
            return;
        };
        part.oldest.store(slots.min(NO_AGE - 1), Ordering::Relaxed);
        part.reported.store(true, Ordering::Relaxed);
    }

    /// The bytes `p` may hold: a fixed part's or a memo's own bound; for a
    /// state part, the state tier's, which every state part shares and
    /// the kernel's figure may cut; `u64::MAX` for none.
    pub fn bound(&self, p: PartId) -> u64 {
        match self.parts.get(p.index()) {
            Some(part) if part.spec.tier == Tier::State => self.state_tier_bound(),
            Some(part) => part.bound,
            None => 0,
        }
    }

    /// The bytes `p` holds over its bound; for a state part, the state
    /// tier's over the tier's bound: what the tier's one order forgets.
    pub fn over(&self, p: PartId) -> u64 {
        match self.parts.get(p.index()) {
            Some(part) if part.spec.tier == Tier::State => self
                .state_bytes
                .load(Ordering::Relaxed)
                .saturating_sub(self.state_tier_bound()),
            Some(part) => part
                .bytes
                .load(Ordering::Relaxed)
                .saturating_sub(part.bound),
            None => 0,
        }
    }

    /// **What the state tier holds**, every state part together: what a
    /// part that forgets for the whole tier weighs against its bound,
    /// with no report made.
    pub fn state_bytes(&self) -> u64 {
        self.state_bytes.load(Ordering::Relaxed)
    }

    /// Whether the state tier is under [`ROOM_PERCENT`] of its bound:
    /// work nobody asked for may take room.
    pub fn room(&self) -> bool {
        let bound = self.state_tier_bound();
        if bound == u64::MAX {
            return true;
        }
        u128::from(self.state_bytes.load(Ordering::Relaxed)) * 100
            < u128::from(bound) * u128::from(ROOM_PERCENT)
    }

    /// **The kernel's figure of the bytes the process holds**, which says
    /// what the parts may count together, in place of the budget. The
    /// target is the limit less [`HEADROOM_PERCENT`], `T`.
    ///
    /// - A figure at or under `T` sets it to what the parts count now,
    ///   times `T` over the figure: they may grow in proportion to the room
    ///   the figure leaves. That is never under what they count; and while
    ///   a cut stands it is never under that cut either, so such a figure
    ///   only gives room back. A store forgets down to 90 % of its bound
    ///   once it starts: a bound that followed what is counted down would
    ///   make it forget a tenth more at every figure until the allocator
    ///   gave back. It is the budget at the most, which is no cut. With no
    ///   cut, only a figure above
    ///   [`OBSERVE_FROM_PERCENT`] of the limit is read: so near the limit,
    ///   what is counted is most of what is held. A process that holds `F`
    ///   times what it counts so settles at `T` whatever `F` is, what it
    ///   holds beside the parts with it.
    /// - A figure over `T` cuts, a byte less counted for each byte over:
    ///   the first, what the parts count now less its excess over `T`.
    ///   After it, only a figure over the highest one cut for, by its
    ///   excess over that one, until a figure at or under `T` gives room
    ///   back. One at or under `T` that gives none back does not end the
    ///   excess: the store forgot down to 90 % of the cut, what is counted
    ///   is that much under it, and a figure that crossed `T` again, the
    ///   allocator still holding what was forgotten, would cut a tenth
    ///   more of what is counted at each crossing.
    ///
    /// A cut is so taken once for an excess, however long the figure stays
    /// where it was. An allocator gives back what was forgotten later than
    /// it is forgotten, and may keep the holes it left: what the parts
    /// forgot for a cut is then room for what they take next, the figure
    /// stops growing, and cutting again for it would make them forget for
    /// nothing. The figure may therefore stay between `T` and the last one
    /// cut for; one that gives back falls under `T`, and the room is given
    /// back to the parts. The state tier may count what is left beside
    /// what the other parts hold, its own bound at the most. One thread
    /// feeds it.
    pub fn resident(&self, bytes: u64) {
        self.resident.store(bytes.max(1), Ordering::Relaxed);
        let Some(limit) = self.limit else { return };
        let percent = |p: u64| u128::from(limit.bytes()) * u128::from(p) / 100;
        let target = percent(100 - HEADROOM_PERCENT);
        let figure = u128::from(bytes.max(1));
        let counted: u128 = self
            .parts
            .iter()
            .map(|p| u128::from(p.bytes.load(Ordering::Relaxed)))
            .sum();
        let budget = u128::from(self.budget);
        // What the parts count now, in the proportion of the target to
        // the figure.
        let in_proportion = counted * target / figure;
        let may = u128::from(self.together.load(Ordering::Relaxed));
        let peak = u128::from(self.peak.load(Ordering::Relaxed));
        let cutting = may != 0;
        let (may, peak) = if figure <= target {
            // In proportion to the room left: never under what is counted,
            // and, while a cut stands, never under it: room comes back.
            // While none comes back, the excess cut for is the one that
            // stands: the parts forgot for it under it, and a figure over
            // the target again is the same excess until it passes the
            // highest one cut for.
            if cutting && in_proportion > may {
                (in_proportion, 0)
            } else if cutting {
                (may, peak)
            } else if figure > percent(OBSERVE_FROM_PERCENT) {
                (in_proportion, 0)
            } else {
                (0, 0)
            }
        } else if !cutting || peak == 0 {
            // The first figure over the target: a byte less counted for
            // each byte over, of what is counted now.
            let of = if cutting { may.min(counted) } else { counted };
            (of.saturating_sub(figure - target).max(1), figure)
        } else if figure > peak {
            (may.saturating_sub(figure - peak).max(1), figure)
        } else {
            (may, peak)
        };
        // The budget, or more: no cut.
        let (may, peak) = if may >= budget || may == 0 {
            (0, 0)
        } else {
            (may, peak)
        };
        self.together
            .store(u64::try_from(may).unwrap_or(0), Ordering::Relaxed);
        self.peak
            .store(u64::try_from(peak).unwrap_or(u64::MAX), Ordering::Relaxed);
        let cut = if may == 0 {
            0
        } else {
            let others =
                counted.saturating_sub(u128::from(self.state_bytes.load(Ordering::Relaxed)));
            let state = u64::try_from(may.saturating_sub(others)).unwrap_or(u64::MAX);
            self.state_bound.saturating_sub(state)
        };
        self.cut.store(cut, Ordering::Relaxed);
    }

    /// Every part's figures, in the order the parts were given, and the
    /// memory's.
    pub fn report(&self) -> Report {
        let parts = self
            .parts
            .iter()
            .map(|part| {
                let oldest = part.oldest.load(Ordering::Relaxed);
                PartReport {
                    name: part.spec.name,
                    tier: part.spec.tier,
                    entries: part.entries.load(Ordering::Relaxed),
                    bytes: part.bytes.load(Ordering::Relaxed),
                    bound: match part.spec.tier {
                        Tier::State => self.state_tier_bound(),
                        _ => part.bound,
                    },
                    evicted: part.evicted.load(Ordering::Relaxed),
                    evicted_bytes: part.evicted_bytes.load(Ordering::Relaxed),
                    refused: part.refused.load(Ordering::Relaxed),
                    oldest_slots: (oldest != NO_AGE).then_some(oldest),
                    reported: part.reported.load(Ordering::Relaxed),
                }
            })
            .collect();
        let resident = self.resident.load(Ordering::Relaxed);
        Report {
            memory: Memory {
                limit: self.limit.map(Limit::bytes),
                budget: self.budget,
                state_bound: self.state_tier_bound(),
                state_bytes: self.state_bytes.load(Ordering::Relaxed),
                resident: (resident != 0).then_some(resident),
                cut: self.cut.load(Ordering::Relaxed),
            },
            parts,
        }
    }

    fn state_tier_bound(&self) -> u64 {
        if self.state_bound == u64::MAX {
            return u64::MAX;
        }
        self.state_bound
            .saturating_sub(self.cut.load(Ordering::Relaxed))
    }
}

/// Takes `n` from `at`, never below zero; what was taken.
fn sub(at: &AtomicU64, n: u64) -> u64 {
    let was = at
        .fetch_update(Ordering::Relaxed, Ordering::Relaxed, |v| {
            Some(v.saturating_sub(n))
        })
        .unwrap_or(0);
    was.min(n)
}
