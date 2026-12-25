//! Meteora's dynamic bonding curve as a protocol module: launch curves priced
//! on what their own account tracks, along the segments of their config,
//! until they reach the quote amount they migrate at.
//!
//! A curve is two accounts. Its own holds what moves (price, amounts tracked
//! of the coin and the quote, fees held, the fee schedule's start point and
//! the dynamic-fee tracker). Its config, written once and shared by many
//! curves, holds the rest: the quote mint, the fee and how it moves, up to
//! twenty segments of price and liquidity, and the migration threshold. A
//! quote reads no vault, except that the buy completing the curve is held to
//! the curve's coin vault, as the program does.
//!
//! Modules: [`program`] (address, fixed accounts, seeds, discriminators,
//! derived addresses), [`accounts`] (curve and config), [`price`] (the fee at
//! the clock and what a swap pays), [`trade`] (the instructions), [`frame`]
//! (the curve in a feed's pool frames, and a curve opened from them). [`DbcPool`]
//! is an opened curve that quotes and builds; it also exposes the fee
//! ([`DbcPool::fee_numerator`]), the curve after a swap ([`DbcPool::after`]),
//! partial fills and the successor pool.
//!
//! # What the program supports
//!
//! - Exact output on either side (`swap2`, mode 2), and a partial fill
//!   (`swap2`, mode 1) that takes what the curve can and leaves the rest with the trader. The
//!   contract has no word for partial fills; the module offers them on its own
//!   type ([`DbcPool::partial_fill`], [`DbcPool::partial_fill_leg`]).
//! - It pays into the token account the instruction names, so a leg can pay
//!   another wallet.
//! - Either token program; SOL is traded wrapped.
//! - A curve's address comes from its config and both mints
//!   ([`program::pool`]), so nothing derives from a coin alone: curves are
//!   found by their accounts, which name the coin and config.
//!
//! # Migration
//!
//! A curve that has taken its migration threshold is complete: no quote, no
//! leg, and the program refuses its swaps. The pool it migrates into is at an
//! address the module derives ([`DbcPool::successor`]) from the config's
//! migration target (Meteora DAMM v2, or Meteora DAMM v1 for older configs),
//! its fee option, and the two mints. For curves quoted in wrapped SOL or
//! USDC, the DAMM v1 module derives that pool from the coin alone, and the
//! DAMM v2 module lists it as the coin's successor.
//!
//! A buy stops at the migration price: an exact-in buy that would have input
//! left over is refused whole by the program, so the largest priced buy is the
//! one that lands exactly there. A sale stops at the start price the same way.
//!
//! # Pricing
//!
//! - One fee numerator over 10⁹, capped at 99%: the base fee at the clock
//!   (flat, or stepping down by slots or seconds by a fixed amount or share,
//!   or, on older rate-limiter configs, growing with the size of a buy inside
//!   the window), plus a dynamic fee from the curve's accumulator. It is
//!   taken in the quote token or in what the swap pays out, as the config
//!   says, and the quote states it whole ([`price::Shares`] splits it).
//! - A Token-2022 transfer fee is priced: the curve prices what arrives, the
//!   trader receives what is left.
//! - A leg declares the most compute measured for its shape (side, pinned
//!   amount, segments crossed, mints, fee kind, completion, and the token
//!   accounts at their costliest state).
//!
//! # Guarantees
//!
//! - A leg's limits are the request's own ([`dad_venue::LegReq::min_out`],
//!   [`dad_venue::LegReq::max_in`]); a swap too small to pay an atom has no
//!   quote.
//! - A swap creates and extends nothing: a leg declares no rent.
//!
//! # Limits
//!
//! - Refused where the program would trade: a swap that pays nothing, a clock
//!   before 1970, and any swap whose accounts the module does not hold.
//! - Not opened: a curve whose coin has a transfer hook (it has its own
//!   account type and instruction). A paused mint is `inactive`; a mint that
//!   does not transfer is not priced.
//! - Inside the rate-limiter window the program inspects the whole
//!   transaction: it refuses a buy after another instruction naming the curve,
//!   or one called through another program. The leg cannot prevent that.
//! - The leg's compute cannot account for an amount rewritten inside a route
//!   that crosses more segments (3,650 units each) or completes the curve
//!   (3,270 more), a curve that moved since the build, or the instructions
//!   the program reads in the rate-limiter window.
//! - A config's lowest first-swap fee applies only in the transaction that
//!   creates the curve, so a curve opened from chain is never charged it.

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

