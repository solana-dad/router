//! **Byreal's calls, read back from a transaction** ([`DECODER`]): read
//! as the program it is built from lays them out
//! ([`dad_venue_raydium_clmm::decode`]), under Byreal's own names and
//! program, and its own `swap_v3_dyn` as `swap_v2`. Its events state no
//! fee.

use dad_decode::{Identity, Kind};
use dad_venue_raydium_clmm::decode::Decoder;

use crate::program::{instruction, PROGRAM};

/// The decoder's one value: what a registry is handed.
pub static DECODER: Decoder = Decoder::new(&IDENTITY).with_swaps(&[instruction::SWAP_V3_DYN]);

/// The module's own names and program ([`crate::MODULE`]'s `Info`). A
/// pool is its vaults' authority: no account of the program's is the same
/// for every pool.
static IDENTITY: Identity = Identity {
    name: crate::INFO.name,
    label: crate::INFO.label,
    aliases: crate::INFO.aliases,
    programs: &[PROGRAM],
    kind: Kind::Venue,
    never_traders: &[],
};
