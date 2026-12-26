//! **Program-derived addresses**, and the one every swap names: the
//! associated token account.
//!
//! The derivation is the chain's own rule (`find_program_address`): SHA-256
//! of the seeds, the program and a marker, with the first bump from 255 down
//! whose hash is not a point of the ed25519 curve. It is computed by
//! `dad-wire`, which depends on nothing; the tests hold it to
//! `solana-address` on random seeds.
//!
//! A derivation costs a few hashes and a curve test: tens of microseconds,
//! which is tens of quotes. A module keeps the addresses it derived for a
//! pool, so that the quotes of a pool it follows derive none; what it names
//! from an account's bytes alone, with nothing opened, is derived once a
//! thread ([`kept`]). A wallet's
//! accounts, which a leg names and no pool keeps (its token accounts, and
//! what a program keeps of it at an address of its own, [`of_wallet`]),
//! are remembered by whoever builds legs and lent to the modules that
//! build them ([`Atas::lent`]). With the feature `count`, the module
//! `count` says how many a thread derived, and a test can hold a path to
//! that.

use std::cell::RefCell;
use std::collections::HashMap;

use dad_venue::Address;
use dad_wire::pda;

use crate::address::ASSOCIATED_TOKEN_PROGRAM;

/// The most seeds an address is derived from, the bump included.
pub use dad_wire::pda::MAX_SEEDS;
/// The most bytes a seed has.
pub use dad_wire::pda::MAX_SEED_LEN;

/// The address `seeds` derive under `program`, and its bump. `None` where
/// the seeds are more than a derivation takes ([`MAX_SEEDS`] with the bump,
/// [`MAX_SEED_LEN`] bytes each).
pub fn find(seeds: &[&[u8]], program: &Address) -> Option<(Address, u8)> {
    #[cfg(feature = "count")]
    count::one();
    pda::find_program_address(seeds, program.as_array())
        .map(|(key, bump)| (Address::new_from_array(key), bump))
}

/// The most addresses a thread keeps ([`kept`]): past it, all are let go.
const KEPT_MOST: usize = 4_096;

/// The addresses kept, by their seeds, each after its length, and the
/// program; and the bytes a question is written in.
type Kept = (HashMap<Box<[u8]>, Option<(Address, u8)>>, Vec<u8>);

thread_local! {
    static KEPT: RefCell<Kept> = RefCell::new((HashMap::new(), Vec::new()));
}

/// **[`find`], derived once a thread**: for the addresses a module names
/// from an account's bytes alone (its vaults, the accounts of its book),
/// where nothing opened keeps them between two writes. The writer asks
/// what an account names at every write of it, and the same seeds under
/// the same program always give the same address. A thread keeps 4,096 of
/// them, under a megabyte.
pub fn kept(seeds: &[&[u8]], program: &Address) -> Option<(Address, u8)> {
    KEPT.with_borrow_mut(|(kept, asked)| {
        asked.clear();
        for seed in seeds {
            asked.extend((seed.len() as u64).to_le_bytes());
            asked.extend(*seed);
        }
        asked.extend(program.as_ref());
        if let Some(found) = kept.get(asked.as_slice()) {
            return *found;
        }
        let found = find(seeds, program);
        if kept.len() >= KEPT_MOST {
            kept.clear();
        }
        kept.insert(asked.as_slice().into(), found);
        found
    })
}

/// [`ata`], derived once a thread ([`kept`]): a pool's own token account,
/// which its account does not name.
pub fn kept_ata(owner: &Address, token_program: &Address, mint: &Address) -> Option<Address> {
    let seeds: [&[u8]; 3] = [owner.as_ref(), token_program.as_ref(), mint.as_ref()];
    kept(&seeds, &ASSOCIATED_TOKEN_PROGRAM).map(|(address, _)| address)
}

/// The address `seeds` derive under `program` when they already carry the
/// bump. `None` where the seeds are too many or too long, or where the hash
/// is a point of the curve: such an address is not a program's.
pub fn create(seeds: &[&[u8]], program: &Address) -> Option<Address> {
    #[cfg(feature = "count")]
    count::one();
    pda::create_program_address(seeds, program.as_array()).map(Address::new_from_array)
}

/// **How many addresses this thread derived**: every [`find`] and
/// [`create`], answered or not. What a test or a benchmark holds a path to
/// ("a quote derives none"). Built with the feature `count` only.
#[cfg(feature = "count")]
pub mod count {
    use std::cell::Cell;

    thread_local! {
        static DERIVED: Cell<u64> = const { Cell::new(0) };
    }

    /// The derivations of this thread since it started.
    pub fn derived() -> u64 {
        DERIVED.with(Cell::get)
    }

    pub(super) fn one() {
        DERIVED.with(|n| n.set(n.get() + 1));
    }
}

