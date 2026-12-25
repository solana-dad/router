//! Gavel as a protocol module: the constant-product pools of Ellipsis
//! Labs' Plasma program, priced on the reserves their own account tracks,
//! with the virtual limit order the program puts at the price of each
//! leader window's snapshot.
//!
//! Modules: [`program`] (address, log authority, seeds, the swap's tag),
//! [`accounts`] (the pool account, decoded without panicking), [`price`]
//! (the program's `Amm`: what a swap pays at a slot, and the spot rate),
//! [`trade`] (the instruction). [`GavelPool`] is an opened pool that
//! quotes and builds.
//!
//! # What the program supports
//!
//! - One instruction, `Swap`, either side, either pinned: the input with a
//!   least output, or the output with a most input.
//! - It pays only the wallet that signs: both of the trader's token
//!   accounts are checked to be the signer's. A leg for another wallet is
//!   declined (`recipient`).
//! - Mints and accounts of the token program only; SOL is traded wrapped.
//! - Pools are found by a scan for their mints ([`dad_venue::Venue::scan`]).
//!
//! # Pricing
//!
//! - A quote reads the pool's account and nothing else: the reserves are
//!   the ones it tracks, not the vaults' balances (which also hold the fees
//!   not yet withdrawn).
//! - The first swap of each window of four slots takes a snapshot of the
//!   reserves. Within the window, a swap against the way the swaps before
//!   it moved the price fills a virtual order at the snapshot's price first,
//!   sized so that the price after it is the snapshot's, then trades on the
//!   curve. A quote takes the window of its clock: a swap that lands in a
//!   later window finds no order, and is paid what the curve pays, never
//!   less, unless another swap moved the pool first.
//! - The fee is the pool's, in basis points of the quote token, rounded
//!   down: off a buy's input, off a sale's output (apart on the order's part
//!   and the curve's), and added on top of a pinned output as
//!   `x · 10⁴ / (10⁴ − f)` rounded down. A quote states it in the quote
//!   token.
//! - Every place the program stops a swap is kept: no LP shares, an output
//!   at or past a reserve, a reserve past a u64, the product falling, the
//!   accounts of the fees overflowing, and protocol fee recipients whose
//!   shares sum to nothing (the program then fails every swap).
//!
//! # Guarantees
//!
//! - Spot price ([`dad_venue::Pool::at_spot`]): the better of the order's
//!   price, where there is an order that way, and the curve's where the
//!   order leaves it, times `(10⁴ − f) / 10⁴`. No atom is paid more. The fee
//!   rounds down, so a buy can be paid what the rounding leaves of an atom
//!   of the quote over it, a sale past the order one atom, and a pinned
//!   sale take what its pre-fee rounding leaves under it; the pool declares
//!   these bounds ([`dad_venue::Pool::small_trade_bound`]).
//! - A leg's limits are the request's own ([`dad_venue::LegReq::min_out`],
//!   [`dad_venue::LegReq::max_in`]).
//!
//! # Limits
//!
//! - A pool whose reserve of either token is nothing, or whose fee is the
//!   whole swap, or whose protocol part is over 100 percent, has no quote
//!   (the program would divide by nothing, or take more than it was given).
//! - A quote reads no vault, so a vault frozen by its mint's issuer keeps
//!   its quote and the program refuses the swap.
//! - The LP reward factor a swap adds to (an `I80F48`) is not checked for
//!   overflow: it would take more than 2⁷⁹ atoms of fees a share.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::{CAP_EXACT_OUT_PINNED, MAX_SLACK_BPS_CAP};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use pool::{GavelPool, SWAP_COMPUTE_UNITS};

use accounts::PoolState;
use program::{instruction, PROGRAM};

/// The module.
pub struct Gavel;

/// The module's one value: what a registry is handed.
pub static MODULE: Gavel = Gavel;

static INFO: Info = Info {
    id: VenueId(196),
    name: "Gavel",
    label: "Gavel",
    aliases: &["Plasma"],
    program: PROGRAM,
    // The length of the program-data account of the build proved.
    image: Image::Upgradeable(271_069),
    also_loads: &[],
    kind: Kind::Curve,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: true,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::BOTH,
    watch: &[Watch {
        owner: PROGRAM,
        role: Role::Pool,
        prefix: &accounts::DISCRIMINATOR,
        len: Some(PoolState::LEN),
    }],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "aaed24eabdb2292129a86bcbc77fe31c1474bcb887260a535d1aeb844fd019fa",
        363_331_997,
    )],
    // What a list of venues says of it: two pools of a pair are priced each
    // on its own state.
    words: dad_venue::Words {
        depth: None,
        split: Some("independent"),
        exact_out: None,
        aliases: None,
    },
};

/// The one swap with its input pinned: its second amount is a real
/// minimum. With the output pinned the same bytes are the most it takes:
/// no rule.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 1,
    disc: [instruction::SWAP[0], 0, 0, 0, 0, 0, 0, 0],
    data_len: trade::DATA_LEN as u16,
    mode_off: trade::MODE_AT,
    mode_val: trade::EXACT_IN,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::LIMIT_AT,
}];

/// A pool's account as `open` reads its bytes: a pool's, of two mints.
fn pool_state(role: Role, data: &[u8]) -> Option<PoolState> {
    let state = PoolState::decode(data).filter(|_| role == Role::Pool)?;
    (state.base.mint != state.quote.mint).then_some(state)
}

impl Venue for Gavel {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's one swap, by its tag.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP]
    }

    /// The base and the quote, each with the vault the account names: the
    /// pool prices on what it tracks and reads neither, and they are the
    /// accounts its leg names, which hold its tokens.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pool_state(role, data)?;
        Some(Named {
            mints: [state.base.mint, state.quote.mint],
            vaults: [Some(state.base.vault), Some(state.quote.vault)],
        })
    }

    /// A pool with no LP shares swaps nothing until its account is written
    /// again.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        let state = pool_state(role, data)?;
        Some(state.total_lp_shares != 0)
    }

    /// No pool is derived from a mint: a mint is found as a pool's base or
    /// its quote.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PoolState::BASE_MINT_AT, PoolState::QUOTE_MINT_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(PoolState::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// Fifty-odd pools, most trading a few times a day: listed at the
    /// router's start, not at their next trade.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        GavelPool::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    /// The row is the venue's on chain (`docs/deploy.md`); a maintainer
    /// writes it after the merge.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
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
