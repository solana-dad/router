//! Moonit as a protocol module: one launch curve per coin, at an address
//! derived from the coin ([`program::curve`], [`dad_venue::Venue::derive`]),
//! paid in native SOL. A buy takes the trader's lamports and a sale pays them;
//! the coin is a token-program mint.
//!
//! Modules: [`program`] (address, config, seeds, discriminators),
//! [`accounts`] (curve and config), [`price`] (what a trade pays), [`trade`]
//! (the instructions), [`frame`] (the curve in a feed's pool frames, and a
//! curve opened from them). [`MoonitPool`] is an opened curve that quotes and
//! builds.
//!
//! # What the program supports
//!
//! - Exact output on either side (`buy` and `sell` with `fixed_side` 1).
//! - It pays only the signer: a sale's SOL to its lamports, a buy's tokens to
//!   its own associated token account. A leg for another wallet is declined
//!   (`recipient`).
//! - No successor is derived: migration closes the curve and the migration
//!   authority opens the coin's pool separately, on the venue the curve names
//!   ([`accounts::MigrationTarget`]). That venue's module finds the pool.
//!
//! # Pricing
//!
//! - A quote reads the curve's account and the program's one config (for the
//!   fee), nothing else. The position is the account's `curve_amount`, not the
//!   token account's balance (tokens sent outside a trade don't move the
//!   price).
//! - Priced to the atom: constant-product and flat curves in every direction
//!   and mode, and a line's sale with its tokens pinned.
//! - The fee is the config's (100 basis points on the recorded config),
//!   rounded down, taken off a buy's input or a sale's output, and added on
//!   top when the output is pinned. A quote states it whole, in SOL.
//! - A leg's compute is the most measured on the recorded curves, by shape,
//!   side and pinned amount ([`MoonitPool::compute_units`]).
//!
//! # Guarantees
//!
//! - A leg's limit is the request's own, zero included. The program widens a
//!   limit by the `slippage_bps` in its data; the leg writes zero there, so the
//!   limit carried is the one enforced.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate of an exact-in trade
//!   of no size, after the fee. Because the fee rounds down, a buy can be paid
//!   less than one lamport's worth over it, and a constant-product sale one
//!   lamport over at most; a pinned-output trade pays its fee as `1 + f`, so
//!   it takes less than the answer by about `f²`. A line's fixed-SOL buy
//!   also rounds the discriminant and square root before measuring tokens.
//!   The pool declares these bounds ([`dad_venue::Pool::small_trade_bound`]).
//!
//! # Limits
//!
//! - Not opened (`unsupported`): curves whose supply is not one billion tokens
//!   or whose decimals are not nine. The program prices per whole token, which
//!   equals the per-atom price only at nine decimals; every recorded curve is
//!   a billion tokens of nine decimals.
//! - Not priced (`unsupported`): a line's buy with its tokens pinned and
//!   its sale with SOL pinned.
//!   Their legs are still built. A fixed-SOL buy uses the program's
//!   28-place decimal inverse rather than the exact integral.
//! - Complete: at its market-cap threshold the program refuses every trade
//!   (`inactive` here). On a line the module calls it complete slightly early
//!   ([`price::LINE_THRESHOLD_MARGIN`]).
//! - A buy that would push the position past the shape's share of supply has
//!   no quote. A migrated curve is not on chain (`absent`).
//! - Anti-snipe curves take buys only with a backend-signed instruction: their
//!   buys are not priced and have no leg; their sales price as a flat curve.
#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
pub mod decode;
pub mod frame;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::{CAP_EXACT_OUT_PINNED, MAX_SLACK_BPS_CAP};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, SignerBound, Venue, VenueId, Watch,
};

pub use pool::MoonitPool;

use accounts::CurveAccount;
use program::{account, instruction, PROGRAM};

/// The module.
pub struct Moonit;

/// The module's one value: what a registry is handed.
pub static MODULE: Moonit = Moonit;

static INFO: Info = Info {
    id: VenueId(12),
    name: "Moonit",
    label: "Moonit",
    aliases: &["Moonshot"],
    program: PROGRAM,
    image: Image::Upgradeable(1_000_045),
    also_loads: &[],
    kind: Kind::Curve,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: true,
    },
    signer_bound_output: SignerBound::BOTH,
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &account::CURVE_ACCOUNT,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Config,
            prefix: &account::CONFIG_ACCOUNT,
            len: None,
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "0f0fda99f247fbea0dab5be3440ab06e7be768ccf07db24e83273ec248f18dcc",
        350_198_871,
    )],
    // What a list of venues says of it: how a pinned output is priced comes
    // from its inverse.
    words: dad_venue::Words {
        depth: None,
        split: None,
        exact_out: None,
        aliases: None,
    },
};

/// The two trades whose second amount is a real minimum: each with its
/// input pinned, and no slippage for the program to lower it by. With the
/// output pinned the same bytes are the most the trade takes: no rule.
static RULES: [FloorRule; 2] = [
    FloorRule {
        disc_len: 8,
        disc: instruction::BUY,
        data_len: trade::DATA_LEN as u16,
        mode_off: trade::FIXED_SIDE_AT as u8,
        mode_val: trade::PINS_INPUT,
        zero_off: trade::SLIPPAGE_AT as u8,
        zero_len: 8,
        min_off: trade::TOKEN_AMOUNT_AT,
    },
    FloorRule {
        disc_len: 8,
        disc: instruction::SELL,
        data_len: trade::DATA_LEN as u16,
        mode_off: trade::FIXED_SIDE_AT as u8,
        mode_val: trade::PINS_INPUT,
        zero_off: trade::SLIPPAGE_AT as u8,
        zero_len: 8,
        min_off: trade::COLLATERAL_AMOUNT_AT,
    },
];

impl Venue for Moonit {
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

    /// A curve trades until its market cap reaches its threshold, which
    /// its own account holds with its position: the module's reading of
    /// it, a line's margin included ([`price::Curve::trades`]). `None` for
    /// bytes that are no curve, and for a curve the module does not price,
    /// which it does not open.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        let account = CurveAccount::decode(data).filter(|_| role == Role::Pool)?;
        price::Curve::of(&account).ok().map(|curve| curve.trades())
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
        let pool = MoonitPool::at(at.pool, accounts)?;
        if at.mint.is_some_and(|mint| mint != pool.state().mint) {
            return Err(Refusal::Degenerate("the curve is another coin's"));
        }
        Ok(Arc::new(pool))
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // A curve has no pair of pool vaults for the bound to read.
            max_impact_bps: 0,
            caps: CAP_EXACT_OUT_PINNED,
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
