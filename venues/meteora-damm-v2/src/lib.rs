//! Meteora DAMM v2 as a protocol module: pools priced on what their own
//! account tracks of the two tokens, with a fee that is flat, scheduled or
//! dynamic.
//!
//! The pool's account holds everything a swap is priced on (fees, price,
//! liquidity and range, the amount tracked of each token); a quote reads no
//! vault. The vaults hold more than the pool tracks (uncollected fees), so a
//! price on their balances is not the pool's.
//!
//! Modules: [`program`] (address, fixed accounts, discriminators),
//! [`accounts`] (the pool account and the kinds its bytes name), [`price`]
//! (the fee at the clock and what a swap pays), [`trade`] (the instruction),
//! [`frame`] (the pool in a feed's pool frames).
//! [`DammV2Pool`] is an opened pool that quotes and builds; it also exposes
//! its reserves ([`DammV2Pool::tracked_reserves`]) and its fee at a clock
//! ([`DammV2Pool::fee_numerator`], [`DammV2Pool::fee_bps`]).
//!
//! # What the program supports
//!
//! - Exact output on either side (`swap2`, mode 2).
//! - It pays into the token account the instruction names, so a leg can pay
//!   another wallet.
//! - Either token program; SOL is traded wrapped.
//! - No pool is derived from a coin; pools are found by a scan for their mints
//!   ([`dad_venue::Venue::scan`]). A pool a launch curve migrates into is at
//!   the program's address for the two mints and one of the venue's seven
//!   migration configs ([`program::MIGRATION_CONFIGS`],
//!   [`program::config_pool`]); the fourteen addresses for a coin quoted in
//!   wrapped SOL or USDC are its successors
//!   ([`dad_venue::Venue::successors`]), read only when the coin has no
//!   trading pool.
//!
//! # Pricing
//!
//! - The fee moves with the clock: a schedule steps it down by time, slot or
//!   price from the opening point, and a dynamic fee adds the pool's
//!   volatility accumulator. It is taken in the token the pool's mode says
//!   ([`accounts::CollectFeeMode`]), and the quote states it in that token.
//! - A Token-2022 transfer fee is priced: the pool prices what arrives, and
//!   the trader receives what is left, by the schedule at the clock's epoch,
//!   its maximum included.
//! - A constant-product pool has its price rewritten after every swap from
//!   what it tracks ([`price::constant_product_sqrt_price`]); a swap that
//!   would leave it no token a has no quote (the program divides by it).
//!
//! # Guarantees
//!
//! - Spot price ([`dad_venue::Pool::at_spot`]): `√P² / 2¹²⁸` of token b per
//!   atom of a on a single-position pool, the tracked ratio on a constant
//!   product, times `(10⁹ − fee) / 10⁹`. A swap is paid no more than that,
//!   across a withholding mint too.
//! - Wherever the program's own arithmetic would stop a swap (bin counts,
//!   fee shares, accumulated protocol fees, liquidity of zero), there is no
//!   quote; each of these lines is proved on the program.
//! - A leg's limits are the request's own ([`dad_venue::LegReq::min_out`],
//!   [`dad_venue::LegReq::max_in`]). A swap too small to pay an atom has no
//!   quote, though the program would run it with a minimum of zero.
//!
//! # Limits
//!
//! - Not priced: a mint that is paused, has a transfer hook or does not
//!   transfer; a pool kind this module does not know.
//! - A pool's rate limiter is priced as the program runs it since the build
//!   of slot 484,841,442, at the base fee: the build before charged a swap
//!   that gives token b by its size, and is not one this module is proved on.
//! - `inactive`: a disabled or not-yet-open pool.
//! - A quote reads no vault, so a vault frozen by its mint's issuer keeps its
//!   quote and the program refuses the swap.
//! - A leg's compute figure leaves no room for creating the wallet's token
//!   accounts when they already exist.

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

pub use pool::DammV2Pool;

use accounts::PoolState;
use program::{account, instruction, PROGRAM};

