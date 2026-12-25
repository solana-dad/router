//! MemeFun as a protocol module: one launch curve per coin, at an address
//! derived from the coin ([`program::curve`], [`dad_venue::Venue::derive`]),
//! paid in wrapped SOL. The coin is a Token-2022 mint the program made.
//!
//! Modules: [`program`] (address, seed, discriminators), [`accounts`] (the
//! curve), [`price`] (what a trade pays), [`trade`] (the instruction).
//! [`MemefunPool`] is an opened curve that quotes and builds. [`decode`]
//! reads the program's calls back from a transaction.
//!
//! # What the program supports
//!
//! - One `swap`, either way, whose input is pinned: an exact-out quote is
//!   `unsupported`, an exact-out leg is declined (`exact_out_shape`), and a
//!   caller searches for the input instead.
//! - The instruction names both token accounts, whoever owns the second:
//!   a leg can pay another wallet, both ways.
//! - A curve never graduates: it trades for the life of its coin, and no
//!   successor is derived.
//!
//! # Pricing
//!
//! - A quote reads the curve's account and nothing else: the price's
//!   settings and the fees are copied into it when the coin is created, and
//!   no switch of the program stops a trade.
//! - Priced to the atom, both ways, on the two shapes curves were opened
//!   with ([`price`]). The fees are the curve's own, one of two sets by the
//!   lamports it has raised, taken off a buy's lamports and a sale's; a
//!   quote states the three together, in SOL.
//!
//! # Guarantees
//!
//! - A leg's limit is the request's own, zero included.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate of an exact-in trade
//!   of no size, after the fees. The program floors the virtual lamports and
//!   the coins and lamports left: a buy can be paid one coin and what a
//!   virtual lamport buys more than the rate, a sale one lamport and those a
//!   virtual lamport stands for. On the linear shape a trade that crosses the
//!   point where the drain stops is paid a better rate beyond it. The pool
//!   declares these bounds ([`dad_venue::Pool::small_trade_bound`]).
//! - Compute: a sale on the tapered shape burns half as much again as any
//!   other trade, the program finding the lamports left by halves; the leg
//!   says so ([`TAPERED_SELL_COMPUTE_UNITS`]).
//!
//! # Limits
//!
//! - A curve of another shape than the two, or whose drain is nothing or past
//!   two thirds ([`price::DRAIN_CAP_BPS`]), is not opened. None of mainnet's
//!   2,445 curves is one.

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

pub use pool::{MemefunPool, BUY_COMPUTE_UNITS, SELL_COMPUTE_UNITS, TAPERED_SELL_COMPUTE_UNITS};

use accounts::CurveState;
use program::{account, instruction, PROGRAM};

/// The module.
pub struct Memefun;

/// The module's one value: what a registry is handed.
pub static MODULE: Memefun = Memefun;

static INFO: Info = Info {
    id: VenueId(182),
    name: "MemeFun",
    label: "MemeFun",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(1_000_045),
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
        prefix: &account::BONDING_CURVE,
        len: Some(CurveState::LEN),
    }],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "ea09ced8c82b30646ad6205d50341b8276d334b4e9403d9ec26021b27d0c2bd6",
        453_295_836,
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

impl Venue for Memefun {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's swaps: the one a leg builds, and the two that pay the
    /// signer's own accounts.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP, &instruction::BUY, &instruction::SELL]
    }

    /// A curve names its coin and not SOL: the account does not carry both
    /// mints of its pair, and a curve is put between them when it is opened.
    fn names(&self, _role: Role, _data: &[u8]) -> Option<Named> {
        None
    }

    /// A curve trades for the life of its coin. `None` for bytes that are
    /// no curve.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        CurveState::decode(data)
            .filter(|_| role == Role::Pool)
            .map(|_| true)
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
        let pool = MemefunPool::at(at.pool, accounts)?;
        if at.mint.is_some_and(|mint| mint != pool.state().mint) {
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