use dad_venue::row::{CAP_EXACT_OUT_PINNED, MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use pool::{DbcPool, Filled};

use accounts::{MigrationProgress, PoolConfig, VirtualPool};
use program::{account, instruction, PROGRAM};

/// The module.
pub struct MeteoraDbc;

/// The module's one value: what a registry is handed.
pub static MODULE: MeteoraDbc = MeteoraDbc;

static INFO: Info = Info {
    id: VenueId(9),
    name: "MeteoraDbc",
    label: "Meteora DBC",
    aliases: &[
        "DBC",
        "Dynamic Bonding Curve",
        "Meteora Dynamic Bonding Curve",
    ],
    program: PROGRAM,
    image: Image::Upgradeable(2_326_622),
    also_loads: &[],
    kind: Kind::Curve,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: true,
    },
    signer_bound_output: SignerBound::NEITHER,
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &account::VIRTUAL_POOL,
            len: Some(VirtualPool::LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Config,
            prefix: &account::POOL_CONFIG,
            len: Some(PoolConfig::LEN),
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "c9f45da65b0c87ca76c1ed5ad0d1ef2ead7c3392e8e41f194d50296820a22bb9",
        457_502_600,
    )],
    // What a list of venues says of it: the spellings it lists; how a pinned
    // output is priced comes from its inverse.
    words: dad_venue::Words {
        depth: None,
        split: None,
        exact_out: None,
        // The spellings it has always listed.
        aliases: Some(&[
            "MeteoraDBC",
            "dbc",
            "meteora-dynamic-bonding-curve",
            "MeteoraDynamicBondingCurve",
        ]),
    },
};

/// The two instructions whose second amount is a real minimum: `swap`,
/// which pins its input only, and `swap2` in the mode that does. With the
/// output pinned the same bytes are the ceiling of the input: no rule.
static RULES: [FloorRule; 2] = [
    FloorRule {
        disc_len: 8,
        disc: instruction::SWAP,
        data_len: trade::SWAP_DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::SECOND_AMOUNT_AT,
    },
    FloorRule {
        disc_len: 8,
        disc: instruction::SWAP2,
        data_len: trade::DATA_LEN as u16,
        mode_off: trade::MODE_AT,
        mode_val: trade::MODE_EXACT_IN,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::SECOND_AMOUNT_AT,
    },
];

impl Venue for MeteoraDbc {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's swaps: `swap`, `swap2`, and `swap2` of a coin with a transfer hook.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[
            &instruction::SWAP,
            &instruction::SWAP2,
            &instruction::SWAP2_WITH_TRANSFER_HOOK,
        ]
    }

    /// No pair from a curve's bytes: its account names its base mint, and
    /// its quote mint is its config's. A curve is put between its mints
    /// once it is opened, which reads the config.
    fn names(&self, _role: Role, _data: &[u8]) -> Option<Named> {
        None
    }

    /// A curve trades until it completes: the swap that takes it to its
    /// config's threshold moves its migration on, in the same instruction,
    /// and no swap runs on it after.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        let curve = VirtualPool::decode(data).filter(|_| role == Role::Pool)?;
        MigrationProgress::of(curve.migration_progress)
            .map(|progress| progress == MigrationProgress::PreBondingCurve)
    }

    /// No curve is derived from a mint alone (its address is its
    /// config's too): a coin is found as a curve's base.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        vec![Scan {
            program: PROGRAM,
            len: Some(VirtualPool::LEN as u32),
            at: (VirtualPool::BASE_MINT_AT as u16, mint.to_bytes()),
        }]
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        DbcPool::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // The chain's row for this venue. The bound is measured on the
            // curve's two vaults, which are not what a curve prices on:
            // they hold the fees nobody has collected too, and a curve is
            // not priced on their ratio. What it bounds here is the
            // vaults' move, not the curve's price.
            max_impact_bps: 500,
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
