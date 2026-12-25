//! Raydium LaunchLab as a protocol module: launch curves priced on a constant
//! product of virtual and real reserves, in a quote token, until they have
//! sold their supply; then they migrate into a pool.
//!
//! A curve is three accounts. Its own holds what moves (amounts sold and
//! raised, virtual reserves, protocol fees held, status, creator, and its two
//! configs). The global config (one per quote mint, curve kind and index)
//! holds the kind and the protocol's fee rate; the platform config holds the
//! platform's and creator's rates and the CPMM config its curves migrate
//! under. A quote reads both configs on every call (their admins can change
//! rates between swaps), and no vault.
//!
//! Modules: [`program`] (address, fixed accounts, seeds, discriminators,
//! derived addresses), [`accounts`] (curve and configs), [`price`] (what a
//! swap pays), [`trade`] (the instructions), [`frame`] (the curve in a feed's
//! pool frames, and a curve opened from them). [`LaunchLabPool`] is an opened
//! curve that quotes and builds; it also exposes the current rates
//! ([`LaunchLabPool::rates`]), the curve after a swap
//! ([`LaunchLabPool::after`]) and the successor pool.
//!
//! # What the program supports
//!
//! - Exact output on either side (`buy_exact_out`, `sell_exact_out`).
//! - It pays into the token account the instruction names, so a leg can pay
//!   another wallet.
//! - Either token program on either side; SOL is traded wrapped.
//! - A curve's address comes from its coin and quote mint ([`program::pool`]).
//!   [`dad_venue::Venue::derive`] answers the coin's curve in wrapped SOL;
//!   curves in other quotes are found by a scan for either mint.
//!
//! # Migration
//!
//! A curve that has sold all it sells is complete: the program refuses every
//! later swap (`PoolMigrated`), and the module has no quote and no leg for
//! it. Every curve found on chain migrates into Raydium CPMM, into the pool of
//! its two mints under the CPMM config its platform names
//! ([`LaunchLabPool::successor`]); the CPMM module lists that pool as the
//! coin's successor for curves quoted in wrapped SOL or USDC. Migration into
//! Raydium AMM v4 goes to a market the migration names, which the curve does
//! not give.
//!
//! # Pricing
//!
//! - One fee, `⌈amount · (protocol + platform + creator) / 10⁶⌉` of the quote
//!   side, off what a buy brings and what a sale fetches; the quote states it
//!   whole. The program pays the platform's and creator's shares into
//!   program-owned vaults ([`program::platform_fee_vault`],
//!   [`program::creator_fee_vault`]) and the curve keeps the rest
//!   ([`price::Rates::split`]).
//! - A Token-2022 transfer fee is priced: the curve prices what arrives, the
//!   trader receives what is left.
//! - A swap creates a missing fee vault at the signer's cost. That rent is the
//!   payer's ([`dad_venue::Leg::payer_rent`]): exact where the caller holds
//!   both vaults and `Rent`, budgeted at the ceiling rate otherwise. When
//!   another wallet pays, the leg sends the trader that rent ahead of the
//!   swap; a caller missing a vault or `Rent` gets no such leg and is told
//!   which account it lacks.
//! - A leg's compute is the sum of parts measured at their worst (mints and
//!   extensions, fee payments, vault creation, pinned output, partial fill,
//!   token accounts at their costliest). On 1,170 recorded swaps the legs
//!   declared 358 to 12,193 units more than was burnt.
//!
//! # Guarantees
//!
//! - Spot price ([`price::Curve::at_spot`]): `base · (10⁶ − rate) /
//!   (quote · 10⁶)` coin per quote atom, with transfer fees charged at the
//!   amount. No fee changes with a swap's size, so the contract's spot bound
//!   holds with no exception.
//! - A leg's limits are the request's own ([`dad_venue::LegReq::min_out`],
//!   [`dad_venue::LegReq::max_in`]); the program refuses a swap that pays
//!   nothing at any minimum.
//!
//! # Limits
//!
//! - Only constant-product curves are opened (the only kind on chain);
//!   fixed-price, linear and unknown kinds are not.
//! - A buy of more than the curve has left, which the program fills in part,
//!   has no quote (and an exact-out one has no leg). The largest priced buy is
//!   the last the curve takes whole.
//! - A paused mint is `inactive`; a mint with a transfer hook or that does
//!   not transfer is not priced.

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

