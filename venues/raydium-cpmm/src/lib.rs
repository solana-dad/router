//! Raydium CPMM as a protocol module: constant-product pools of two token
//! vaults, priced on the vault balances less the fees the pool owes out of
//! them.
//!
//! A pool's account names its config, vaults, mints (with each mint's token
//! program) and the account its swaps write a price to. It holds its status,
//! opening time, creator-fee setting and the fees it owes (protocol, fund,
//! creator), which stay in the vaults until collected. Rates are the
//! config's, per million, shared by every pool on that config and changeable
//! by its admin, so a quote reads the config.
//!
//! Modules: [`program`] (address, pool authority, seeds, discriminators, pool
//! address), [`accounts`] (pool and config), [`price`] (what a swap pays),
//! [`trade`] (the instruction), [`frame`] (the pool in a feed's pool frames,
//! and a pool opened from them). [`CpmmPool`] is an opened pool that quotes and
//! builds; it also exposes reserves ([`CpmmPool::tracked_reserves`]), rates
//! ([`CpmmPool::rates`], [`CpmmPool::fee_bps`]) and the whole swap
//! ([`CpmmPool::swap`]).
//!
//! # What the program supports
//!
//! - Exact output on either side (`swap_base_output`).
//! - It pays into the token account the instruction names, so a leg can pay
//!   another wallet.
//! - Either token program; SOL is traded wrapped.
//! - A pool's address comes from its config and two mints ([`program::pool`]),
//!   or any address its creator signed for; a coin alone derives nothing.
//!   Pools are found by a scan for either mint. A launch curve migrating here
//!   makes the pool of its mints under its platform's config: the six
//!   addresses for a coin quoted in wrapped SOL or USDC under the three known
//!   configs ([`program::MIGRATION_CONFIGS`]) are its successors
//!   ([`dad_venue::Venue::successors`]).
//!
//! # Pricing
//!
//! - The trade fee is taken from the input, rounded up. A creator fee is taken
//!   in the token the pool says: from the input together with the trade fee,
//!   or from the output, rounded up.
//! - A quote states one fee in the input's mint: what the program takes from
//!   the input. A creator fee taken from the output is in the other mint and
//!   shows only on the pool's own type ([`CpmmPool::swap`], [`price::Swap`]).
//! - Token-2022 transfer fees are priced both ways and in both modes, by the
//!   schedule at the clock's epoch with its maximum. Mints that can change
//!   (start withholding, be paused, add a hook) are re-read at every quote.
//! - A leg's compute is the swap's alone, by the pool's two mints
//!   ([`CpmmPool::compute_units`]), with no room for what a caller sends
//!   beside it; it covers token accounts at their costliest state.
//!
//! # Guarantees
//!
//! - A leg's limits are the request's own ([`dad_venue::LegReq::min_out`],
//!   [`dad_venue::LegReq::max_in`]). A swap creates nothing: no rent.
//! - Spot price: [`CpmmPool::at_spot`].
//!
//! # Limits
//!
//! - Not opened: wrong program or shape, unknown creator-fee side, a wrong
//!   bump, an unknown token program, a pool of one mint, owed fees that
//!   overflow.
//! - `inactive`: swaps disabled, not open yet, a frozen vault, a paused mint.
//! - `unsupported`: a mint with a transfer hook or that does not transfer.
//! - `degenerate`: a config or vault that does not parse as the program reads
//!   it, owed fees above a vault's balance, rates that leave no swap.
//! - Refused where the program would trade, only on states no chain has: a
//!   creator-fee flag that is neither 0 nor 1, a vault held by another
//!   authority, an input that would overflow a vault.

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

pub use pool::{CpmmPool, Reserves};

use accounts::{PoolState, STATUS_SWAP_DISABLED};
use program::{account, instruction, PROGRAM};

/// The module.
pub struct RaydiumCpmm;

/// The module's one value: what a registry is handed.
pub static MODULE: RaydiumCpmm = RaydiumCpmm;

