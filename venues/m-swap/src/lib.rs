//! M Swap as a protocol module: the dollars backed by M0's M, swapped one
//! for another.
//!
//! Modules: [`program`] (addresses, the dollars, discriminators),
//! [`accounts`] (the program's list, a dollar's own account and M's
//! multiplier, decoded without panicking), [`price`] (what a swap pays),
//! [`trade`] (the swap instruction). [`MSwapPool`] is an opened pair that
//! quotes and builds.
//!
//! # What the program supports
//!
//! - One account for every dollar it lists: each two of [`program::DOLLARS`]
//!   are a pair of it. A swap burns one for the M that backs it and mints
//!   the other for that M.
//! - The amount pinned is of dollars. That is the input and the output
//!   alike, but for USDKY, an atom of which is worth more than a dollar's:
//!   the module works out which amount burns, or mints, what is asked, so
//!   either side is quoted and built, both ways.
//! - No least output: a swap goes only through the `swap` program
//!   ([`dad_venue::Pool::requires_swap_program`]).
//! - Another wallet's account can be paid.
//!
//! # Pricing
//!
//! - No curve and no fee: one for one in dollars, whatever the amount, each
//!   side rounded down to an atom.
//! - USDKY is worth what it was when last counted, times what M earned
//!   since: the swap itself counts it first.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address; after
//!   [`dad_venue::Pool::work_out`] it reads no account. A leg reads none.
//! - Spot price ([`dad_venue::Pool::at_spot`]): what each atom is worth,
//!   rounded once outward. A sale of USDKY can be paid an atom over it: an
//!   atom burnt stands for every dollar short of the next one's.
//!
//! # Limits
//!
//! - Not listed: xoUSD, whose own program does not let M Swap mint or burn
//!   it; and M itself, which the program gives to a few wallets alone.
//! - What M earns between a quote and its swap: a sale of USDKY then leaves
//!   some of it with the trader ([`dad_venue::Pool::keeps_input`]), and a
//!   purchase is paid less, which the `swap` program holds to its floor.
//! - `unsupported`: USDKY where its issuer keeps a part of what M earned
//!   since it was last counted. The issuer keeps none today.
//! - `inactive`: a dollar taken off the program's list, or that no longer
//!   lets it in; a mint paused; an account of M's frozen.
//! - `no_depth`: more than the M that backs the input; a swap that moves
//!   less than an atom of M.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::MAX_SLACK_BPS_CAP;
use dad_venue::{
    Accounts, Address, Candidate, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, SignerBound, Venue, VenueId, Watch,
};

pub use pool::MSwapPool;

use accounts::Listed;
use program::{account, instruction, pair_at, DOLLARS, PAIRS, POOL, PROGRAM};

/// The module.
pub struct MSwap;

/// The module's one value: what a registry is handed.
pub static MODULE: MSwap = MSwap;

/// The program of a dollar and its own account.
const fn dollar(at: usize) -> Watch {
    Watch {
        owner: DOLLARS[at].program,
        role: Role::Other,
        prefix: &account::DOLLAR,
        len: None,
    }
}

/// The programs a swap can call: two of them, and the token programs. Each
/// with the length of its program-data account.
static ALSO_LOADS: [(Address, Image); 5] = [
    (DOLLARS[0].program, Image::Upgradeable(593_181)),
    (DOLLARS[1].program, Image::Upgradeable(547_285)),
    (DOLLARS[2].program, Image::Upgradeable(525_581)),
    (DOLLARS[3].program, Image::Upgradeable(420_629)),
    (DOLLARS[4].program, Image::Upgradeable(445_141)),
];

static INFO: Info = Info {
    id: VenueId(189),
    name: "MSwap",
    label: "M Swap",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(524_189),
    also_loads: &ALSO_LOADS,
    kind: Kind::Vaults,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: true,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::NEITHER,
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &account::POOL,
            len: None,
        },
        dollar(0),
        dollar(1),
        dollar(2),
        dollar(3),
        dollar(4),
    ],
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "1145aa6e8ca98ab8fdbd07c610b1bbf99763d28fb131c581cf4f1f8cb0c75471",
            401_360_913,
        ),
        ProgramBuild::new(
            DOLLARS[0].program,
            "8682431bf7e0cd2d3fb96efbf78ff04cb7f029d987dc49eff2525bcd7c5fb00f",
            401_378_485,
        ),
        ProgramBuild::new(
            DOLLARS[1].program,
            "cb205c82ca1434ce5ebfa877d2c2be5dbb3ad2e9da7aa1903804e3a71ecb203b",
            401_380_624,
        ),
        ProgramBuild::new(
            DOLLARS[2].program,
            "e379fd279f6f1f4fab8d7b97274eec4f024b9bd54b1dc2dea751d1e447f7631d",
            401_369_371,
        ),
        ProgramBuild::new(
            DOLLARS[3].program,
            "b162c35782b784419eb9947682cb9f75f63d9bfc43eb8a171dba7c8326324e7a",
            401_367_257,
        ),
        ProgramBuild::new(
            DOLLARS[4].program,
            "717ada6af609299c535e3dc1a2c4e4b14057d55873efede3d07325219deba647",
            479_079_193,
        ),
    ],
    // The pairs of the one account are paid out of the same M.
    words: dad_venue::Words {
        split: Some("shared_vault"),
        ..dad_venue::Words::OF_ITS_KIND
    },
};

impl Venue for MSwap {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP]
    }

    /// A swap does not write the program's account: it names it fourth, and
    /// the two mints seventh and eighth.
    fn unwritten(&self) -> Option<[usize; 3]> {
        Some([3, 6, 7])
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        self.names_pair(role, data, 0)
    }

    /// The list says nothing that stops the program.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        Listed::decode(data)
            .map(|_| true)
            .filter(|_| role == Role::Pool)
    }

    /// Each two of the dollars the module trades, listed or not: a pair keeps
    /// its place when the list changes.
    fn pairs(&self, data: &[u8]) -> u16 {
        Listed::decode(data).map_or(1, |_| PAIRS)
    }

    /// `None` for a pair of a dollar that is not listed. The program holds M
    /// alone: no vault is of either mint.
    fn names_pair(&self, role: Role, data: &[u8], pair: u16) -> Option<Named> {
        let listed = Listed::decode(data).filter(|_| role == Role::Pool)?;
        let pair = pair_at(pair)?;
        pair.iter()
            .all(|dollar| listed.has(dollar))
            .then_some(Named {
                mints: pair.map(|dollar| dollar.mint),
                vaults: [None, None],
            })
    }

    /// The program's one account, for each dollar it swaps.
    fn known(&self, mint: &Address) -> Vec<Address> {
        let trades = DOLLARS.iter().any(|dollar| dollar.mint == *mint);
        Vec::from_iter(trades.then_some(POOL))
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        MSwapPool::at(at.pool, at.pair, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    /// The row is the venue's on chain (`docs/deploy.md`); a maintainer
    /// writes it after the merge.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            max_impact_bps: 500,
            caps: 0,
            // None: the instruction carries no least output.
            rules: &[],
        }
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
