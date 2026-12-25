//! Whether a program still runs a build its module was proved on. No I/O.
//!
//! A module's quotes match its program only for the builds it was proved
//! against ([`dad_venue::Info::proved`]). A venue that upgrades its program may
//! pay differently from the next slot, and nothing in the pools' bytes says
//! so. This crate detects it:
//!
//! - [`image`]: a program's executable read out of its account (the
//!   upgradeable loader's data account, or an older loader's program account)
//!   up to the end of the ELF, named by its SHA-256 as modules name builds;
//! - [`guard`]: the programs a router follows, each watched through the
//!   account an upgrade writes. A venue (or the `swap` program's deploy) is
//!   unverified from the slot its code is written until its hash is one it
//!   was proved on, or one an operator accepts.
//!
//! # Guarantees
//!
//! - An older write than the one held, or the hash of a write a later one
//!   replaced, changes nothing.
//! - A request reads a venue's verdict with one atomic load.
//!
//! # Limits
//!
//! - What to do with an unverified venue (warn, or leave it out of routes) is
//!   the router's decision. Telling a maintainer about an upgrade is
//!   `checks/program-watch`'s job, from the same lists.
//! - Hashing is a function the caller runs where it has time for it.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod guard;
pub mod image;

pub use guard::{
    Followed, Guard, Hashed, Mark, Origin, Program, Running, Status, Subject, Unverified, Verdict,
    Why, Written,
};
pub use image::{Executable, Holder, Unreadable, PROGRAM_DATA_HEADER};

use dad_venue::{Address, Image, ProgramBuild};

/// **The builds of the `swap` program a router accepts**: the executable
/// deployed at the reference deploy (its case `swap-deploy`), which is the
/// one the repository's source builds (`program/build.txt`). The same
/// build at any other address is a deploy of the same program: a router
/// accepts it by its hash wherever it is deployed.
pub const SWAP_BUILDS: &[ProgramBuild] = &[ProgramBuild::new(
    Address::new_from_array(dad_wire::consts::PROGRAM_ID),
    "e88f9e2f1cd9eae695bf5afd0437107ff2cc9d0bdb10eb07f4288b76f2dbc81b",
    480_401_259,
)];

/// **The builds of the token programs the router is held to**: SPL Token
/// and Token-2022, which mainnet runs under the upgradeable loader, at
/// the builds every case of the bench runs (`conformance/README.md`).
/// An upgrade of either holds out the routes that move a token of it,
/// as an upgrade of a venue's program holds out the venue's. The
/// programs a transaction calls under a loader that cannot upgrade (the
/// associated token program, the memo program) are not followed.
pub const TOKEN_BUILDS: &[ProgramBuild] = &[
    ProgramBuild::new(
        Address::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA"),
        "8190d3f7ceb6cb7a7a8d8924bff89f9f611e15ce1f806f2b6237f3311a98f697",
        419_472_000,
    ),
    ProgramBuild::new(
        Address::from_str_const("TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb"),
        "3dde54d202caa2d10514fd58a154df5f26f07643f9f5fd0402ff08084f0cb954",
        460_497_271,
    ),
];

/// **A token program as a subject of the guard**: under the upgradeable
/// loader, accepting the builds of it [`TOKEN_BUILDS`] names.
pub fn token(program: Address) -> Subject {
    let builds = TOKEN_BUILDS
        .iter()
        .filter(|build| build.program == program)
        .map(|build| build.sha256)
        .collect();
    Subject::of(program, Image::Upgradeable(0), builds)
}

/// **The `swap` program's deploy at `program`** as a subject of the
/// guard: under the upgradeable loader, accepting `builds`.
pub fn swap(program: Address, builds: Vec<[u8; 32]>) -> Subject {
    // The length is the image's, which the deploy's own data account says;
    // the guard reads only how the code is held.
    Subject::of(program, Image::Upgradeable(0), builds)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The token programs' builds are named by the hash of each one's
    /// executable, one each, and a token program is followed by its data
    /// account (red: one followed by its own account, which an upgrade
    /// leaves as it was).
    #[test]
    fn the_token_programs_are_followed_by_their_data_accounts() {
        let [spl, t22] = TOKEN_BUILDS else {
            panic!("two builds");
        };
        assert_eq!(spl.sha256[..4], [0x81, 0x90, 0xd3, 0xf7]);
        assert_eq!(t22.sha256[..4], [0x3d, 0xde, 0x54, 0xd2]);
        let guard = Guard::new(vec![token(spl.program), token(t22.program)], &[]);
        for (at, build) in [spl, t22].into_iter().enumerate() {
            assert_eq!(
                Some(guard.programs()[at].key),
                image::program_data(&build.program)
            );
            assert_eq!(guard.builds(at, &build.program), [build.sha256]);
        }
    }

    /// The repository's `swap` build is named at the reference deploy, by
    /// the hash of its executable.
    #[test]
    fn the_repositorys_swap_build_is_the_reference_deploys() {
        let [build] = SWAP_BUILDS else {
            panic!("one build");
        };
        assert_eq!(build.program.to_bytes(), dad_wire::consts::PROGRAM_ID);
        assert_eq!(build.sha256[..4], [0xe8, 0x8f, 0x9e, 0x2f]);
        let guard = Guard::new(vec![swap(build.program, vec![build.sha256])], &[]);
        assert_eq!(
            guard.programs()[0].key.to_bytes(),
            dad_wire::consts::PROGRAM_DATA
        );
    }
}

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