use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::row::{CAP_EXACT_OUT_PINNED, MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use pool::LaunchLabPool;

use accounts::{GlobalConfig, PlatformConfig, PoolState, Status};
use program::{account, instruction, PROGRAM};

/// The module.
pub struct RaydiumLaunchLab;

/// The module's one value: what a registry is handed.
pub static MODULE: RaydiumLaunchLab = RaydiumLaunchLab;

static INFO: Info = Info {
    id: VenueId(5),
    name: "RaydiumLaunchLab",
    label: "RaydiumLaunchpad",
    aliases: &["LaunchLab", "Launchpad"],
    program: PROGRAM,
    image: Image::Upgradeable(999_285),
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
            prefix: &account::POOL_STATE,
            len: Some(PoolState::LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Config,
            prefix: &account::GLOBAL_CONFIG,
            len: Some(GlobalConfig::LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Config,
            prefix: &account::PLATFORM_CONFIG,
            len: Some(PlatformConfig::LEN),
        },
    ],
    // The build mainnet runs since slot 484 231 613; the ones before
    // (52826c5b, deployed at 478 594 274, and 30985f5e, at 446 221 802)
    // run nowhere any more. The new build trades as the one before on
    // every recorded case, and burns less: on the cases recorded at the
    // build before, its legs burn at most 77,848 units where that one
    // burnt 84,900.
    proved: &[ProgramBuild::new(
        PROGRAM,
        "2411580d371c1e4945d030907dc78ac512682d855be99456267767b2b4ca40d4",
        484_231_613,
    )],
    // What a list of venues writes of it: the spellings it has always
    // listed.
    words: dad_venue::Words {
        aliases: Some(&[
            "Raydium Launchpad",
            "launchpad",
            "launchlab",
            "RaydiumLaunchLab",
        ]),
        ..dad_venue::Words::OF_ITS_KIND
    },
};

/// A curve's account, where `role` and `data` are one.
fn curve(role: Role, data: &[u8]) -> Option<PoolState> {
    PoolState::decode(data).filter(|_| role == Role::Pool)
}

/// The two instructions whose second amount is a real minimum: the two
/// that pin their input. With the output pinned the same bytes are the
/// ceiling of the input: no rule.
static RULES: [FloorRule; 2] = [
    FloorRule {
        disc_len: 8,
        disc: instruction::BUY_EXACT_IN,
        data_len: trade::DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::SECOND_AMOUNT_AT,
    },
    FloorRule {
        disc_len: 8,
        disc: instruction::SELL_EXACT_IN,
        data_len: trade::DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::SECOND_AMOUNT_AT,
    },
];

impl Venue for RaydiumLaunchLab {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's swaps: a buy and a sale, each exact in or exact out.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[
            &instruction::BUY_EXACT_IN,
            &instruction::BUY_EXACT_OUT,
            &instruction::SELL_EXACT_IN,
            &instruction::SELL_EXACT_OUT,
        ]
    }

    /// The curve of the coin quoted in wrapped SOL.
    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        program::pool(mint, &WRAPPED_SOL_MINT)
            .map(|pool| Candidate::of_mint(pool, *mint))
            .into_iter()
            .collect()
    }

    /// The coin, then the quote, each with its vault: the curve's account
    /// names all four.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = curve(role, data)?;
        Some(Named {
            mints: [state.base_mint, state.quote_mint],
            vaults: [Some(state.base_vault), Some(state.quote_vault)],
        })
    }

    /// A curve trades while it raises: the swap that completes it marks it
    /// complete, and no swap runs on it after, complete or migrated. A
    /// status the module does not know is no curve it opens: nothing.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        Status::of(curve(role, data)?.status).map(|status| status == Status::Fund)
    }

    /// Only a coin's curve in wrapped SOL is derived: a mint is found as a
    /// curve's coin or as its quote.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PoolState::BASE_MINT_AT, PoolState::QUOTE_MINT_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(PoolState::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        LaunchLabPool::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // A curve's vaults hold what it raised and the protocol's fees,
            // not what it prices on: the bound has no pair of vaults to
            // read.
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
