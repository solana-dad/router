//! MetaDAO as a protocol module: the pool each futarchy DAO trades its own
//! token in, kept in the DAO's account.
//!
//! Modules: [`program`] (the address, discriminators), [`accounts`] (the
//! DAO), [`price`] (what a swap pays), [`trade`] (the instruction).
//! [`MetaDaoPool`] is an opened pool that quotes and builds. [`decode`]
//! reads the program's calls back from a transaction.
//!
//! # What the program supports
//!
//! - `spot_swap` pins its input, both ways: an exact-out query is
//!   `unsupported`, its leg declined (`exact_out_shape`).
//! - It pays only the wallet that signs, both ways: a leg for another
//!   recipient is declined (`recipient`).
//! - The legacy token program alone, on both sides.
//! - The conditional markets of a proposal trade tokens of that proposal
//!   and are not routed; what they add to a swap on the spot market is
//!   priced.
//!
//! # Pricing
//!
//! - A constant product of the reserves in the DAO's account, priced to the
//!   atom: a quote reads no other account. The fee is half a percent of the
//!   input.
//! - While a proposal is decided the program itself trades a swap's output
//!   between the spot market and the proposal's, and gives the trader what
//!   that gains ([`price::Markets::swap`]). A quote makes the same tries,
//!   a hundred at most, and has the gain in it.
//!
//! # Guarantees
//!
//! - The program holds the whole output, the gain in it, to the request's
//!   minimum, zero included.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate of a swap of no
//!   size, after the fee, on both sides in both modes: while a proposal is
//!   decided, the better of the spot market's and the lesser of the two
//!   conditional ones'. No swap is paid more than it.
//! - A leg's compute units grow with the tries of the swap it carries, and
//!   leave room for more of them: other swaps move the markets before it
//!   lands.
//!
//! # Limits
//!
//! - A pool is found by a scan for either of its mints, not derived: its
//!   address is of its DAO's creator and a number.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
pub mod decode;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::{MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch, Words,
};

pub use pool::{
    MetaDaoPool, BUMP_UNITS, COMPUTE_UNITS, LOGGED_TRY_UNITS, PROPOSAL_COMPUTE_UNITS, TRY_UNITS,
};

use accounts::Dao;
use program::{account, instruction, PROGRAM};

/// The module.
pub struct MetaDao;

/// The module's one value: what a registry is handed.
pub static MODULE: MetaDao = MetaDao;

static INFO: Info = Info {
    id: VenueId(185),
    name: "MetaDAO",
    label: "MetaDAO",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(1_522_845),
    also_loads: &[],
    // Its reserves are in the DAO's own account.
    kind: Kind::Curve,
    // The program pins no output: nothing to invert.
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::BOTH,
    watch: &[Watch {
        owner: PROGRAM,
        role: Role::Pool,
        prefix: &account::DAO,
        len: Some(Dao::LEN),
    }],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "3784a4566a3b53f37cef18857d98820ee373c0f237b8888c1caf27cd25d06a1d",
        459_399_315,
    )],
    words: Words::OF_ITS_KIND,
};

/// The one swap, its input pinned and a real minimum after it, zero
/// included, at the same place both ways.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 8,
    disc: instruction::SPOT_SWAP,
    data_len: trade::DATA_LEN as u16,
    mode_off: MODE_NONE,
    mode_val: 0,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::MIN_OUT_AT,
}];

/// A DAO's account as `open` reads its bytes, with no other account.
fn dao(role: Role, data: &[u8]) -> Option<Dao> {
    Dao::decode(data).filter(|dao| role == Role::Pool && dao.base_mint != dao.quote_mint)
}

impl Venue for MetaDao {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The spot market's swap. A swap on a proposal's own market trades
    /// tokens of that proposal and is not one of the pool's pair.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SPOT_SWAP]
    }

    /// The account names both mints and both vaults.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let dao = dao(role, data)?;
        Some(Named {
            mints: [dao.base_mint, dao.quote_mint],
            vaults: [Some(dao.base_vault), Some(dao.quote_vault)],
        })
    }

    /// The program stops no pool: a DAO's always swaps, as far as its
    /// account says.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        dao(role, data).map(|_| true)
    }

    /// No pool is derived from a mint: a mint is found as a pool's base or
    /// its quote, at one place with no proposal decided and at another with
    /// one.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        Dao::BASE_MINT_AT
            .into_iter()
            .flat_map(|base| [base, base + 32])
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(Dao::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .collect()
    }

    /// A hundred DAOs' pools, most trading seldom: listed at the router's
    /// start, not at their next trade.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        MetaDaoPool::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    /// The row is the venue's on chain (`docs/deploy.md`); a maintainer
    /// writes it after the merge.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // The vaults hold a proposal's reserves beside the spot
            // market's: their balances are not the pool's price.
            max_impact_bps: 0,
            caps: 0,
            rules: &RULES,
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
