//! Virtuals as a protocol module: one launch curve per coin, at an address
//! derived from the coin ([`program::curve`], [`dad_venue::Venue::derive`]),
//! paid in VIRTUAL.
//!
//! Modules: [`program`] (addresses, seeds, discriminators), [`accounts`]
//! (the curve), [`price`] (what a trade pays), [`trade`] (the two
//! instructions). [`VirtualsPool`] is an opened curve that quotes and
//! builds. [`decode`] reads the program's calls back from a transaction.
//!
//! # What the program supports
//!
//! - `buy` pins its output and `sell` its input. An exact-out buy is quoted
//!   and built; an exact-in one is `unsupported`, and its leg declined: the
//!   program has no instruction that takes a given amount of VIRTUAL. An
//!   exact-out sale is `unsupported`, its leg declined (`exact_out_shape`).
//! - It pays only the wallet that signs, both ways: a leg for another
//!   recipient is declined (`recipient`).
//! - The buy that leaves a curve with its last eighth of the coins graduates
//!   it: it is filled whole, and the curve trades no more. The program's
//!   operator moves it into a Meteora DAMM v1 pool, whose module finds it.
//!
//! # Pricing
//!
//! - A curve is a constant product of what its two vaults hold, the
//!   virtual VIRTUAL its account states added to one side.
//! - Priced to the atom, both ways, on the vaults' balances: a quote reads
//!   the two vaults. The fee is one per cent of a trade's VIRTUAL, which a
//!   buy pays beside its cost and a sale out of what it is paid.
//!
//! # Guarantees
//!
//! - A buy's ceiling is the request's own. The program holds a sale's
//!   minimum to its amount before the fee: a leg writes the least such
//!   amount that pays the trader the request's minimum
//!   ([`price::gross_of`]), zero included.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate of a trade of no
//!   size, after the fee, on both sides in both modes. The program rounds a
//!   sale up and each fee down: a trade can be an atom of VIRTUAL better
//!   than the rate. The pool declares it
//!   ([`dad_venue::Pool::small_trade_bound`]).
//!
//! # Limits
//!
//! - No route buys on a curve after another step or with a split's share:
//!   a buy's input is what its output costs.
//! - A curve whose launch was not finished, and one that graduated, is
//!   `inactive`.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
pub mod decode;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::{CAP_EXACT_OUT_PINNED, MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, SignerBound, Venue, VenueId, Watch, Words,
};

pub use pool::{
    VirtualsPool, BUMP_UNITS, BUY_COMPUTE_UNITS, GRADUATING_BUY_COMPUTE_UNITS, SELL_COMPUTE_UNITS,
};

use accounts::CurveState;
use program::{account, instruction, PROGRAM};

/// The module.
pub struct Virtuals;

/// The module's one value: what a registry is handed.
pub static MODULE: Virtuals = Virtuals;

static INFO: Info = Info {
    id: VenueId(184),
    name: "Virtuals",
    label: "Virtuals",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(574_021),
    also_loads: &[],
    // Its reserves are its vaults' balances, a virtual amount beside one.
    kind: Kind::Vaults,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: false,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::BOTH,
    watch: &[Watch {
        owner: PROGRAM,
        role: Role::Pool,
        prefix: &account::VIRTUALS_POOL,
        len: Some(CurveState::LEN),
    }],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "4fb0c085f7a1afb74e2445c70c46c6744b51acc7879d0e86a61c9460342b3a25",
        319_985_732,
    )],
    words: Words::OF_ITS_KIND,
};

/// The sale, its input pinned and a real minimum after it, zero included.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 8,
    disc: instruction::SELL,
    data_len: trade::DATA_LEN as u16,
    mode_off: MODE_NONE,
    mode_val: 0,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::MIN_OUT_AT,
}];

impl Venue for Virtuals {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::BUY, &instruction::SELL]
    }

    /// A curve names its coin and not VIRTUAL: the account does not carry both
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
        let pool = VirtualsPool::at(at.pool, accounts)?;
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
            // A curve prices on virtual VIRTUAL its vault does not hold: the
            // bound of a pair of vaults would read another price.
            max_impact_bps: 0,
            caps: CAP_EXACT_OUT_PINNED,
            rules: &RULES,
        }
    }
}