static INFO: Info = Info {
    id: VenueId(3),
    name: "RaydiumCpmm",
    label: "Raydium CPMM",
    aliases: &["CPMM", "Raydium CP-Swap", "cp-swap"],
    program: PROGRAM,
    image: Image::Upgradeable(793_869),
    also_loads: &[],
    kind: Kind::Vaults,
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
            prefix: &account::POOL_STATE,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Config,
            prefix: &account::AMM_CONFIG,
            len: None,
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "2d9e1c76fd3f760542b19067f3eafaef5febb66bcbfe86bb09f5c7c7b16591de",
        463_522_946,
    )],
    // What a list of venues writes of it: the spellings it has always
    // listed.
    words: dad_venue::Words {
        aliases: Some(&["RaydiumCPMM", "cpmm", "raydium-cp-swap", "raydiumcpswap"]),
        ..dad_venue::Words::OF_ITS_KIND
    },
};

/// The instruction whose second amount is a real minimum: the swap with
/// its input pinned. With the output pinned the same bytes are the output
/// itself: no rule.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 8,
    disc: instruction::SWAP_BASE_INPUT,
    data_len: trade::DATA_LEN as u16,
    mode_off: MODE_NONE,
    mode_val: 0,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::SECOND_AMOUNT_AT,
}];

/// A pool's account as `open` reads its bytes: a pool's, of two mints.
fn pool_state(role: Role, data: &[u8]) -> Option<PoolState> {
    let state = PoolState::decode(data).filter(|_| role == Role::Pool)?;
    (state.token_0_mint != state.token_1_mint).then_some(state)
}

impl Venue for RaydiumCpmm {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn vaults_owner(&self) -> Option<Address> {
        Some(program::AUTHORITY)
    }

    /// The program's swaps: an exact input and an exact output.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[
            &instruction::SWAP_BASE_INPUT,
            &instruction::SWAP_BASE_OUTPUT,
        ]
    }

    /// Token 0, the pool's base, and token 1, each with its vault: the
    /// account names all four.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pool_state(role, data)?;
        Some(Named {
            mints: [state.token_0_mint, state.token_1_mint],
            vaults: [Some(state.token_0_vault), Some(state.token_1_vault)],
        })
    }

    /// A status that disables swaps stops the pool; a time it opens at
    /// does not.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_state(role, data).map(|state| state.status & STATUS_SWAP_DISABLED == 0)
    }

    /// The pools a launch curve's migration makes of `coin`: under each
    /// of the configs the recorded platforms name, quoted in wrapped SOL
    /// and in USDC ([`program::MIGRATION_CONFIGS`],
    /// [`program::DERIVED_QUOTES`]). A candidate may not exist on chain.
    fn successors(&self, coin: &Address) -> Vec<Candidate> {
        let mut found =
            Vec::with_capacity(program::DERIVED_QUOTES.len() * program::MIGRATION_CONFIGS.len());
        for quote in program::DERIVED_QUOTES
            .iter()
            .filter(|quote| *quote != coin)
        {
            for config in &program::MIGRATION_CONFIGS {
                if let Some(pool) = program::pool(config, coin, quote) {
                    found.push(Candidate::of_mint(pool, *coin));
                }
            }
        }
        found
    }

    /// Every pool is found by a mint as its token 0 or its token 1, the
    /// ones a launch curve's migration made too.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PoolState::MINT_0_AT, PoolState::MINT_1_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: None,
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// Found from a mint ([`Venue::successors`]), the pool must be of it.
    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let pool = CpmmPool::at(at.pool, accounts)?;
        if at.mint.is_some_and(|mint| !pool.pair().has(&mint)) {
            return Err(Refusal::Degenerate(
                "the pool is not of the mint it was found from",
            ));
        }
        Ok(Arc::new(pool))
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // The bound reads the pool's two vaults: it has a meaning here.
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
