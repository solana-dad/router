//! Stabble Stable Swap as a protocol module: stabble's stable-swap pools
//! of two to five tokens, whose balances the pool's account keeps and whose
//! tokens sit in a vault many pools share.
//!
//! Modules: [`program`] (addresses, seeds, discriminators), [`accounts`]
//! (the pool's and the vault's accounts, decoded without panicking),
//! [`price`] (the amplification, the invariant and what a swap pays, in
//! the program's 192-bit integers), [`trade`] (the instruction).
//! [`StabblePool`] is an opened pool that quotes and builds.
//!
//! # What the program supports
//!
//! - One swap, input pinned: an exact-out quote is `unsupported`, an
//!   exact-out leg is declined (`exact_out_shape`), and a caller searches
//!   for the input instead. The leg is `swap_v2`, which names both mints
//!   and both token programs.
//! - It pays into the token account the instruction names, so a leg can pay
//!   another wallet.
//! - Pools of two to five tokens, all the program makes. One of more than
//!   two trades each two of them: each is a pair of the pool
//!   ([`dad_venue::Venue::pairs`]), priced on the balances of all.
//!
//! # Pricing
//!
//! - Every amount is scaled to nine decimals by its token's factor, and the
//!   balances are the pool's own, so a quote reads no token account.
//! - The amplification moves from its initial value to its target over the
//!   ramp by whole minutes, on the chain's clock.
//! - The invariant `D` of the balances, then the output's new balance
//!   from the input's, each by Newton's method as the program runs it (at
//!   most 64 turns, settled at a difference of a hundred and of one), in
//!   integers held to 192 bits and every turn to a u64.
//! - The trader gets the output's fall less one, less the swap fee's
//!   share, rounded down, scaled back to the token's decimals. The fee
//!   leaves the vault to its beneficiary; the trader's amount is not moved
//!   by it.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address. After
//!   [`dad_venue::Pool::work_out`] it reads no account, and where the ramp
//!   is over it does not work the invariant out again: it is worked out
//!   as the pool opens.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the curve's slope where the
//!   balances stand, on the program's own invariant, less the fee's
//!   share, scaled, rounded once outward. The invariant is Newton's,
//!   settled at a difference of a hundred, so the output's balance can
//!   stand over the curve's point for the input's: a small swap is paid up
//!   to that much over the answer, and an atom more for the new balance's
//!   rounding, which the pool declares
//!   ([`dad_venue::Pool::small_trade_bound`]).
//!
//! # Limits
//!
//! - Not opened: wrong program or shape, a pair of one mint, a mint of
//!   neither token program.
//! - `inactive`: a paused pool or vault, a Token-2022 mint its issuer has
//!   paused.
//! - `unsupported`: a Token-2022 mint that withholds a fee on transfers,
//!   calls a program on them or does not transfer.
//! - `no_depth`: a swap the program's arithmetic fails (an invariant or a
//!   balance that does not settle in 64 turns, a turn past a u64, a
//!   multiply-divide past a u128) or that pays nothing.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::MAX_SLACK_BPS_CAP;
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use pool::StabblePool;

use accounts::PoolState;
use program::{instruction, PROGRAM, VAULT_PROGRAM};

/// The module.
pub struct StabbleStable;

/// The module's one value: what a registry is handed.
pub static MODULE: StabbleStable = StabbleStable;

static INFO: Info = Info {
    id: VenueId(138),
    name: "StabbleStableSwap",
    label: "Stabble Stable Swap",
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
            prefix: &accounts::VAULT_PREFIX,
            len: None,
        },
    ],
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "44ef6ba373be0003cc1c1e3c4b93c077723647893b99f5de6eacd4c869c5eab1",
            471_391_543,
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

impl Venue for StabbleStable {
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

    /// A hundred pools, most trading seldom: listed at the router's
    /// start, not at their next trade.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        StabblePool::at(at.pool, at.pair, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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