/// **The associated token account** of `owner` for `mint` under
/// `token_program`, with its bump.
///
/// Read from the accounts lent to this thread ([`Atas::lent`]), where some
/// are. `None` only where no bump gives an address off the curve: one list of
/// seeds in 2²⁵⁵, the same case in which the chain's own derivation has no
/// answer. It is an `Option` and not a panic or a made-up address: a caller
/// declines, as for any account it cannot name.
pub fn ata_with_bump(
    owner: &Address,
    token_program: &Address,
    mint: &Address,
) -> Option<(Address, u8)> {
    LENT.with_borrow_mut(|lent| match lent {
        Some(atas) => atas.ata(owner, token_program, mint),
        None => derived(&Of::ata(owner, token_program, mint)),
    })
}

/// **The address `program` keeps of `wallet`**, from the one constant
/// `seed` and the wallet, with its bump: an account of the wallet's own
/// that a program derives (what a trader traded, say), which a leg names
/// and no pool keeps.
///
/// Read from the accounts lent to this thread ([`Atas::lent`]), where
/// some are, as a wallet's token accounts are: a build derives it once
/// however many legs name it. A seed of more than [`Atas::SEED_MOST`]
/// bytes is derived every time. `None` where no bump gives an address off
/// the curve, as [`find`].
pub fn of_wallet(seed: &[u8], wallet: &Address, program: &Address) -> Option<(Address, u8)> {
    let Some(of) = Of::wallet(seed, wallet, program) else {
        return find(&[seed, wallet.as_ref()], program);
    };
    LENT.with_borrow_mut(|lent| match lent {
        Some(atas) => atas.remembered(&of),
        None => derived(&of),
    })
}

/// What a remembered address is of: a wallet's associated token account,
/// by owner, token program and mint; or what a program keeps of a wallet,
/// by program, wallet and seed, the seed's length in its first byte and
/// its bytes after it. The two are kept apart whatever their bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Of {
    Ata([Address; 3]),
    Wallet([Address; 3]),
}

impl Of {
    fn ata(owner: &Address, token_program: &Address, mint: &Address) -> Of {
        Of::Ata([*owner, *token_program, *mint])
    }

    /// `None` where the seed is longer than a key holds.
    fn wallet(seed: &[u8], wallet: &Address, program: &Address) -> Option<Of> {
        let len = u8::try_from(seed.len())
            .ok()
            .filter(|&len| usize::from(len) <= Atas::SEED_MOST)?;
        let mut key = [0u8; 32];
        key[0] = len;
        key[1..=seed.len()].copy_from_slice(seed);
        Some(Of::Wallet([
            *program,
            *wallet,
            Address::new_from_array(key),
        ]))
    }
}

/// What `of` is, derived.
fn derived(of: &Of) -> Option<(Address, u8)> {
    match of {
        Of::Ata([owner, token_program, mint]) => {
            let seeds: [&[u8]; 3] = [owner.as_ref(), token_program.as_ref(), mint.as_ref()];
            find(&seeds, &ASSOCIATED_TOKEN_PROGRAM)
        }
        Of::Wallet([program, wallet, key]) => {
            let key = key.as_array();
            let seed = &key[1..=usize::from(key[0])];
            find(&[seed, wallet.as_ref()], program)
        }
    }
}

/// [`ata_with_bump`] without the bump.
pub fn ata(owner: &Address, token_program: &Address, mint: &Address) -> Option<Address> {
    ata_with_bump(owner, token_program, mint).map(|(address, _)| address)
}

thread_local! {
    /// The accounts lent to this thread, for the time of a call
    /// ([`Atas::lent`]): none between two.
    static LENT: RefCell<Option<Atas>> = const { RefCell::new(None) };
}

/// **The wallets' addresses a caller derived**, with their bumps: their
/// associated token accounts by owner, token program and mint, and what a
/// program keeps of a wallet ([`of_wallet`]) by program, wallet and seed.
/// [`Atas::PLACES`] places in pairs, each key in the pair its bytes point
/// to: a key asked is the fresher of its pair, and a new one takes the
/// place of the less fresh, so that a key asked again before two others
/// of its pair is never forgotten (the made-up wallets' accounts of a
/// shape among them, whatever wallets are built for between). Nothing is
/// refused. What is there is what a derivation gives; what is not is
/// derived. A build derives an account it needs once, and a thread that
/// builds for a wallet again derives none of its accounts.
#[derive(Debug)]
pub struct Atas {
    /// Made at the first account remembered.
    places: Vec<Option<Place>>,
    /// Whether it remembers: one that does not derives every time.
    keeps: bool,
}

impl Default for Atas {
    fn default() -> Atas {
        Atas {
            places: Vec::new(),
            keeps: true,
        }
    }
}

