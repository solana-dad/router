//! **A pool narrowed**: one whose far arrays the store let go.
//!
//! A pool that walks reads its arrays near the price (the three nearest
//! each way, [`NEAR`](crate::bound::NEAR)) and, for a trade that moves the
//! price further, arrays past them: its far arrays, which the store files
//! apart and lets go first ([`dad_store::Class::Far`]). A state whose far
//! array is not held is [`Status::Narrowed`]: priced on what it holds, and
//! a quote that walks past it is refused by the pool's module with the
//! array's address, `not_held`, never a number. A far array not held
//! keeps its place in the state's list, not held: what the module reads
//! of it is the list's answer, not a read of the store counted as outside
//! the list. Every other account its quotes read that the store does not
//! hold makes the pool [`Status::Missing`] it, as before.
//!
//! **An account not on chain is no lack.** The store holds its absence,
//! and the pool's module is handed what the store holds: it reads it as
//! a state (a pair's bitmap extension or a pool's oracle never made, read
//! as none; a walk that ends at an array never made), or refuses the
//! pool `absent` with its address, which names no account to read. Such
//! a pool is [`Status::Absent`] only where its module refused it so
//! ([`crate::publish::status_of`]): what the store holds is the module's
//! to read, not the index's to judge.
//!
//! The rule reads the store alone, so that an index rebuilt from what the
//! store holds says what the index that followed it says.

use dad_search::market::Status;
use dad_venue::Address;

use crate::state::Read;

/// **Whether `key` is a far array** of a pool whose own account is `own`,
/// whose mints are `mints` and whose quotes read `near` near its price
/// each way: an account its quotes read past those, not a mint of its.
pub(crate) fn is_far(
    key: &Address,
    own: &Address,
    mints: &[Address; 2],
    near: &[Vec<Address>; 2],
) -> bool {
    key != own && !mints.contains(key) && !near.iter().flatten().any(|n| n == key)
}

/// **What a state's accounts say of its pool**, read one by one after
/// its own: the first that is not held (a far array not held aside), and
/// whether a far array is not held. One not on chain is held.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) struct Lacks {
    pub(crate) missing: Option<Address>,
    pub(crate) narrowed: bool,
}

impl Lacks {
    /// The account at `key`, read as `read`, `far` or not.
    pub(crate) fn see(&mut self, key: &Address, far: bool, read: Read) {
        match read {
            Read::Present(_) | Read::Absent(_) => {}
            Read::NotHeld if far => self.narrowed = true,
            Read::NotHeld => {
                self.missing.get_or_insert(*key);
            }
        }
    }

    /// **The status of the state**: stopped where its own account says
    /// so, else missing the first it does not hold, else narrowed, else
    /// trading.
    pub(crate) fn status(self, stopped: Option<&'static str>) -> Status {
        match (stopped, self.missing) {
            (Some(why), _) => Status::Stopped(why),
            (None, Some(key)) => Status::Missing(key),
            (None, None) if self.narrowed => Status::Narrowed,
            (None, None) => Status::Trades,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use dad_testkit::accounts::address;

    /// A far array not held narrows a pool; any other account not held
    /// makes it missing that account, the first of them; an account not
    /// on chain, a far array among them, is held, and lacks nothing; its
    /// own account stopping it says so first.
    ///
    /// Red (an absence held taken for a lack): `Absent(far)`.
    #[test]
    fn a_far_array_not_held_narrows_and_anything_else_lacking_is_missing() {
        let (own, base, quote) = (address("own"), address("base"), address("quote"));
        let (near, far, vault) = (address("near"), address("far"), address("vault"));
        let lists = [vec![near], vec![]];
        let mints = [base, quote];
        assert!(is_far(&far, &own, &mints, &lists));
        assert!(!is_far(&near, &own, &mints, &lists));
        assert!(!is_far(&base, &own, &mints, &lists));
        assert!(!is_far(&own, &own, &mints, &lists));
        let mut lacks = Lacks::default();
        lacks.see(&far, true, Read::NotHeld);
        assert_eq!(lacks.status(None), Status::Narrowed);
        lacks.see(&vault, false, Read::Present(3));
        assert_eq!(lacks.status(None), Status::Narrowed);
        let mut absent = lacks;
        absent.see(&far, true, Read::Absent(4));
        assert_eq!(absent.status(None), Status::Narrowed);
        let mut held = Lacks::default();
        held.see(&far, true, Read::Absent(4));
        held.see(&vault, false, Read::Absent(4));
        assert_eq!(held.status(None), Status::Trades);
        lacks.see(&near, false, Read::NotHeld);
        lacks.see(&vault, false, Read::NotHeld);
        assert_eq!(lacks.status(None), Status::Missing(near));
        // Not on chain after one not held: missing the one not held.
        let mut gone = lacks;
        gone.see(&vault, false, Read::Absent(5));
        assert_eq!(gone.status(None), Status::Missing(near));
        assert_eq!(lacks.status(Some("stopped")), Status::Stopped("stopped"));
    }
}