/// The module.
pub struct MeteoraDammV2;

/// The module's one value: what a registry is handed.
pub static MODULE: MeteoraDammV2 = MeteoraDammV2;

static INFO: Info = Info {
    id: VenueId(7),
    name: "MeteoraDammV2",
    label: "Meteora DAMM V2",
    aliases: &["DAMM v2", "cp-amm", "damm2"],
    program: PROGRAM,
    image: Image::Upgradeable(1_253_893),
    also_loads: &[],
    kind: Kind::Curve,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: true,
    },
    signer_bound_output: SignerBound::NEITHER,
    watch: &[Watch {
        owner: PROGRAM,
        role: Role::Pool,
        prefix: &account::POOL,
        len: Some(PoolState::LEN),
    }],
    // The build mainnet runs since slot 484 841 442; the one before
    // (ca7a3262, deployed at 457 080 014) runs nowhere any more. The new
    // build trades as the one before on every recorded case and burns
    // less. It no longer writes the tracked amounts of a pool from before
    // them: the module refuses such a pool ([`accounts::TRACKED_AMOUNTS`]),
    // and mainnet has none.
    proved: &[ProgramBuild::new(
        PROGRAM,
        "d4fc8fcaab6d71d1515be7350324d5b767ccc3a68d16fd272809503b79e3c72f",
        484_841_442,
    )],
    // What a list of venues says of it: two pools of a pair are priced each on
    // its own state.
    words: dad_venue::Words {
        depth: None,
        split: Some("independent"),
        exact_out: None,
        // The spellings it has always listed.
        aliases: Some(&["MeteoraDammV2", "dammv2", "damm2", "cpamm", "cp-amm"]),
    },
};

/// The two instructions whose second amount is a real minimum: `swap`,
/// which pins its input only, and `swap2` in the mode that does. With the
/// output pinned the same bytes are the ceiling of the input: no rule.
static RULES: [FloorRule; 2] = [
    FloorRule {
        disc_len: 8,
        disc: instruction::SWAP,
        data_len: 24,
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

/// A pool's account as `open` reads its bytes: a pool's, of two mints.
fn pool_state(role: Role, data: &[u8]) -> Option<PoolState> {
    let state = PoolState::decode(data).filter(|_| role == Role::Pool)?;
    (state.token_a_mint != state.token_b_mint).then_some(state)
}

impl Venue for MeteoraDammV2 {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's swaps: `swap` and `swap2`.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP, &instruction::SWAP2]
    }

    /// The pools a launch curve's migration makes of `coin`: under each
    /// of the configs the venue publishes for it, quoted in wrapped SOL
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
                if let Some(pool) = program::config_pool(config, coin, quote) {
                    found.push(Candidate::of_mint(pool, *coin));
                }
            }
        }
        found
    }

    /// Token A, the pool's base, and token B, each with its vault. The
    /// pool prices on what it tracks in its own account and reads neither
    /// vault: they are the accounts its leg names, which hold its tokens.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pool_state(role, data)?;
        Some(Named {
            mints: [state.token_a_mint, state.token_b_mint],
            vaults: [Some(state.token_a_vault), Some(state.token_b_vault)],
        })
    }

    /// A pool disabled is stopped; a point it opens at is not.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_state(role, data).map(|state| state.pool_status == 0)
    }

    /// Every pool is found by a mint as its token A or its token B, the
    /// ones a launch curve's migration made too.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PoolState::MINT_A_AT, PoolState::MINT_B_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(PoolState::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// Found from a mint ([`Venue::successors`]), the pool must be of it.
    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let pool = DammV2Pool::at(at.pool, accounts)?;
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
            // The chain's row for this venue. The bound is measured on the
            // pool's two vaults, which are not what this pool prices on:
            // they hold, besides what it tracks, the fees nobody has
            // collected, and a pool with a range of prices is not priced on
            // their ratio. What it bounds here is the vaults' move, not the
            // pool's price.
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