/// One remembered account: what it is of, its address and its bump.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place {
    of: Of,
    at: Address,
    bump: u8,
}

/// What is lent while a call runs: given back when it ends, however it
/// does, and what was lent before it lent again.
struct Loan<'a> {
    owner: &'a mut Atas,
    before: Option<Atas>,
}

impl Drop for Loan<'_> {
    fn drop(&mut self) {
        if let Some(lent) = LENT.replace(self.before.take()) {
            *self.owner = lent;
        }
    }
}

impl Atas {
    /// The places kept: 16,384 of 130 bytes, [`Atas::BYTES`] once made.
    pub const PLACES: usize = 16_384;

    /// **What a memory holds once made**: its places as laid out,
    /// 2,129,920 bytes. A router charges as much to its ledger for each
    /// thread that may answer, whose memory it is.
    pub const BYTES: usize = Atas::PLACES * size_of::<Option<Place>>();

    /// A memory that remembers nothing: every account is derived.
    pub fn passing() -> Atas {
        Atas {
            places: Vec::new(),
            keeps: false,
        }
    }

    /// The longest seed of an address kept of a wallet ([`of_wallet`]).
    pub const SEED_MOST: usize = 31;

    /// The pair of places of a key, the fresher first: its three
    /// addresses' bytes, folded and mixed, and what it is of.
    fn place(of: &Of) -> usize {
        let (mut mixed, keys) = match of {
            Of::Ata(keys) => (0u64, keys),
            Of::Wallet(keys) => (1u64, keys),
        };
        for key in keys {
            for word in key.to_bytes().as_chunks::<8>().0 {
                mixed = (mixed ^ u64::from_le_bytes(*word))
                    .rotate_left(23)
                    .wrapping_mul(0x9e37_79b9_7f4a_7c15);
            }
        }
        // Thirteen bits, a pair: below PLACES.
        2 * ((mixed >> 51) as usize % (Atas::PLACES / 2))
    }

    /// **`owner`'s associated account of `mint` under `token_program`, and
    /// its bump**: remembered, or derived and remembered. `None` where it
    /// has no address.
    pub fn ata(
        &mut self,
        owner: &Address,
        token_program: &Address,
        mint: &Address,
    ) -> Option<(Address, u8)> {
        self.remembered(&Of::ata(owner, token_program, mint))
    }

    /// What `of` is: remembered, or derived and remembered. The key asked
    /// is made the fresher of its pair. The fresher place is read first,
    /// as a memory of one place a key reads its one place, and a key found
    /// there costs nothing more; the less fresh is looked at only where it
    /// is not ([`Atas::remembered_else`]).
    #[inline]
    fn remembered(&mut self, of: &Of) -> Option<(Address, u8)> {
        let at = Atas::place(of);
        if let Some(Some(place)) = self.places.get(at) {
            if place.of == *of {
                return Some((place.at, place.bump));
            }
        }
        self.remembered_else(of, at)
    }

    /// **What `of` is where the fresher place of its pair, at `at`, is not
    /// it**: the less fresh, made the fresher where it is `of`; else
    /// derived, and remembered in the fresher place, the fresher made the
    /// less fresh and the less fresh forgotten.
    #[cold]
    #[inline(never)]
    fn remembered_else(&mut self, of: &Of, at: usize) -> Option<(Address, u8)> {
        if let Some(pair) = self.places.get_mut(at..at + 2) {
            if let Some(place) = &pair[1] {
                if place.of == *of {
                    let found = (place.at, place.bump);
                    pair.swap(0, 1);
                    return Some(found);
                }
            }
        }
        let (address, bump) = derived(of)?;
        if !self.keeps {
            return Some((address, bump));
        }
        if self.places.is_empty() {
            self.places = vec![None; Atas::PLACES];
        }
        if let Some(pair) = self.places.get_mut(at..at + 2) {
            // The less fresh is forgotten.
            pair[1] = pair[0];
            pair[0] = Some(Place {
                of: *of,
                at: address,
                bump,
            });
        }
        Some((address, bump))
    }

