//! send.fun Launchpad as a protocol module: launch curves, one per coin
//! ([`program::curve`], [`dad_venue::Venue::derive`]), each a constant
//! product of virtual reserves, a Token-2022 coin against wrapped SOL. A
//! curve sells its coins until none are left; the coin then moves to
//! send.fun's AMM, where its pool is opened by that module.
//!
//! Modules: [`program`] (addresses, seeds, discriminators), [`accounts`]
//! (the curve), [`price`] (what a trade pays), [`trade`] (the instructions).
//! [`SendFunCurve`] is an opened curve that quotes and builds. [`decode`]
//! reads the program's trades back from a transaction.
//!
//! # What the program supports
//!
//! - `buy_exact_in` and `sell_exact_in`, the input pinned; the module builds
//!   no exact-out trade: an exact-out quote is `unsupported`, an exact-out
//!   leg is declined (`exact_out_shape`), and a caller searches for the
//!   input instead.
//! - The program pays the token accounts of the wallet that signs: a leg for
//!   another recipient is declined (`recipient`).
//! - A trade names a partner, and pays the program's fee at the rate of that
//!   partner's config. A leg names none, and pays that of the default config
//!   of the curve's platform.
//!
//! # Pricing
//!
//! - A quote reads the curve's account (the virtual reserves, the coins
//!   left, the SOL raised, the creator's fee) and its platform's default
//!   partner config, which holds the program's rate and which send.fun can
//!   change ([`accounts::PartnerConfig`]).
//! - Priced to the atom, both ways. The two fees are taken off a buy's
//!   lamports and a sale's, rounded up together; a quote states them
//!   together, in SOL.
//!
//! # Guarantees
//!
//! - A leg's limit is the request's own, zero included.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate of a trade of no
//!   size, after the fees. The fees round up and the product down: no trade
//!   is paid more.
//!
//! # Limits
//!
//! - A buy of more coins than the curve has left has no quote (`no_depth`).
//! - A curve quoted in another token than wrapped SOL, one whose creator's
//!   fee is taken in another mode, and one whose coin can be stopped or
//!   taxed on transfer are `unsupported`. A curve that sold its coins, or
//!   is paused or moved, is `inactive`.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
pub mod decode;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::row::{MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, SignerBound, Venue, VenueId, Watch,
};

pub use pool::{SendFunCurve, BUY_COMPUTE_UNITS, SELL_COMPUTE_UNITS};

use accounts::CurveState;
use program::{account, instruction, PARTNER_PROGRAM, PROGRAM};

/// The module.
pub struct SendFunLaunchpad;

/// The module's one value: what a registry is handed.
pub static MODULE: SendFunLaunchpad = SendFunLaunchpad;

static INFO: Info = Info {
    id: VenueId(187),
    name: "SendFunLaunchpad",
    label: "send.fun Launchpad",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(815_549),
    also_loads: &[],
    kind: Kind::Curve,
    // The module pins no output: nothing to invert.
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    signer_bound_output: SignerBound::BOTH,
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &account::BONDING_CURVE,
            len: Some(CurveState::LEN),
        },
        Watch {
            owner: PARTNER_PROGRAM,
            role: Role::Other,
            prefix: &account::PARTNER_CONFIG,
            len: None,
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "beb2931ab1636b5c37b165b7efa49c8e729d80338c45fd93e4be2a16571be134",
        477_172_806,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// The two trades, each its input pinned and a real minimum after it, zero
/// included, at the same place.
static RULES: [FloorRule; 2] = [
    FloorRule {
        disc_len: 8,
        disc: instruction::BUY_EXACT_IN,
        data_len: trade::DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::MIN_OUT_AT,
    },
    FloorRule {
        disc_len: 8,
        disc: instruction::SELL_EXACT_IN,
        data_len: trade::DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::MIN_OUT_AT,
    },
];

/// A curve's account as `open` reads its bytes, with no other account.
fn curve(role: Role, data: &[u8]) -> Option<CurveState> {
    CurveState::decode(data).filter(|_| role == Role::Pool)
}

impl Venue for SendFunLaunchpad {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::BUY_EXACT_IN, &instruction::SELL_EXACT_IN]
    }

    /// The account names both mints and both vaults.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = curve(role, data)?;
        Some(Named {
            mints: [state.base_mint, state.quote_mint],
            vaults: [Some(state.base_vault), Some(state.quote_vault)],
        })
    }

    /// A curve trades while it has coins left and is neither paused nor
    /// moved. `None` for bytes that are no curve.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        curve(role, data).map(|state| state.trades())
    }

    /// The curve of `mint` against wrapped SOL: every curve is at its pair's
    /// address, so the module has no scan.
    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        program::curve(mint, &WRAPPED_SOL_MINT)
            .map(|curve| Candidate::of_mint(curve, *mint))
            .into_iter()
            .collect()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let curve = SendFunCurve::at(at.pool, accounts)?;
        if at
            .mint
            .is_some_and(|mint| mint != curve.state().base_mint && mint != curve.state().quote_mint)
        {
            return Err(Refusal::Degenerate("the curve is another pair's"));
        }
        Ok(Arc::new(curve))
    }

    /// The row is the venue's on chain (`docs/deploy.md`); a maintainer
    /// writes it after the merge.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // The vaults hold the fees the curve owes beside its reserves,
            // and its reserves are virtual: their balances are not its
            // price.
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
