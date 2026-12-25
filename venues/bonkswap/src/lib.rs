//! Bonkswap as a protocol module: constant-product pools priced on the
//! reserves their own account keeps
//! (`BSwp6bEBihVLdqJRKGgzjcGLHkcTuzmSo1TQkHepzH8p`).
//!
//! Modules: [`program`] (address, the swap's discriminator), [`accounts`]
//! (the pool account, decoded without panicking), [`price`] (what a swap
//! pays, rounded as the program rounds, and the price limit of a minimum),
//! [`trade`] (the instruction), [`decode`] (a fill read back from its
//! transaction). [`BonkswapPool`] is an opened pool that quotes and
//! builds. Another program built from this source is a [`Deploy`] of its
//! own, over this crate.
//!
//! # What the program supports
//!
//! - No exact-out instruction: an exact-out quote is `unsupported`, an
//!   exact-out leg is declined (`exact_out_shape`), and a caller searches
//!   for the input instead.
//! - It pays only token accounts of the wallet that signs: a leg for
//!   another recipient is declined (`recipient`).
//! - Both mints are the token program's; SOL is traded wrapped.
//!
//! # Pricing
//!
//! A swap of `a` leaves `⌈k / (R_in + a)⌉` of the output in the pool. Of
//! what it releases the program keeps three fees and sends a fourth to a
//! referrer, each a fraction in parts of 10¹² rounded up. A leg names the
//! trader as its own referrer, whose share then reaches the same token
//! account as the output: a quote is what the account receives, both
//! together.
//!
//! # Guarantees
//!
//! - Spot price ([`dad_venue::Pool::at_spot`]): `R_out · kept / (R_in ·
//!   10¹²)`, `kept` being what the three fees leave. Every fee rounds up,
//!   so no swap is paid more: the pool declares no small-trade bound.
//!
//! # Limits
//!
//! - **The instruction carries no minimum output, but a limit on the
//!   pool's price after the swap.** A leg writes the price a swap that
//!   pays exactly the request's minimum would leave on the pool's product
//!   ([`price::limit`]). As trades move the pool, the program refuses the
//!   swap once it would pay less than the minimum, to within one unit of
//!   its price (parts of 10¹² of the second mint an atom of the first).
//!   Liquidity put in or taken out between the quote and the swap changes
//!   the product the limit was read on: the pay is then held to the limit
//!   times the input, less the fees. Inside a route the `swap` program
//!   holds the minimum itself, on what the trader received; its row has no
//!   floor rule, for it can write no minimum here.
//! - A swap that would leave less than one whole atom of the output in the
//!   pool is `no_depth`: the program fails on it. So is one that pays
//!   nothing, where the program would take the input.
//! - A pool whose account states a product other than its reserves' is not
//!   opened; none does.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
pub mod decode;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::MAX_SLACK_BPS_CAP;
use dad_venue::{
    Accounts, Address, Candidate, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use decode::DECODER;
pub use pool::BonkswapPool;

pub use program::PROGRAM;

use accounts::PoolState;
use program::instruction;

/// **A deploy of the program**: its declaration, the two addresses every
/// swap of it names, and what a swap is declared at. Everything else is
/// this crate's.
#[derive(Debug, Clone, Copy)]
pub struct Deploy {
    /// Its number, names, program, image and the builds it was proved on.
    pub info: &'static Info,
    /// The program's one state account.
    pub state: Address,
    /// The authority of every pool's vaults.
    pub authority: Address,
    /// What a swap burns besides the tries of the trader's two token
    /// accounts ([`COMPUTE_UNITS_A_TRY`]).
    pub compute_units: u32,
}

/// What the program burns for each address it tries, beyond the first, on
/// its way to one of the trader's two token accounts: it derives each
/// twice, once as the trader's and once as the referrer's.
pub const COMPUTE_UNITS_A_TRY: u32 = 3_000;

/// The module's one value: what a registry is handed.
///
/// A swap burnt 47,354 to 50,748 units besides the tries of its token
/// accounts, on every pool of the program, three wallets and three sizes
/// each way.
pub static MODULE: Deploy = Deploy {
    info: &INFO,
    state: Address::from_str_const("2QWN6WjrJ3RAk51ecxLxaLPfFCYLAnmWJwJ1oKA92CRD"),
    authority: Address::from_str_const("8NyaPDJeC2eaBGpkRpZKnD9S448AZGgjSvumFe92DRK2"),
    compute_units: 51_000,
};

static INFO: Info = Info {
    id: VenueId(166),
    name: "Bonkswap",
    label: "Bonkswap",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(2_403_821),
    also_loads: &[],
    kind: Kind::Curve,
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::BOTH,
    watch: &watch(PROGRAM),
    proved: &[ProgramBuild::new(
        PROGRAM,
        "5ecb6bf90adc074a4ac1a1769e71801856dfc2927c3f31746d51d2bee6f0ddcc",
        394_615_657,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// What a deploy watches: its pool accounts, by owner, first bytes and
/// length.
pub const fn watch(program: Address) -> [Watch; 1] {
    [Watch {
        owner: program,
        role: Role::Pool,
        prefix: &accounts::DISCRIMINATOR,
        len: Some(PoolState::LEN),
    }]
}

/// A pool's account as `open` reads its bytes.
fn pool_state(role: Role, data: &[u8]) -> Option<PoolState> {
    let state = PoolState::decode(data).filter(|_| role == Role::Pool)?;
    (state.mint_x != state.mint_y).then_some(state)
}

impl Venue for Deploy {
    fn info(&self) -> &'static Info {
        self.info
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP]
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pool_state(role, data)?;
        Some(Named {
            mints: [state.mint_x, state.mint_y],
            vaults: [Some(state.vault_x), Some(state.vault_y)],
        })
    }

    /// The program has no status: a pool swaps as far as its account says.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_state(role, data).map(|_| true)
    }

    /// No pool is derived from one mint: a mint is found as a pool's first
    /// or its second.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PoolState::MINT_X_AT, PoolState::MINT_Y_AT]
            .map(|at| Scan {
                program: self.info.program,
                len: Some(PoolState::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// A hundred pools at most on each deploy, most trading seldom: listed at
    /// the router's start, not at their next trade.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        BonkswapPool::of(*self, at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // None: the vaults hold, besides the reserves a pool is priced
            // on, the fees nobody has collected.
            max_impact_bps: 0,
            caps: 0,
            // None: the instruction has no minimum output.
            rules: &[],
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
