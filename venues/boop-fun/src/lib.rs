//! Boop.fun as a protocol module: one launch curve per coin, at an address
//! derived from the coin ([`program::curve`], [`dad_venue::Venue::derive`]),
//! paid in native SOL. A buy takes the trader's lamports and a sale pays a
//! wallet's; the coin is a token-program mint.
//!
//! Modules: [`program`] (address, config, seeds, discriminators),
//! [`accounts`] (curve and config), [`price`] (what a trade pays), [`trade`]
//! (the instructions). [`BoopPool`] is an opened curve that quotes and
//! builds. [`decode`] reads the program's calls back from a transaction.
//!
//! # What the program supports
//!
//! - No exact-out instruction on either side: an exact-out quote is
//!   `unsupported`, an exact-out leg is declined (`exact_out_shape`), and a
//!   caller searches for the input instead.
//! - A buy pays the token account the instruction names, so its leg can pay
//!   another wallet. A sale pays lamports to the wallet the instruction
//!   names, which the program does not hold to the signer; a native output
//!   is the signer's own lamports in every leg, so a sale's leg for another
//!   wallet is declined (`recipient`).
//! - A sale pays out of the curve's SOL vault, an account of the System
//!   program, which the `swap` program holds never to go down: a sale is
//!   sent alone, as the program's own instruction, and joins no route of
//!   several steps (`Pool::debits_a_system_account`). A buy goes through
//!   the `swap` program like any step.
//! - No successor is derived: at its target the curve graduates and the
//!   program's operators open the coin's pool on another venue, whose module
//!   finds it.
//!
//! # Pricing
//!
//! - A quote reads the curve's account and the program's config (for its
//!   pause), nothing else. The price lives in the curve's lamports: the two
//!   formulas the program has written (its `damping_term` 30 and 31) differ
//!   in the tokens a trade is priced from ([`price`]).
//! - Priced to the atom, both ways. The fee is the curve's own (100 or 200
//!   basis points on mainnet), rounded down, taken off a buy's lamports and a
//!   sale's; a quote states it in SOL.
//!
//! # Guarantees
//!
//! - A leg's limit is the request's own, zero included. The program holds a
//!   buy that fills its curve to its minimum scaled down by the share of
//!   the lamports it took; such a leg writes the request's minimum scaled
//!   up by the same share, rounded up, which the program's floor brings
//!   back to it.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate of an exact-in trade
//!   of no size, after the fee. The program floors the tokens a curve holds
//!   before and after a buy and the lamports after a sale, and the fee: a buy
//!   can be paid one token more than the rate and what the fee's floor
//!   leaves of a lamport, a sale two lamports. The pool declares these bounds
//!   ([`dad_venue::Pool::small_trade_bound`]).
//!
//! - Rent: a coin's first buy makes the curve's fee vault and charges its
//!   buyer the rent, which the leg states ([`dad_venue::Leg::payer_rent`])
//!   where the vault is not there; where another wallet pays, it sends the
//!   rent ahead. No other trade takes rent.
//! - Compute: each leg counts what the program burns to derive the coin's
//!   four addresses, and in a sale the seller's token account, from their
//!   bumps ([`COMPUTE_UNITS_A_TRY`]).
//!
//! # Limits
//!
//! - A buy past the lamports left to the curve's target is taken only in
//!   part: the program takes what fills the curve and its fee, and the rest
//!   stays with the trader. Its quote is refused (`no_depth`), a quote
//!   having no field for an input taken in part; [`BoopPool::traded`]
//!   prices it, with what it takes. Its leg names no place for its input
//!   (`amount_in_at`): alone, it goes as its own instruction; in a route of
//!   several steps or a split, it is declined.
//! - A graduated curve (every status after `Trading`), and every curve while
//!   the config is paused, is `inactive`. A formula the program has not
//!   written (a `damping_term` other than 30 or 31) is not opened.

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

pub use pool::{
    BoopPool, BUY_COMPUTE_UNITS, COMPUTE_UNITS_A_TRY, FEE_VAULT_COMPUTE_UNITS,
    FEE_VAULT_PAID_AHEAD_COMPUTE_UNITS, SELL_COMPUTE_UNITS,
};

use accounts::{CurveState, Status};
use program::{account, instruction, PROGRAM};

/// The module.
pub struct BoopFun;

/// The module's one value: what a registry is handed.
pub static MODULE: BoopFun = BoopFun;

static INFO: Info = Info {
    id: VenueId(181),
    name: "BoopFun",
    label: "Boop.fun",
    aliases: &["Boop"],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(1_322_829),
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
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &account::BONDING_CURVE,
            len: Some(CurveState::LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Config,
            prefix: &account::CONFIG,
            len: None,
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "3eb1d8e8470d1411c531a2c1d257db8a0cab34d9b97632fad5666ca6f19ce403",
        362_618_777,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// The two trades, each with its input pinned and a real minimum after it,
/// zero included.
static RULES: [FloorRule; 2] = [
    FloorRule {
        disc_len: 8,
        disc: instruction::BUY,
        data_len: trade::DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::MIN_OUT_AT,
    },
    FloorRule {
        disc_len: 8,
        disc: instruction::SELL,
        data_len: trade::DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::MIN_OUT_AT,
    },
];

impl Venue for BoopFun {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's swaps: a buy and a sale.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::BUY, &instruction::SELL]
    }

    /// A curve names its coin and not SOL, which the program holds as
    /// lamports: the account does not carry both mints of its pair, and a
    /// curve is put between them when it is opened.
    fn names(&self, _role: Role, _data: &[u8]) -> Option<Named> {
        None
    }

    /// A curve trades until its graduation target, after which its status
    /// moves on. `None` for bytes that are no curve, and for a status the
    /// program does not write.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        let state = CurveState::decode(data).filter(|_| role == Role::Pool)?;
        Status::of(state.status).map(|status| status == Status::Trading)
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
        let pool = BoopPool::at(at.pool, accounts)?;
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
            // A curve has no pair of pool vaults for the bound to read.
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