    /// **`f` with these accounts lent to its thread**: every [`ata`],
    /// [`ata_with_bump`] and [`of_wallet`] `f` calls, a module's leg among
    /// them, is read from them and remembered in them. A leg names its
    /// wallet's accounts of its two mints, and what its program keeps of
    /// the wallet, and the module that builds it keeps none: they are a
    /// wallet's, not a pool's. What is lent is the caller's, and
    /// nothing is kept once `f` ends. A memory that remembers nothing
    /// lends nothing.
    pub fn lent<R>(&mut self, f: impl FnOnce() -> R) -> R {
        if !self.keeps {
            return f();
        }
        let lent = std::mem::take(self);
        let _loan = Loan {
            before: LENT.replace(Some(lent)),
            owner: self,
        };
        f()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **The count is one a derivation**, answered or not, and each thread
    /// has its own.
    #[cfg(feature = "count")]
    #[test]
    fn the_count_is_one_a_derivation() {
        let program = ASSOCIATED_TOKEN_PROGRAM;
        let before = count::derived();
        let (_, bump) = find(&[b"a"], &program).unwrap();
        assert_eq!(count::derived() - before, 1);
        assert!(create(&[b"a", &[bump]], &program).is_some());
        assert_eq!(count::derived() - before, 2);
        assert!(ata(&program, &program, &program).is_some());
        assert_eq!(count::derived() - before, 3);
        // A seed too long: no address, and one derivation asked for.
        assert!(find(&[&[0u8; MAX_SEED_LEN + 1]], &program).is_none());
        assert!(create(&[&[0u8; MAX_SEED_LEN + 1]], &program).is_none());
        assert_eq!(count::derived() - before, 5);
        std::thread::spawn(|| assert_eq!(count::derived(), 0))
            .join()
            .unwrap();
    }

    /// **An address kept is the one derived**, asked once or again, and
    /// derived once; seeds split elsewhere, or under another program, are
    /// another question.
    #[test]
    fn an_address_kept_is_the_one_derived() {
        let programs = [[7; 32], [9; 32]].map(Address::new_from_array);
        let asked: [&[&[u8]]; 4] = [&[b"oracle"], &[b"ora", b"cle"], &[b"", b"oracle"], &[]];
        for program in &programs {
            for seeds in asked {
                let derived = find(seeds, program);
                assert!(derived.is_some());
                assert_eq!(kept(seeds, program), derived);
                #[cfg(feature = "count")]
                let before = count::derived();
                assert_eq!(kept(seeds, program), derived);
                #[cfg(feature = "count")]
                assert_eq!(count::derived(), before);
            }
            let of = [&programs[0], program, &programs[1]];
            assert_eq!(kept_ata(of[0], of[1], of[2]), ata(of[0], of[1], of[2]));
        }
    }

    use crate::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};

    /// A program that is nobody's: the derivation holds for every id.
    const PROGRAM: Address = Address::new_from_array([0x5a; 32]);

    /// splitmix64: reproducible addresses with no dependency.
    fn address(state: &mut u64) -> Address {
        let mut b = [0u8; 32];
        for c in b.chunks_mut(8) {
            *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
            let mut z = *state;
            z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
            z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
            c.copy_from_slice(&(z ^ (z >> 31)).to_le_bytes());
        }
        Address::new_from_array(b)
    }

    /// **The derivation is `solana-address`'s**, on any seeds and programs:
    /// the bump, the address, and the `None` of [`create`] for seeds that
    /// land on the curve (one bump in two does, on average, and the search
    /// walks through them). The seeds go up to [`MAX_SEED_LEN`] bytes and to
    /// fifteen a list, the most a search leaves room for the bump.
    #[test]
    fn the_derivation_is_solana_address() {
        let mut state = 0xd1ce_u64;
        let mut on_curve = 0;
        for i in 0..400usize {
            let program = address(&mut state);
            let a = address(&mut state);
            let b = address(&mut state);
            let n = 1 + i % 15;
            let seeds: Vec<&[u8]> = (0..n)
                .map(|j| match j % 3 {
                    0 => a.as_ref(),
                    1 => &b.as_ref()[..j % 33],
                    _ => b"seed",
                })
                .collect();
            let expected = Address::find_program_address(&seeds, &program);
            assert_eq!(find(&seeds, &program), Some(expected), "seeds {i}");
            for bump in [expected.1, expected.1.wrapping_add(1), 0] {
                let mut with: Vec<&[u8]> = seeds.clone();
                let bump = [bump];
                with.push(&bump);
                let real = Address::create_program_address(&with, &program).ok();
                on_curve += usize::from(real.is_none());
                assert_eq!(create(&with, &program), real, "seeds {i}, bump {}", bump[0]);
            }
        }
        assert!(
            on_curve > 0,
            "no case on the curve: the refusal is unproved"
        );
    }

    /// The limits refuse as the original does: seventeen seeds, or a seed of
    /// 33 bytes, are not an address. Sixteen and 32 are.
    #[test]
    fn the_seed_limits_are_solana_address() {
        let long = [7u8; MAX_SEED_LEN + 1];
        assert_eq!(create(&[&long], &PROGRAM), None);
        assert_eq!(find(&[&long], &PROGRAM), None);
        assert!(Address::create_program_address(&[&long], &PROGRAM).is_err());
        let too_many: Vec<&[u8]> = vec![b"s"; MAX_SEEDS + 1];
        assert_eq!(create(&too_many, &PROGRAM), None);
        assert!(Address::create_program_address(&too_many, &PROGRAM).is_err());
        let most: Vec<&[u8]> = vec![b"s"; MAX_SEEDS];
        assert_eq!(
            create(&most, &PROGRAM),
            Address::create_program_address(&most, &PROGRAM).ok()
        );
        // A search adds the bump: sixteen seeds leave it no room.
        assert_eq!(find(&most, &PROGRAM), None);
        let fits: Vec<&[u8]> = vec![&long[..MAX_SEED_LEN]; MAX_SEEDS - 1];
        assert_eq!(
            find(&fits, &PROGRAM),
            Some(Address::find_program_address(&fits, &PROGRAM))
        );
    }

