//! SPL Token Swap as a protocol module, and the base of every deploy built
//! from its source: constant-product pools of two vaults of classic SPL
//! mints, under the `SwapV1` account and the swap of ten accounts.
//!
//! A deploy is a [`Deploy`]: its own `Info` (number, names, program and the
//! builds it was proved on) and what its swap is declared at. The account,
//! the arithmetic, the instruction, the leg and the decoder are this
//! crate's for every one. [`MODULE`] is SPL's own deploy
//! (`SwaPpA9LAaLfeLi3a68M4DjnLqgtticKg6CnyNwgAC8`).
//!
//! # What the program supports
//!
//! - An exact input only: an exact-out quote is `unsupported` and an
//!   exact-out leg is declined.
//! - It pays into the token account the instruction names, so a leg can
//!   pay another wallet.
//! - The classic token program on both sides; SOL is traded wrapped.
//!
//! # Pricing
//!
//! Two fees on the input, each rounded down and at least one atom: the
//! pool's (kept in the vault) and the owner's (minted as pool tokens to the
//! fee account, out of the trader's reach). The curve takes the rest and
//! pays out what keeps the product of the reserves, the new input reserve
//! rounded up. A deploy that has the stable curve ([`Deploy::stable`])
//! prices it as [`stable`] says.
//!
//! # Limits
//!
//! - Another curve (constant-price or offset pools, and stable ones of a
//!   deploy without them): opened, never quoted (`unsupported`), never
//!   built. On mainnet the constant-price pools hold a few dollars.
//! - A stable swap that would pay nothing: refused (`no_depth`) where the
//!   program takes the input and pays zero.
//! - Token-2022 mints: the program reads the classic token program only;
//!   such a pool does not open its vaults.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
pub mod decode;
mod pool;
pub mod price;
pub mod program;
pub mod stable;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::{MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use decode::DECODER;
pub use pool::{Reserves, SwapPool};

use accounts::{Fees, PoolState};
pub use program::PROGRAM;
use program::SWAP;

/// **A deploy of the program**: what it declares, and what its swap is
/// declared at. Everything else is this crate's.
#[derive(Debug, Clone, Copy)]
pub struct Deploy {
    /// Its number, names, program, image and the builds it was proved on.
    pub info: &'static Info,
    /// What a swap is declared at: the most one burns in the conformance
    /// bench, plus at least a fifth.
    pub compute_units: u32,
    /// What a swap of a pool that charges the owner's fee is declared at
    /// over that: the program mints the fee as pool tokens, a call of the
    /// token program more.
    pub owner_fee_units: u32,
    /// What a swap of a stable pool is declared at, where the deploy has
    /// the stable curve; none where its pools are not quoted.
    pub stable: Option<StableUnits>,
    /// The fees its build charges on every pool, whatever the pool's
    /// account says; none where it charges the pool's.
    pub fees: Option<Fees>,
}

/// **What a swap of a stable pool is declared at**, its owner's fee
/// included: the swap around its loops, and each turn of them.
#[derive(Debug, Clone, Copy)]
pub struct StableUnits {
    /// The swap but for its loops.
    pub swap: u32,
    /// A turn of an invariant's loop: the pool's, and the two the owner's
    /// fee is minted on.
    pub invariant_turn: u32,
    /// A turn of the new reserve's loop.
    pub reserve_turn: u32,
}

/// SPL Token Swap's own deploy: what a registry is handed.
pub static MODULE: Deploy = Deploy {
    info: &INFO,
    // A swap that pays the owner's fee burns up to 54,459 in the
    // conformance bench, declared at 66,000 with at least a fifth to spare.
    compute_units: 21_000,
    owner_fee_units: 45_000,
    stable: None,
    fees: None,
};

static INFO: Info = Info {
    id: VenueId(162),
    name: "TokenSwap",
    label: "Token Swap",
    aliases: &["spl-token-swap"],
    program: PROGRAM,
    image: Image::Upgradeable(619_629),
    also_loads: &[],
    kind: Kind::Vaults,
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    // Measured by running the program (conformance point 4), not read off
    // an instruction's accounts.
    signer_bound_output: SignerBound::NEITHER,
    watch: &watch(PROGRAM),
    proved: &[ProgramBuild::new(
        PROGRAM,
        "f61de0a846ac6b08a418c1818109f611ea10cfeebd81b096119ec3ab57aad26c",
        73_737_036,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// What a deploy watches: its pool accounts, by owner, first bytes and
/// length.
pub const fn watch(program: Address) -> [Watch; 1] {
    [Watch {
        owner: program,
        role: Role::Pool,
        prefix: &accounts::PREFIX,
        len: Some(PoolState::LEN),
    }]
}

/// Where the minimum sits in the one swap: a real minimum, which the
/// `swap` program may write a leg's floor into.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 1,
    disc: [SWAP[0], 0, 0, 0, 0, 0, 0, 0],
    data_len: trade::DATA_LEN as u16,
    mode_off: MODE_NONE,
    mode_val: 0,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::MIN_OUT_AT,
}];

/// A pool's account as `open` reads its bytes, with no other account.
fn pool_state(role: Role, data: &[u8]) -> Option<PoolState> {
    (role == Role::Pool)
        .then(|| accounts::decode(data))
        .flatten()
}

/// The curves a deploy is quoted on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Curve {
    ConstantProduct,
    Stable { amp: u64 },
}

impl Deploy {
    /// The curve of a pool, or `None` for one the module does not quote.
    pub(crate) fn curve(&self, state: &PoolState) -> Option<Curve> {
        match state.curve {
            0 => Some(Curve::ConstantProduct),
            2 if self.stable.is_some() => Some(Curve::Stable {
                amp: state.curve_word,
            }),
            _ => None,
        }
    }
}

impl Venue for Deploy {
    fn info(&self) -> &'static Info {
        self.info
    }

    /// The program's one swap, by its discriminator.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&SWAP]
    }

    /// The account names both mints and both vaults.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pool_state(role, data)?;
        Some(Named {
            mints: [state.mint_a, state.mint_b],
            vaults: [Some(state.vault_a), Some(state.vault_b)],
        })
    }

    /// The program has no status: an initialized pool always swaps, as far
    /// as its account says.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_state(role, data).map(|_| true)
    }

    /// No pool is derived from a mint: a mint is found as a pool's base or
    /// its quote.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PoolState::MINT_A_AT, PoolState::MINT_B_AT]
            .map(|at| Scan {
                program: self.info.program,
                len: Some(PoolState::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// A few hundred pools at most on each deploy, most trading seldom. A
    /// swap does not write its pool and names no mint, so no feed brings
    /// one: they are listed at the router's start.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        SwapPool::at(*self, at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    /// The row is the venue's on chain (`docs/deploy.md`); a
    /// maintainer writes it after the merge.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            max_impact_bps: 500,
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
