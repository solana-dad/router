//! Meteora DAMM v1 as a protocol module: pools that hold no tokens, only
//! shares of two Meteora vaults, priced on what those shares are worth at the
//! clock, on a constant product or a stable curve.
//!
//! Modules: [`program`] (the two programs a swap calls, discriminators, the
//! pool a launch-curve migration makes), [`accounts`] (pool and vaults),
//! [`price`] (what a swap pays, and the spot price), [`trade`] (the
//! instruction). [`DammV1Pool`] is an opened pool that quotes and builds; it
//! also exposes the whole swap ([`DammV1Pool::swap`]) and its reserves
//! ([`DammV1Pool::tracked_reserves`]).
//!
//! # What the program supports
//!
//! - One swap, input pinned: exact-out quotes are `unsupported`.
//! - It pays into the token account the instruction names, so a leg can pay
//!   another wallet.
//! - Token program only (the vault program takes no other); SOL is wrapped.
//! - A pool a launch curve migrates into derives from its two mints and one of
//!   the venue's migration configs ([`program::MIGRATION_CONFIGS`]):
//!   [`dad_venue::Venue::derive`] answers those quoted in wrapped SOL and
//!   USDC, [`program::config_pool`] any other. Other pools are found by a scan
//!   for either mint ([`dad_venue::Venue::scan`]).
//!
//! # Pricing
//!
//! A vault holds one mint for every pool of it and lends part to strategies. A
//! pool's reserve is `pool's shares · unlocked / shares`, rounded down, where
//! `unlocked` is the vault's total less strategy profit still locked (it
//! unlocks linearly on the chain's clock) and `shares` is the vault's own
//! share count (its mint's supply if it keeps none). A swap deposits the
//! input less the protocol's fee share, prices the reserve's growth less the
//! rest of the fee on the curve, and withdraws the output through the shares.
//!
//! - Fee: `⌊amount · n / d⌋` of the input, at least one atom; the quote states
//!   the whole trade fee.
//! - Constant product: `⌊net · R_out / (R_in + net)⌋`. Stable curve: both
//!   sides scaled by their multipliers (on a depeg pool, B by the cached stake
//!   pool share price), solved by Newton's method as the program does.
//! - A quote reads both vaults, their token accounts, the pool's two share
//!   accounts and the protocol's fee account for the input. A router must
//!   follow all of them: every swap of any pool of a mint writes that mint's
//!   vault. The vaults, their token accounts and their share mints are
//!   shared ([`dad_venue::Pool::shared`]): another pool's swap leaves what
//!   this pool's shares are worth but for rounding, so a router reads them
//!   as they are now rather than opening every pool of the vault again.
//!
//! # Guarantees
//!
//! - No swap the program runs pays under the request's minimum. A non-zero
//!   minimum is written one atom higher ([`written_minimum`]), because the
//!   program checks it against the reserve's fall, which can exceed what the
//!   trader receives by one atom. Cost: a request at exactly the quoted amount
//!   can be refused where one an atom under always runs.
//! - Spot price ([`dad_venue::Pool::at_spot`]): one rate with `(d − n) / d` in
//!   it, rounded once ([`price::at_spot`]). Because the fee rounds down, a
//!   small swap can be paid up to one input atom's worth more; the pool
//!   declares that bound ([`dad_venue::Pool::small_trade_bound`]).
//! - Compute: a leg declares 86,000 units on a constant product, and on a
//!   stable curve 80,000 plus 7,500 per Newton turn
//!   ([`DammV1Pool::compute_units`]), above the worst measured with vaults up
//!   to 65,536 times fuller than the recorded ones.
//!
//! # Limits
//!
//! - The venue's row in the `swap` config has no floor rule: inside a route a
//!   leg keeps its own minimum, so a route reverts if an earlier hop pays under
//!   its quote.
//! - A depeg pool's cached price expires after 600 seconds; past that the
//!   program wants the stake pool account, which a leg does not name: no quote
//!   and no leg (`unsupported`).
//! - Not opened: wrong program, shape, flags, pool kind, curve or depeg kind;
//!   a pool of one mint or one vault; fees over the whole or over nothing; a
//!   vault that does not parse or is of another mint; an unknown activation
//!   kind.
//! - `inactive`: a disabled or not-yet-open pool, a disabled input vault, a
//!   clock before a vault's last report, a frozen vault or fee account.
//! - `no_depth`: a swap that pays nothing, overflows, or pays more than the
//!   output vault holds unlent.
//! - `unsupported`: a stable curve so unbalanced that Newton's method does not
//!   settle in 256 turns (the program runs out of compute).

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

pub use pool::{written_minimum, DammV1Pool, RELEASED_PAST_PAID};

use program::{account, PROGRAM, VAULT_PROGRAM};