    /// The associated token account is the derivation of (owner, token
    /// program, mint) under the associated-token program, in that order, for
    /// either token program.
    #[test]
    fn an_associated_token_account_is_its_three_seeds() {
        let mut state = 0xa7a_u64;
        for _ in 0..50 {
            let owner = address(&mut state);
            let mint = address(&mut state);
            for tp in [TOKEN_PROGRAM, TOKEN_2022_PROGRAM] {
                let expected = Address::find_program_address(
                    &[owner.as_ref(), tp.as_ref(), mint.as_ref()],
                    &ASSOCIATED_TOKEN_PROGRAM,
                );
                assert_eq!(ata_with_bump(&owner, &tp, &mint), Some(expected));
                assert_eq!(ata(&owner, &tp, &mint), Some(expected.0));
            }
            // The order of the seeds is part of the address.
            assert_ne!(
                ata(&owner, &TOKEN_PROGRAM, &mint),
                ata(&mint, &TOKEN_PROGRAM, &owner)
            );
            assert_ne!(
                ata(&owner, &TOKEN_PROGRAM, &mint),
                ata(&owner, &TOKEN_2022_PROGRAM, &mint)
            );
        }
    }

    /// **What the address memory answers is what a derivation gives**:
    /// for a thousand owners of one mint, asked twice in turn through
    /// one memory, among them keys that share a place, each answer is the
    /// derivation's; and a memory that passes remembers nothing.
    #[test]
    fn the_address_memory_answers_what_a_derivation_gives() {
        let program = TOKEN_PROGRAM;
        let mint = Address::new_from_array([9; 32]);
        let owner = |n: u32| {
            let mut bytes = [0u8; 32];
            bytes[..4].copy_from_slice(&n.to_le_bytes());
            Address::new_from_array(bytes)
        };
        let mut kept = Atas::default();
        let mut places = std::collections::BTreeMap::new();
        for _ in 0..2 {
            for n in 0..1_000 {
                let want = ata_with_bump(&owner(n), &program, &mint);
                assert_eq!(kept.ata(&owner(n), &program, &mint), want, "{n}");
                *places
                    .entry(Atas::place(&Of::ata(&owner(n), &program, &mint)))
                    .or_insert(0) += 1;
            }
        }
        // Some keys shared a pair of places, and took them from each
        // other.
        assert!(
            places.values().any(|&n| n > 4),
            "no three keys shared a pair of places"
        );
        // The same owner's of one mint under both token programs, and of
        // two mints: each its own, asked in turn.
        let other = TOKEN_2022_PROGRAM;
        for _ in 0..2 {
            for (program, mint) in [(program, mint), (other, mint), (program, other)] {
                let want = ata_with_bump(&owner(1), &program, &mint);
                assert_eq!(kept.ata(&owner(1), &program, &mint), want);
            }
        }
        let mut passing = Atas::passing();
        assert_eq!(
            passing.ata(&owner(1), &program, &mint),
            ata_with_bump(&owner(1), &program, &mint)
        );
        assert!(passing.places.is_empty());
    }

    /// **A key asked again is never forgotten for newer ones**: three keys
    /// of one pair of places, the first asked again after each of the
    /// other two, in turn, many times. The first is answered from the
    /// memory every time (its place changed by hand says so); the other
    /// two take each other's place, the less fresh forgotten, and are
    /// answered as a derivation answers them.
    #[test]
    fn a_key_asked_again_is_never_forgotten_for_newer_ones() {
        let program = TOKEN_PROGRAM;
        let mint = Address::new_from_array([9; 32]);
        let owner = |n: u32| {
            let mut bytes = [0u8; 32];
            bytes[..4].copy_from_slice(&n.to_le_bytes());
            Address::new_from_array(bytes)
        };
        let pair = Atas::place(&Of::ata(&owner(0), &program, &mint));
        let others: Vec<u32> = (1..)
            .filter(|&n| Atas::place(&Of::ata(&owner(n), &program, &mint)) == pair)
            .take(2)
            .collect();
        let mut atas = Atas::default();
        assert!(atas.ata(&owner(0), &program, &mint).is_some());
        atas.places[pair] = atas.places[pair].map(|p| Place { at: mint, ..p });
        for _ in 0..50 {
            for &n in &others {
                let want = ata_with_bump(&owner(n), &program, &mint);
                assert_eq!(atas.ata(&owner(n), &program, &mint), want, "{n}");
                assert_eq!(
                    atas.ata(&owner(0), &program, &mint).map(|(at, _)| at),
                    Some(mint),
                    "the key asked again was forgotten"
                );
            }
        }
    }

