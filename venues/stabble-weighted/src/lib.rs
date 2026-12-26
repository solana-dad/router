//! Stabble Weighted Swap as a protocol module: stabble's weighted pools of
//! two to four tokens, whose balances and weights the pool's account keeps and
//! whose tokens sit in a vault many pools share.
//!
//! Modules: [`program`] (the address; the vault program and the
//! instruction are the stable-swap program's, from
//! `dad-venue-stabble-stable`), [`accounts`] (the pool's account, decoded
//! without panicking), [`price`] (the power of the weights in the program's
//! binary fixed point, and what a swap pays). [`WeightedPool`] is an opened
//! pool that quotes and builds.
//!
//! # What the program supports
//!
//! - One swap, input pinned: an exact-out quote is `unsupported`, an
//!   exact-out leg is declined (`exact_out_shape`), and a caller searches
//!   for the input instead. The leg is `swap_v2`, which names both mints
//!   and both token programs, of the same accounts as the stable pools'.
//! - It pays into the token account the instruction names, so a leg can pay
//!   another wallet.
//! - Pools of two to four tokens, all the program makes. One of more than
//!   two trades each two of them: each is a pair of the pool
//!   ([`dad_venue::Venue::pairs`]), priced on the balances and the weights
//!   of its two tokens alone.
//!
//! # Pricing
//!
//! - Every amount is scaled to nine decimals by its token's factor, and the
//!   balances are the pool's own, so a quote reads no token account.
//! - The output's fall is Balancer's `bO · (1 − (bI / (bI + aI))^(wI /
//!   wO))`, the base rounded up, the ratio of the weights down. A power of
//!   one to four is multiplied out rounded up; any other is raised as the
//!   program raises it, in a binary fixed point of thirty fractional bits
//!   (`U34F30`, `fixed-exp`'s `powf`: square roots by bits, products
//!   truncated), and brought back rounded up.
//! - An input past 30% of its balance is refused by the program.
//! - The trader gets the fall less the swap fee's share, rounded down,
//!   scaled back to the token's decimals. The fee leaves the vault to its
//!   beneficiary; the trader's amount is not moved by it.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address. After
//!   [`dad_venue::Pool::work_out`] it reads no account.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the curve's slope `bO · wI
//!   / (bI · wO)` where the balances stand, less the fee's share, scaled,
//!   rounded once outward. A power raised in the binary fixed point can
//!   stand under its exact value by an ulp a step, so a small swap is paid
//!   up to that share of the output's balance over the answer, which the
//!   pool declares ([`dad_venue::Pool::small_trade_bound`]).
//!
//! # Limits
//!
//! - Not opened: wrong program or shape, a pair of one mint, a mint of
//!   neither token program.
//! - `inactive`: a paused pool or vault, a Token-2022 mint its issuer has
//!   paused.
//! - `unsupported`: a Token-2022 mint that withholds a fee on transfers,
//!   calls a program on them or does not transfer.
//! - `no_depth`: an input past 30% of its balance, a swap the program's
//!   arithmetic fails, or one that pays nothing.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
mod pool;
pub mod price;
pub mod program;

use std::sync::Arc;

use dad_venue::row::MAX_SLACK_BPS_CAP;
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use pool::WeightedPool;

use accounts::PoolState;
use dad_venue_stabble_stable::accounts::VAULT_PREFIX;
use dad_venue_stabble_stable::trade;
use program::{instruction, PROGRAM, VAULT_PROGRAM};

/// The module.
pub struct StabbleWeighted;

/// The module's one value: what a registry is handed.
pub static MODULE: StabbleWeighted = StabbleWeighted;

static INFO: Info = Info {
    id: VenueId(139),
    name: "StabbleWeightedSwap",
    label: "Stabble Weighted Swap",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(1_246_045),
    also_loads: &[(VAULT_PROGRAM, Image::Upgradeable(789_045))],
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
            prefix: &accounts::PREFIX,
            // Longer by each token past two.
            len: None,
        },
        Watch {
            owner: VAULT_PROGRAM,
            role: Role::Other,
            prefix: &VAULT_PREFIX,
            len: None,
        },
    ],
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "729ca2c3fbfe4c1f4e878533332cc25000b321dd7456499caa6ccb07bbf63315",
            471_391_464,
        ),
        ProgramBuild::new(
            VAULT_PROGRAM,
            "3f4a951238225053fd9f7abc4f292b2da2e2ff9ae18df84864395615997aabbc",
            346_353_426,
        ),
    ],
    // Each pool keeps its own balances: two routes through two pools are
    // priced apart, as pools of vaults are.
    words: dad_venue::Words {
        split: Some("independent"),
        ..dad_venue::Words::OF_ITS_KIND
    },
};

/// Where the minimum sits in `swap_v2`: a real minimum, of what reaches
/// the trader, which the `swap` program may write a leg's floor into; the
/// input is named (`Some`).
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 8,
    disc: instruction::SWAP_V2,
    data_len: trade::DATA_LEN as u16,
    mode_off: trade::SOME_AT,
    mode_val: 1,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::MIN_OUT_AT,
}];

/// A pool's account as `open` reads its bytes on one of its pairs, with no
/// other account.
fn pool_state(role: Role, data: &[u8], pair: u16) -> Option<PoolState> {
    let state = PoolState::decode(data, pair).filter(|_| role == Role::Pool)?;
    (state.a.mint != state.b.mint).then_some(state)
}

impl Venue for StabbleWeighted {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's two swaps, by their discriminators.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP_V2, &instruction::SWAP]
    }

    /// The account names the mints; their tokens sit in the token
    /// accounts of a vault other pools share, which say nothing of this
    /// pool's balances.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        self.names_pair(role, data, 0)
    }

    fn pairs(&self, data: &[u8]) -> u16 {
        PoolState::pairs(data).unwrap_or(1)
    }

    fn names_pair(&self, role: Role, data: &[u8], pair: u16) -> Option<Named> {
        let state = pool_state(role, data, pair)?;
        Some(Named {
            mints: [state.a.mint, state.b.mint],
            vaults: [None, None],
        })
    }

    /// A paused pool does not trade until its account is written again.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_state(role, data, 0).map(|state| state.active)
    }

    /// No pool is derived from a mint: a mint is found at any place of a
    /// pool's list.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        (0..PoolState::MOST)
            .map(|place| Scan {
                program: PROGRAM,
                len: None,
                at: (PoolState::mint_at(place) as u16, mint.to_bytes()),
            })
            .collect()
    }

    /// Under six hundred pools, most trading seldom: listed at the
    /// router's start, not at their next trade.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        WeightedPool::at(at.pool, at.pair, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    /// The row is the venue's on chain (`docs/deploy.md`); a maintainer
    /// writes it after the merge.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            max_impact_bps: 500,
            caps: 0,
            rules: &RULES,
        }
    }
}