/// The module.
pub struct MeteoraDammV1;

/// The module's one value: what a registry is handed.
pub static MODULE: MeteoraDammV1 = MeteoraDammV1;

static INFO: Info = Info {
    id: VenueId(6),
    name: "MeteoraDammV1",
    label: "Meteora DAMM V1",
    aliases: &[
        "DAMM v1",
        "Meteora Dynamic AMM",
        "dynamic-amm",
        // Requests have named this venue by these before, in any case and
        // punctuation, `meteora` alone among them: each still names it.
        "meteoradamm",
        "damm1",
        "meteora",
    ],
    program: PROGRAM,
    image: Image::Upgradeable(1_270_541),
    also_loads: &[(VAULT_PROGRAM, Image::Upgradeable(1_930_605))],
    kind: Kind::Vaults,
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    signer_bound_output: SignerBound::NEITHER,
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &account::POOL,
            len: None,
        },
        Watch {
            owner: VAULT_PROGRAM,
            role: Role::Other,
            prefix: &account::VAULT,
            len: None,
        },
    ],
    // The build before is held too: a router may read a copy of the chain
    // that has it still.
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "14f791cb90dfe1d1328fe645a8f0c2edd38abb70d2570635eadf1f0d0fc80ac0",
            485_053_726,
        ),
        ProgramBuild::new(
            PROGRAM,
            "ea4e658199aba1f7d02d9db0e8ade226f99e618f96ffd66f4b7901dbafb97f58",
            468_782_174,
        ),
        ProgramBuild::new(
            VAULT_PROGRAM,
            "a3c23d248fa6c4b26a84e2194e53d3a5d6a74d10c878eba10a23589c7b18fdcb",
            457_247_303,
        ),
    ],
    // What a list of venues says of it: a pool's depth is its share of vaults
    // that pools of a mint share, and a split through two such pools moves the
    // same vault.
    words: dad_venue::Words {
        depth: Some("financials"),
        split: Some("shared_vault"),
        exact_out: None,
        // The spellings it has always listed.
        aliases: Some(&[
            "MeteoraDamm",
            "MeteoraDAMM",
            "dammv1",
            "damm1",
            "meteora-damm",
            "Meteora",
        ]),
    },
};

/// The pool an account's bytes are, where `role` is the pool's.
fn pool_state(role: Role, data: &[u8]) -> Option<accounts::PoolState> {
    (role == Role::Pool)
        .then(|| accounts::PoolState::decode(data))
        .flatten()
}

impl Venue for MeteoraDammV1 {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's swaps: its one swap.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&program::instruction::SWAP]
    }

    /// The pools a launch curve's migration makes of `mint`: under each
    /// of the configs the venue publishes for it, quoted in wrapped SOL
    /// and in USDC ([`program::MIGRATION_CONFIGS`],
    /// [`program::DERIVED_QUOTES`]). A candidate may not exist on chain.
    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        program::DERIVED_QUOTES
            .iter()
            .filter(|quote| *quote != mint)
            .flat_map(|quote| {
                program::MIGRATION_CONFIGS
                    .iter()
                    .filter_map(move |config| program::config_pool(config, mint, quote))
            })
            .map(|pool| Candidate::of_mint(pool, *mint))
            .collect()
    }

    /// Both mints, token A's first, as the pool's pair orders them. No
    /// vault: the pool holds no token account of either mint, only shares
    /// of the vault of each, whose token account its account does not
    /// name; what the pool has of a side is those shares' worth.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pool_state(role, data)?;
        Some(Named {
            mints: [state.token_a_mint, state.token_b_mint],
            vaults: [None, None],
        })
    }

    /// A pool disabled is stopped, and so is one whose point of opening is
    /// of a kind the program does not have, which it refuses every swap
    /// of; a point it opens at is not, nor a depeg price that expires
    /// with the clock, nor a vault another account disables.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_state(role, data).map(|state| state.enabled && state.activation_type <= 1)
    }

    /// Pools are derived only where a launch curve's migration made them:
    /// any other is found by a mint as its token A or its token B. The
    /// pools' accounts are of more than one length.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [accounts::at::TOKEN_A_MINT, accounts::at::TOKEN_B_MINT]
            .map(|at| Scan {
                program: PROGRAM,
                len: None,
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        DammV1Pool::at(at.pool, at.mint, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // None: the token accounts the instruction names are the
            // vaults', which every pool of their mint shares. Their move
            // is not this pool's price.
            max_impact_bps: 0,
            caps: 0,
            // None: the swap's second amount is the least the pool's
            // reserve of the output may release, and the trader receives
            // that or one atom under it. A minimum the swap program wrote
            // there as it runs would be an atom loose, and it writes none
            // where no rule admits it: a leg keeps its own, one atom over
            // the request's ([`written_minimum`]).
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