    /// **An account asked while a memory is lent is remembered in it**, and
    /// answered as a derivation answers it; the memory is the caller's
    /// again when the call ends, an unwinding one too, and what was lent
    /// before is lent on; a memory that passes lends nothing.
    #[test]
    fn a_memory_lent_remembers_what_the_call_derives_and_comes_back() {
        let program = TOKEN_PROGRAM;
        let (owner, mint) = (
            Address::new_from_array([3; 32]),
            Address::new_from_array([4; 32]),
        );
        let want = derived(&Of::ata(&owner, &program, &mint));
        let held = |atas: &Atas| atas.places.iter().flatten().count();
        let lends_nothing = || LENT.with_borrow(Option::is_none);
        let mut atas = Atas::default();
        let mut inner = Atas::default();
        assert_eq!(
            atas.lent(|| ata(&owner, &program, &mint)),
            want.map(|w| w.0)
        );
        assert!(lends_nothing());
        assert_eq!(held(&atas), 1);
        // Read again, from what it remembers: a place changed by hand.
        let place = Atas::place(&Of::ata(&owner, &program, &mint));
        atas.places[place] = atas.places[place].map(|p| Place { at: mint, ..p });
        assert_eq!(
            atas.lent(|| {
                let other = inner.lent(|| ata(&owner, &program, &mint));
                assert_eq!(other, want.map(|w| w.0), "its own memory");
                ata(&owner, &program, &mint)
            }),
            Some(mint),
            "the outer memory, lent on"
        );
        assert_eq!((held(&atas), held(&inner)), (1, 1));
        let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            atas.lent(|| std::panic::resume_unwind(Box::new(())))
        }));
        assert!(unwound.is_err() && lends_nothing());
        assert_eq!(held(&atas), 1);
        // Not lent, derived: and nothing remembered.
        assert_eq!(ata(&owner, &program, &mint), want.map(|w| w.0));
        let mut passing = Atas::passing();
        assert_eq!(
            passing.lent(|| {
                assert!(lends_nothing());
                ata(&owner, &program, &mint)
            }),
            want.map(|w| w.0)
        );
        assert_eq!(held(&passing), 0);
    }

    /// **What a program keeps of a wallet is its seed and the wallet**, its
    /// address and bump the derivation's, lent or not, for seeds of no byte
    /// to the longest a key holds and one longer; remembered in a memory
    /// lent, but for the longer one, and kept apart from a token account
    /// whose key has the same bytes.
    #[test]
    fn what_a_program_keeps_of_a_wallet_is_its_seed_and_the_wallet() {
        let mut state = 0x0fa1_1e75_u64;
        let mut atas = Atas::default();
        let held = |atas: &Atas| atas.places.iter().flatten().count();
        let long = [b'v'; Atas::SEED_MOST + 1];
        for len in [0, 1, 23, Atas::SEED_MOST, Atas::SEED_MOST + 1] {
            let (program, wallet) = (address(&mut state), address(&mut state));
            let seed = &long[..len];
            let want = Address::find_program_address(&[seed, wallet.as_ref()], &program);
            assert_eq!(of_wallet(seed, &wallet, &program), Some(want), "{len}");
            let before = held(&atas);
            for _ in 0..2 {
                assert_eq!(
                    atas.lent(|| of_wallet(seed, &wallet, &program)),
                    Some(want),
                    "{len}, lent"
                );
            }
            let kept = usize::from(len <= Atas::SEED_MOST);
            assert_eq!(held(&atas), before + kept, "{len}");
        }
        // Two seeds that differ by a last zero byte: two addresses, each
        // its own, asked in turn.
        let (program, wallet) = (address(&mut state), address(&mut state));
        for _ in 0..2 {
            for seed in [&b"v"[..], &b"v\0"[..]] {
                let want = Address::find_program_address(&[seed, wallet.as_ref()], &program);
                assert_eq!(atas.lent(|| of_wallet(seed, &wallet, &program)), Some(want));
            }
        }
        // A token account whose owner, token program and mint are the
        // bytes of a wallet's key: each its own, asked in turn.
        let (program, wallet) = (address(&mut state), address(&mut state));
        let Some(Of::Wallet([_, _, key])) = Of::wallet(b"seed", &wallet, &program) else {
            panic!("a key of a wallet")
        };
        let account = Address::find_program_address(
            &[program.as_ref(), wallet.as_ref(), key.as_ref()],
            &ASSOCIATED_TOKEN_PROGRAM,
        );
        let kept = Address::find_program_address(&[b"seed", wallet.as_ref()], &program);
        assert_ne!(account, kept);
        let mut atas = Atas::default();
        for _ in 0..2 {
            assert_eq!(atas.ata(&program, &wallet, &key), Some(account));
            assert_eq!(
                atas.lent(|| of_wallet(b"seed", &wallet, &program)),
                Some(kept)
            );
        }
        assert_eq!(held(&atas), 2);
    }

    /// **What a thread's memory holds is what the pages say**: 16,384
    /// places of 130 bytes as laid out, 2,129,920 bytes once made
    /// ([`Atas::BYTES`], what a router charges a thread), the figure the
    /// build's page, the settings' and the metrics' each give for a
    /// thread. Neither the layout nor a page changes without the other.
    #[test]
    fn what_a_threads_memory_holds_is_what_the_pages_say() {
        let place = size_of::<Option<Place>>();
        assert_eq!((place, Atas::BYTES), (130, 2_129_920));
        let digits = Atas::BYTES.to_string();
        let mut figure = String::new();
        for (at, digit) in digits.chars().enumerate() {
            if at > 0 && (digits.len() - at).is_multiple_of(3) {
                figure.push(',');
            }
            figure.push(digit);
        }
        let docs = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs");
        for page in ["build.md", "settings.md", "metrics.md"] {
            let text = std::fs::read_to_string(docs.join(page)).expect("the page");
            assert!(text.contains(&figure), "docs/{page} does not say {figure}");
        }
    }

    /// **A memory lent derives a wallet's address once**: asked twice, it
    /// derives one; not lent, each time.
    #[cfg(feature = "count")]
    #[test]
    fn a_memory_lent_derives_a_wallets_address_once() {
        let (program, wallet) = (PROGRAM, Address::new_from_array([7; 32]));
        let mut atas = Atas::default();
        let before = count::derived();
        atas.lent(|| {
            of_wallet(b"seed", &wallet, &program);
            of_wallet(b"seed", &wallet, &program);
        });
        assert_eq!(count::derived() - before, 1);
        of_wallet(b"seed", &wallet, &program);
        of_wallet(b"seed", &wallet, &program);
        assert_eq!(count::derived() - before, 3);
    }

    /// What a test asks the memory: a wallet's address by seed, wallet
    /// and program, or a token account by owner, token program and mint.
    #[derive(Debug, Clone)]
    enum Asked {
        Wallet(Vec<u8>, Address, Address),
        Ata(Address, Address, Address),
    }

    impl Asked {
        fn of(&self) -> Of {
            match self {
                Asked::Wallet(seed, wallet, program) => Of::wallet(seed, wallet, program).unwrap(),
                Asked::Ata(owner, program, mint) => Of::ata(owner, program, mint),
            }
        }

        /// Asked as a leg asks it, of the memory lent.
        fn ask(&self) -> Option<(Address, u8)> {
            match self {
                Asked::Wallet(seed, wallet, program) => of_wallet(seed, wallet, program),
                Asked::Ata(owner, program, mint) => ata_with_bump(owner, program, mint),
            }
        }

        /// What the chain's own derivation gives, worked out apart.
        fn want(&self) -> (Address, u8) {
            match self {
                Asked::Wallet(seed, wallet, program) => {
                    Address::find_program_address(&[seed.as_slice(), wallet.as_ref()], program)
                }
                Asked::Ata(owner, program, mint) => Address::find_program_address(
                    &[owner.as_ref(), program.as_ref(), mint.as_ref()],
                    &ASSOCIATED_TOKEN_PROGRAM,
                ),
            }
        }
    }

    /// **No remembered key answers for another that shares its pair of
    /// places**: two keys that differ in one part only (a seed and the
    /// same seed a zero byte longer; two seeds of one length; two wallets;
    /// two programs; a wallet's key and a token account whose owner, token
    /// program and mint are that key's bytes), the first remembered and
    /// moved by hand into the fresher place of the second's pair, and
    /// then into the less fresh, as if their bytes pointed there both.
    /// Each asked in turn inside a memory lent is what the chain's own
    /// derivation gives, worked out apart: the second is not answered
    /// with the first's address, wherever in the pair the first is.
    #[test]
    fn no_remembered_key_answers_for_another_in_its_pair() {
        let mut state = 0x0c01_115e_u64;
        let (p, q) = (address(&mut state), address(&mut state));
        let (w, v) = (address(&mut state), address(&mut state));
        let seed = b"user_volume_accumulator".to_vec();
        let mut longer = seed.clone();
        longer.push(0);
        let mut other = seed.clone();
        other[0] ^= 1;
        let kept = Asked::Wallet(seed.clone(), w, p);
        let Of::Wallet([a, b, c]) = kept.of() else {
            unreachable!()
        };
        let kinds = [
            ("a zero byte longer", Asked::Wallet(longer, w, p)),
            ("another seed of one length", Asked::Wallet(other, w, p)),
            ("another wallet", Asked::Wallet(seed.clone(), v, p)),
            ("another program", Asked::Wallet(seed, w, q)),
            ("a token account of the same bytes", Asked::Ata(a, b, c)),
        ];
        for ((what, asked), way) in kinds.iter().flat_map(|kind| [(kind, 0), (kind, 1)]) {
            assert_ne!(kept.want().0, asked.want().0, "{what}");
            let mut atas = Atas::default();
            assert_eq!(atas.lent(|| kept.ask()), Some(kept.want()), "{what}");
            let (from, to) = (Atas::place(&kept.of()), Atas::place(&asked.of()));
            let moved = atas.places[from].take();
            assert!(moved.is_some(), "{what}: remembered");
            // In the fresher place of the second's pair, or the less fresh.
            atas.places[to + way] = moved;
            for turn in 0..3 {
                for key in [asked, &kept] {
                    assert_eq!(
                        atas.lent(|| key.ask()),
                        Some(key.want()),
                        "{what}, place {way}, turn {turn}: {key:?}"
                    );
                }
            }
        }
    }

    /// **The memory forgets the least fresh key of a pair, and nothing
    /// else, and never refuses**: asks drawn over keys of a few pairs, five
    /// keys each, and over three times as many other keys as it has places,
    /// against a model that keeps the two freshest keys of each pair. A key
    /// is derived exactly where the model does not hold it (the thread's
    /// count of derivations says so), every answer is the derivation's,
    /// and no more than [`Atas::PLACES`] are held.
    #[cfg(feature = "count")]
    #[test]
    fn the_memory_forgets_the_least_fresh_of_a_pair_and_nothing_else() {
        use std::collections::HashMap;
        let mint = Address::new_from_array([3; 32]);
        let owner = |n: u64| {
            let mut bytes = [0x5c; 32];
            bytes[..8].copy_from_slice(&n.to_le_bytes());
            Address::new_from_array(bytes)
        };
        let asked = |n: u64| Asked::Ata(owner(n), TOKEN_PROGRAM, mint);
        // Six pairs of five keys each.
        let mut by_pair: HashMap<usize, Vec<u64>> = HashMap::new();
        let mut groups: Vec<u64> = Vec::new();
        for n in 0.. {
            let keys = by_pair.entry(Atas::place(&asked(n).of())).or_default();
            keys.push(n);
            if keys.len() == 5 {
                groups.extend(keys.iter().copied());
                if groups.len() == 30 {
                    break;
                }
            }
        }
        let want: HashMap<u64, (Address, u8)> =
            groups.iter().map(|&n| (n, asked(n).want())).collect();
        let mut model: HashMap<usize, Vec<Of>> = HashMap::new();
        let mut atas = Atas::default();
        let mut draw = 0x1e57_f4e5_u64;
        let mut next = || {
            draw ^= draw << 13;
            draw ^= draw >> 7;
            draw ^= draw << 17;
            draw
        };
        let (mut hits, mut misses) = (0u32, 0u32);
        let others = 3 * Atas::PLACES as u64;
        let mut other = 1u64 << 40;
        for turn in 0..(others + 6_000) {
            let n = if turn < 3_000 || next() % 8 == 0 {
                groups[(next() % 30) as usize]
            } else {
                other += 1;
                other
            };
            let key = asked(n);
            let of = key.of();
            let pair = model.entry(Atas::place(&of)).or_default();
            let held = pair.contains(&of);
            pair.retain(|k| *k != of);
            pair.insert(0, of);
            pair.truncate(2);
            let before = count::derived();
            let answer = atas.lent(|| key.ask());
            let derived = count::derived() - before;
            assert_eq!(derived, u64::from(!held), "turn {turn}, key {n}");
            if let Some(want) = want.get(&n) {
                assert_eq!(answer, Some(*want), "turn {turn}, key {n}");
            } else {
                assert!(answer.is_some(), "turn {turn}: refused");
            }
            if held {
                hits += 1;
            } else {
                misses += 1;
            }
        }
        assert!(
            hits > 1_000 && misses > 2 * Atas::PLACES as u32,
            "{hits} {misses}"
        );
        // Every place is used, none more than once: the memory fills.
        assert_eq!(atas.places.len(), Atas::PLACES);
        let held = atas.places.iter().flatten().count();
        assert!(
            (Atas::PLACES * 9 / 10..=Atas::PLACES).contains(&held),
            "{held}"
        );
    }
}
