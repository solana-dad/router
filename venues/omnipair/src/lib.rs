//! Omnipair as a protocol module: constant-product pairs that lend their
//! reserves (`omnixgS8fnqHfCcTGKWj6JtKjzpJZ1Y5y9pyFkQDkYE`).
//!
//! Modules: [`program`] (addresses, discriminators, a pair's vaults),
//! [`accounts`] (the pair, its rate model, the program's shares, decoded
//! without panicking), [`price`] (the interest to a slot and what a swap
//! pays, rounded as the program rounds), [`trade`] (the instruction),
//! [`decode`] (a fill read back from its transaction). [`OmnipairPool`] is
//! an opened pair that quotes and builds.
//!
//! # What the program supports
//!
//! - No exact-out instruction: an exact-out quote is `unsupported`, an
//!   exact-out leg is declined (`exact_out_shape`), and a caller searches
//!   for the input instead.
//! - It pays only token accounts of the wallet that signs: a leg for
//!   another recipient is declined (`recipient`).
//! - Both mints are the token program's; SOL is traded wrapped.
//!
//! # Pricing
//!
//! A pair is priced on its reserves, which count what its borrowers owe.
//! Each swap first adds the interest they owe since the pair's last
//! update, by the slots passed at 400 ms each: a quote depends on the
//! clock's slot, and is the program's at that slot. The fee is taken off
//! the input, rounded up; what is left buys on the product of the
//! reserves.
//!
//! # Guarantees
//!
//! - Spot price ([`dad_venue::Pool::at_spot`]): `R_out · (10⁴ - fee) /
//!   (R_in · 10⁴)` on the reserves at the clock's slot. The fee rounds up
//!   and the output down, so no swap is paid more: the pair declares no
//!   small-trade bound.
//!
//! # Limits
//!
//! - **The output is paid from the pair's cash alone**: what is lent out
//!   is priced and cannot be bought. A swap past the cash is `no_depth`,
//!   and so is one that pays nothing, where the program would take the
//!   input.
//! - `unsupported`: a rate model of no speed, by which the program divides
//!   at the first slot after an update. No pair has one.
//! - `degenerate`: a rate model or shares that do not read, interest past
//!   an amount.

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
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use decode::DECODER;
pub use pool::OmnipairPool;
pub use program::PROGRAM;

use accounts::{PairState, RateModel, Shares};
use program::{account, instruction};

/// The module.
pub struct Omnipair;

/// The module's one value: what a registry is handed.
pub static MODULE: Omnipair = Omnipair;

/// What a swap is declared at: over the most one was measured to burn,
/// on every case of the proof, both ways, with interest to add and
/// without.
const COMPUTE_UNITS: u32 = 100_000;

static INFO: Info = Info {
    id: VenueId(178),
    name: "Omnipair",
    label: "Omnipair",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(1_489_509),
    also_loads: &[],
    kind: Kind::Curve,
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::BOTH,
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &account::PAIR,
            len: Some(PairState::LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Config,
            prefix: &account::RATE_MODEL,
            len: Some(RateModel::LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Config,
            prefix: &account::FUTARCHY_AUTHORITY,
            len: Some(Shares::LEN),
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "a04b47b46a84d59768f58645e1f242267a27a2de99fac11bb94cd5d7cea22298",
        439_721_901,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// The swap's second amount is the least it pays.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 8,
    disc: instruction::SWAP,
    data_len: trade::DATA_LEN as u16,
    mode_off: MODE_NONE,
    mode_val: 0,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::MIN_OUT_AT,
}];

/// A pair's account as `open` reads its bytes: a pair's, of two mints.
fn pair_state(role: Role, data: &[u8]) -> Option<PairState> {
    let state = PairState::decode(data).filter(|_| role == Role::Pool)?;
    (state.token_0.mint != state.token_1.mint).then_some(state)
}

impl Venue for Omnipair {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP]
    }

    /// The account names its mints. Its vaults are addresses of its own
    /// key, which its bytes do not say.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pair_state(role, data)?;
        Some(Named {
            mints: [state.token_0.mint, state.token_1.mint],
            vaults: [None, None],
        })
    }

    /// Nothing stops a pair's swaps: the program's reduce-only mode stops
    /// loans and deposits.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pair_state(role, data).map(|_| true)
    }

    /// A mint is found as a pair's token 0 or its token 1.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PairState::MINT_0_AT, PairState::MINT_1_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(PairState::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// A hundred pairs, most trading seldom: listed at the router's start,
    /// not at their next trade.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        OmnipairPool::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // None: a pair is priced on what it lent out too, which its
            // vaults do not hold.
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
