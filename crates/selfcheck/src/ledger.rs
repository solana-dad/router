//! **The router's own builds, joined to what landed** ([`Ledger`]).
//!
//! A build the router answered is kept by its identifier ([`BuildId`],
//! of this process only): a hash of its instructions that are not the chain's own (a budget, an
//! account made, a transfer, a token program's call), each by its program,
//! the number of its accounts and its data. A transaction that lands with
//! the same instructions has the same identifier, whatever its signer,
//! blockhash, priority fee or lookup tables; the build it joins is taken
//! out ([`Ledger::landed`]), so that it is judged once. What a build's legs
//! named ([`LegRecord`]) is what the program's fill is measured against
//! on the wire's axis (the input a build's first leg named) and the
//! drift's (what it quoted against the same amount quoted now).
//!
//! The ledger is bounded: a build is kept [`KEEP_SLOTS`] slots at most,
//! and past [`LEDGER`]'s bytes the oldest goes first, counted. Builds are
//! counted as authored, the transactions of the `swap` program as landed,
//! and those that joined a build as joined: a router that answers
//! builds and joins none ([`Ledger::stalled`]) has an identifier that drifted
//! from what it writes, which is a warning (`join_stalled`), never a red.

use std::collections::{HashMap, VecDeque};
use std::hash::{DefaultHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use dad_budget::{Bound, Ledger as Bytes, PartId, PartSpec, Tier};
use dad_venue::Address;

/// **The part the ledger is**: fixed, 4 MiB.
pub const LEDGER: PartSpec = PartSpec {
    name: "selfcheck.ledger",
    tier: Tier::Fixed,
    bound: Bound::Bytes(4 << 20),
};

/// **How long a build is kept**, in slots: what a blockhash lives, and
/// more.
pub const KEEP_SLOTS: u64 = 450;

/// **Builds authored with none joined** past which the ledger is said to
/// be stalled, while other transactions of the `swap` program land.
pub const STALLED_AUTHORED: u64 = 32;

/// What a build is counted at beside its legs.
pub const BUILD_BYTES: u64 = 96;
/// What each leg is counted at.
pub const LEG_BYTES: u64 = std::mem::size_of::<LegRecord>() as u64;

/// **A build's identifier**: see the [module](self).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BuildId(pub [u8; 16]);

impl BuildId {
    /// **The identifier of the instructions `ixs`**, each its program,
    /// the number of its accounts and its data, the chain's own programs'
    /// left out (`plumbing`); `None` where nothing is left.
    pub fn of<'a>(
        ixs: impl IntoIterator<Item = (&'a Address, usize, &'a [u8])>,
        plumbing: &[Address],
    ) -> Option<BuildId> {
        let mut halves = [DefaultHasher::new(), DefaultHasher::new()];
        halves[0].write(b"dad-build-id/1/a");
        halves[1].write(b"dad-build-id/1/b");
        let mut any = false;
        for (program, accounts, data) in ixs {
            if plumbing.contains(program) {
                continue;
            }
            any = true;
            for h in &mut halves {
                h.write(program.as_ref());
                h.write_u16(u16::try_from(accounts).unwrap_or(u16::MAX));
                h.write_u32(u32::try_from(data.len()).unwrap_or(u32::MAX));
                h.write(data);
            }
        }
        if !any {
            return None;
        }
        let mut out = [0u8; 16];
        out[..8].copy_from_slice(&halves[0].finish().to_le_bytes());
        out[8..].copy_from_slice(&halves[1].finish().to_le_bytes());
        Some(BuildId(out))
    }
}

/// **A leg of a build**, as the router answered it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LegRecord {
    /// Its venue's place in the registry.
    pub venue: usize,
    pub pool: Address,
    pub input: Address,
    pub output: Address,
    pub amount_in: u64,
    pub amount_out: u64,
    /// The route's input was exact.
    pub exact_in: bool,
    /// Its place in its route, from 0.
    pub hop: u8,
    /// The build let it take less than it named.
    pub takes_at_most: bool,
}

impl LegRecord {
    /// Whether its instruction names its input: the first leg of an
    /// exact-in route. Elsewhere the program chooses it (an exact output,
    /// or what the leg before paid).
    pub fn names_input(&self) -> bool {
        self.exact_in && self.hop == 0
    }
}

/// **A build the router answered**: its legs, and the head it was
/// answered at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Authored {
    pub legs: Vec<LegRecord>,
    pub slot: u64,
}

impl Authored {
    fn bytes(&self) -> u64 {
        BUILD_BYTES + LEG_BYTES * self.legs.len() as u64
    }
}

/// **What the ledger did.**
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct LedgerStats {
    pub authored: u64,
    pub landed: u64,
    pub joined: u64,
    pub evicted: u64,
    /// Builds kept now, and their bytes.
    pub held: u64,
    pub bytes: u64,
    /// Entries of the queue the oldest are let go in: one a build
    /// answered within [`KEEP_SLOTS`], kept or not.
    pub queued: u64,
}

