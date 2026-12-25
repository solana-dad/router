//! Trends as a protocol module: one launch curve per coin, at an address
//! derived from the coin ([`program::curve`], [`dad_venue::Venue::derive`]),
//! paid in wrapped SOL. The coin is a Token-2022 mint the program made.
//!
//! Modules: [`program`] (addresses, seeds, discriminators), [`accounts`]
//! (the curve), [`price`] (what a trade pays), [`trade`] (the instruction).
//! [`TrendsPool`] is an opened curve that quotes and builds. [`decode`]
//! reads the program's calls back from a transaction.
//!
//! # What the program supports
//!
//! - One `swap`, either way, whose input is pinned: an exact-out quote is
//!   `unsupported`, an exact-out leg is declined (`exact_out_shape`), and a
//!   caller searches for the input instead.
//! - The instruction names both token accounts, whoever owns the second:
//!   a leg can pay another wallet, both ways.
//! - At 85 SOL raised a curve is complete and trades no more. The program's
//!   operator moves it into a Raydium CPMM pool, whose module finds it.
//!
//! # Pricing
//!
//! - A quote reads the curve's account and nothing else: the reserves are in
//!   it, and the fees are the program's constants ([`price::FEES`]).
//! - Priced to the atom, both ways. The two fees are taken off a buy's
//!   lamports and a sale's; a quote states them together, in SOL.
//!
//! # Guarantees
//!
//! - A leg's limit is the request's own, zero included.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate of an exact-in trade
//!   of no size, after the fees. The program floors each fee: a buy can be
//!   paid what the floors leave of two lamports more than the rate, a sale a
//!   lamport. The pool declares these bounds
//!   ([`dad_venue::Pool::small_trade_bound`]).
//!
//! # Limits
//!
//! - A buy past the lamports left to the curve's target is taken only in
//!   part, and the rest stays with the trader. Its quote is refused
//!   (`no_depth`), a quote having no field for an input taken in part;
//!   [`TrendsPool::traded`] prices it, with what it takes. Its leg names no
//!   place for its input (`amount_in_at`): alone, it goes as its own
//!   instruction; in a route of several steps or a split, it is declined.
//! - A complete curve, and one that moved to its pool, is `inactive`.
//! - The program pays three tenths of its own fee to a wrapped-SOL account
//!   the trade may name; a leg names none, and its quote states the fee
//!   whole.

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
    ProgramBuild, Refusal, Role, Row, SignerBound, Venue, VenueId, Watch,
};

pub use pool::{TrendsPool, BUY_COMPUTE_UNITS, SELL_COMPUTE_UNITS};

use accounts::CurveState;
use program::{account, instruction, PROGRAM};

/// The module.
pub struct Trends;

/// The module's one value: what a registry is handed.
pub static MODULE: Trends = Trends;

static INFO: Info = Info {
    id: VenueId(183),
    name: "Trends",
    label: "Trends",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(583_269),
    also_loads: &[],
    kind: Kind::Curve,
    // The program pins no output: nothing to invert.
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::NEITHER,
    watch: &[Watch {
        owner: PROGRAM,
        role: Role::Pool,
        prefix: &account::POOL,
        len: Some(CurveState::LEN),
    }],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "467ab615d0d4a10a030a874dedb4e0c194cddc1cf9a0fec77280a06181236cba",
        416_564_720,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// The trade, its input pinned and a real minimum after it, zero included.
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

impl Venue for Trends {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP]
    }

    /// A curve names its coin and not SOL: the account does not carry both
    /// mints of its pair, and a curve is put between them when it is opened.
    fn names(&self, _role: Role, _data: &[u8]) -> Option<Named> {
        None
    }

    /// A curve trades until it raised its target. `None` for bytes that are
    /// no curve.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        CurveState::decode(data)
            .filter(|_| role == Role::Pool)
            .map(|state| state.trades())
    }

    /// The curve of `mint`: every curve is at its coin's address, so the
    /// module has no scan.
    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        program::curve(mint)
            .map(|curve| Candidate::of_mint(curve, *mint))
            .into_iter()
            .collect()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let pool = TrendsPool::at(at.pool, accounts)?;
        if at.mint.is_some_and(|mint| mint != pool.state().base_mint) {
            return Err(Refusal::Degenerate("the curve is another coin's"));
        }
        Ok(Arc::new(pool))
    }

    /// The row is the venue's on chain (`docs/deploy.md`); a maintainer
    /// writes it after the merge.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // A curve prices on virtual lamports its vaults do not hold: the
            // bound has no pair of vaults to read.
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