#[derive(Default)]
struct Held {
    /// Each build kept, with the number of its entry in `order`.
    builds: HashMap<BuildId, (u64, Authored)>,
    /// Each build answered, by its number, in the order answered.
    order: VecDeque<(BuildId, u64, u64)>,
    next: u64,
    bytes: u64,
}

/// **The ledger of the router's builds**: see the [module](self).
pub struct Ledger {
    bytes: Option<(Arc<Bytes>, PartId)>,
    bound: u64,
    held: Mutex<Held>,
    authored: AtomicU64,
    landed: AtomicU64,
    joined: AtomicU64,
    evicted: AtomicU64,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Ledger {
    /// A ledger counted in the part `part` of `bytes` ([`LEDGER`]); in
    /// none, at [`LEDGER`]'s bound.
    pub fn new(bytes: Option<(Arc<Bytes>, PartId)>) -> Ledger {
        let bound = match &bytes {
            Some((b, part)) => b.bound(*part),
            None => match LEDGER.bound {
                Bound::Bytes(b) => b,
                _ => 0,
            },
        };
        Ledger {
            bytes,
            bound,
            held: Mutex::new(Held::default()),
            authored: AtomicU64::new(0),
            landed: AtomicU64::new(0),
            joined: AtomicU64::new(0),
            evicted: AtomicU64::new(0),
        }
    }

    /// **A build answered** at the head `slot`: kept by `id`, what is
    /// older than [`KEEP_SLOTS`] or past the bound let go first.
    pub fn authored(&self, id: BuildId, authored: Authored) {
        self.authored.fetch_add(1, Ordering::Relaxed);
        let bytes = authored.bytes();
        let slot = authored.slot;
        let mut held = lock(&self.held);
        let (mut gone, mut gone_bytes) = (0u32, 0u64);
        while let Some(&(old, at, n)) = held.order.front() {
            let aged = slot.saturating_sub(at) > KEEP_SLOTS;
            if !aged && held.bytes + bytes <= self.bound {
                break;
            }
            held.order.pop_front();
            // A build taken out by its landing, or answered again since,
            // is not this entry's.
            if held.builds.get(&old).is_some_and(|(m, _)| *m == n) {
                if let Some((_, a)) = held.builds.remove(&old) {
                    gone += 1;
                    gone_bytes += a.bytes();
                    held.bytes -= a.bytes().min(held.bytes);
                }
            }
        }
        let n = held.next;
        held.next += 1;
        if let Some((_, was)) = held.builds.insert(id, (n, authored)) {
            held.bytes -= was.bytes().min(held.bytes);
            self.credit(1, was.bytes());
        }
        held.order.push_back((id, slot, n));
        held.bytes += bytes;
        drop(held);
        if gone > 0 {
            self.evicted.fetch_add(u64::from(gone), Ordering::Relaxed);
            if let Some((b, part)) = &self.bytes {
                b.evicted(*part, gone, gone_bytes);
            }
        }
        if let Some((b, part)) = &self.bytes {
            b.charge(*part, 1, bytes);
        }
    }

    fn credit(&self, entries: u32, bytes: u64) {
        if let Some((b, part)) = &self.bytes {
            b.credit(*part, entries, bytes);
        }
    }

    /// **Whether a build of `id` is kept**, younger than [`KEEP_SLOTS`]
    /// at the head `slot`.
    pub fn has(&self, id: &BuildId, slot: u64) -> bool {
        lock(&self.held)
            .builds
            .get(id)
            .is_some_and(|(_, a)| slot.saturating_sub(a.slot) <= KEEP_SLOTS)
    }

    /// **A transaction of the `swap` program landed**, whoever's.
    pub fn landed_one(&self) {
        self.landed.fetch_add(1, Ordering::Relaxed);
    }

    /// **A transaction whose instructions are `id` landed** at `slot`:
    /// the build it joins, taken out, where one is kept and young enough.
    pub fn landed(&self, id: &BuildId, slot: u64) -> Option<Authored> {
        let mut held = lock(&self.held);
        let young = held
            .builds
            .get(id)
            .is_some_and(|(_, a)| slot.saturating_sub(a.slot) <= KEEP_SLOTS);
        if !young {
            return None;
        }
        let (_, authored) = held.builds.remove(id)?;
        held.bytes -= authored.bytes().min(held.bytes);
        drop(held);
        self.credit(1, authored.bytes());
        self.joined.fetch_add(1, Ordering::Relaxed);
        Some(authored)
    }

    /// Whether it holds a build: a transaction is looked up only then.
    pub fn holds(&self) -> bool {
        !lock(&self.held).builds.is_empty()
    }

    pub fn stats(&self) -> LedgerStats {
        let held = lock(&self.held);
        LedgerStats {
            authored: self.authored.load(Ordering::Relaxed),
            landed: self.landed.load(Ordering::Relaxed),
            joined: self.joined.load(Ordering::Relaxed),
            evicted: self.evicted.load(Ordering::Relaxed),
            held: held.builds.len() as u64,
            queued: held.order.len() as u64,
            bytes: held.bytes,
        }
    }

    /// **Whether the join is stalled**: [`STALLED_AUTHORED`] builds
    /// authored or more, none joined, and transactions of the `swap`
    /// program landing.
    pub fn stalled(&self) -> bool {
        let s = self.stats();
        s.authored >= STALLED_AUTHORED && s.joined == 0 && s.landed > 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROUTE: Address = Address::new_from_array([0x5A; 32]);
    const BUDGET: Address = Address::new_from_array([0xCB; 32]);

    fn leg() -> LegRecord {
        LegRecord {
            venue: 0,
            pool: Address::new_from_array([1; 32]),
            input: Address::new_from_array([2; 32]),
            output: Address::new_from_array([3; 32]),
            amount_in: 1_000,
            amount_out: 2_000,
            exact_in: true,
            hop: 0,
            takes_at_most: false,
        }
    }

    fn build(slot: u64) -> Authored {
        Authored {
            legs: vec![leg()],
            slot,
        }
    }

    /// The identifier leaves the chain's own instructions out: a build and
    /// its landing with another budget join; another amount does not.
    #[test]
    fn the_identifier_is_of_the_instructions_that_are_not_the_chains() {
        let id = |budget: &[u8], data: &[u8]| {
            BuildId::of([(&BUDGET, 0, budget), (&ROUTE, 9, data)], &[BUDGET])
        };
        assert_eq!(id(&[1, 2], &[7, 7]), id(&[9, 9, 9], &[7, 7]));
        assert_ne!(id(&[1, 2], &[7, 7]), id(&[1, 2], &[7, 8]));
        assert_eq!(BuildId::of([(&BUDGET, 0, &[1u8][..])], &[BUDGET]), None);
    }

    /// A build joins once, within its slots; after them, or a second time,
    /// it does not.
    #[test]
    fn a_build_joins_once_within_its_slots() {
        let l = Ledger::new(None);
        let a = BuildId([1; 16]);
        l.authored(a, build(100));
        assert!(l.has(&a, 100 + KEEP_SLOTS));
        assert_eq!(l.landed(&a, 120), Some(build(100)));
        assert_eq!(l.landed(&a, 121), None, "taken out");
        let b = BuildId([2; 16]);
        l.authored(b, build(100));
        assert_eq!(l.landed(&b, 101 + KEEP_SLOTS), None, "too old");
        let s = l.stats();
        assert_eq!((s.authored, s.joined), (2, 1));
        assert_eq!(
            (s.held, s.queued),
            (1, 2),
            "the landed build's entry waits for its age"
        );
    }

    /// **A build answered again is kept by its last answer**: the entry of
    /// its first, let go for its age, does not take the second with it.
    #[test]
    fn a_build_answered_again_is_kept_by_its_last_answer() {
        let l = Ledger::new(None);
        let a = BuildId([1; 16]);
        l.authored(a, build(100));
        l.authored(a, build(100));
        // The first entry is aged out by a build past its slots; the second
        // is as old, so both entries go, and the build with them.
        l.authored(BuildId([2; 16]), build(100 + KEEP_SLOTS + 1));
        assert!(!l.has(&a, 100 + KEEP_SLOTS + 1));
        let l = Ledger::new(None);
        l.authored(a, build(100));
        l.authored(a, build(300));
        // Past the first's slots and not the second's: the second stays.
        l.authored(BuildId([2; 16]), build(100 + KEEP_SLOTS + 1));
        assert!(
            l.has(&a, 100 + KEEP_SLOTS + 1),
            "the second answer was let go"
        );
        assert_eq!(l.stats().evicted, 0);
    }

    /// Past its bound the oldest build goes first, counted; builds past
    /// their slots go as new ones come.
    #[test]
    fn past_its_bound_the_oldest_goes_first_and_is_counted() {
        let l = Ledger::new(None);
        let per = build(0).bytes();
        let fits = l.bound / per;
        for n in 0..fits + 3 {
            let mut id = [0u8; 16];
            id[..8].copy_from_slice(&n.to_le_bytes());
            l.authored(BuildId(id), build(10));
        }
        let s = l.stats();
        assert_eq!(s.evicted, 3);
        assert!(s.bytes <= l.bound);
        assert!(!l.has(&BuildId([0; 16]), 10), "the first went");
        l.authored(BuildId([0xFF; 16]), build(10 + KEEP_SLOTS + 1));
        assert_eq!(l.stats().held, 1, "the aged went as a new one came");
    }

    /// Builds answered and none joined while the program's transactions
    /// land: stalled. None landed says nothing.
    #[test]
    fn builds_answered_and_none_joined_is_stalled() {
        let l = Ledger::new(None);
        for n in 0..STALLED_AUTHORED {
            let mut id = [0u8; 16];
            id[..8].copy_from_slice(&n.to_le_bytes());
            l.authored(BuildId(id), build(10));
        }
        assert!(!l.stalled(), "nothing landed");
        l.landed_one();
        assert!(l.stalled());
        l.landed(&BuildId([0; 16]), 11);
        assert!(!l.stalled());
    }
}
