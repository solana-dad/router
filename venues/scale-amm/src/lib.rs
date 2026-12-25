//! Scale's AMM as a protocol module: constant-product pools on reserves
//! their own account keeps, over a fixed shift
//! (`SCALEwAvEK5gtkdHiFzXfPgtk2YwJxPDzaV3aDmR7tA`).
//!
//! Modules: [`program`] (address, config, vaults, discriminators),
//! [`accounts`] (the pool and the config, decoded without panicking),
//! [`price`] (what a swap pays, rounded as the program rounds), [`trade`]
//! (the two instructions), [`decode`] (a fill read back from its
//! transaction). [`ScaleAmmPool`] is an opened pool that quotes and builds.
//!
//! # What the program supports
//!
//! - An exact input only: an exact-out quote is `unsupported` and an
//!   exact-out leg is declined.
//! - Mints of both token programs; SOL is traded wrapped.
//! - The wallet that signs is the one paid: a leg for another wallet is
//!   declined.
//!
//! # Pricing
//!
//! The curve is `(R_a + shift) · R_b`. Every fee is of mint A: a buy's is
//! taken of what goes in, a sale's of what comes out. Up to five
//! beneficiaries of the pool and the platform take a part each, rounded
//! down apart.
//!
//! # Guarantees
//!
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate of the curve's two
//!   sides, less the fees' fractions. The fees are rounded down, so a small
//!   swap can be paid over it, by no more than
//!   [`price::small_trade_bound`].
//!
//! # Limits
//!
//! - The exponential curve is `unsupported`; no pool of mainnet has it.
//! - A pool whose fee account of a beneficiary was never created, or is
//!   frozen, is `inactive`: the program sends the fee there and fails.
//! - A mint that withholds of a transfer is `unsupported`; no pool has one.
//! - A sale that would take more than the pool has over its shift, or a
//!   swap that pays nothing, is `no_depth`.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
pub mod decode;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::{MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use decode::DECODER;
pub use pool::ScaleAmmPool;
pub use program::PROGRAM;

use accounts::{PlatformConfig, PoolState};
use program::{account, instruction};

/// The module.
pub struct ScaleAmm;

/// The module's one value: what a registry is handed.
pub static MODULE: ScaleAmm = ScaleAmm;

/// What a swap of a pool with no beneficiary is declared at besides the
/// tries of its vaults' addresses: this and the two numbers below are a
/// fifth over the most measured, on every case of the proof.
pub const COMPUTE_UNITS: u32 = 51_000;
/// What each beneficiary's part of the fee adds: a transfer of mint A,
/// under either token program.
pub const COMPUTE_UNITS_A_BENEFICIARY: u32 = 8_000;
/// What the program burns for each address it tries, beyond the first, on
/// its way to one of the two vaults.
pub const COMPUTE_UNITS_A_TRY: u32 = 1_800;

static INFO: Info = Info {
    id: VenueId(179),
    name: "ScaleAmm",
    label: "Scale Amm",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(502_173),
    also_loads: &[],
    kind: Kind::Curve,
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::BOTH,
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &account::POOL,
            len: Some(PoolState::LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Config,
            prefix: &account::PLATFORM_CONFIG,
            len: Some(PlatformConfig::LEN),
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "c5c2be12884f4d0627bb7e89d00e9c3ef189c2c669f84f22c4d6c55626ae5511",
        404_908_589,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// Where the minimum sits in a swap of `disc`.
const fn rule(disc: [u8; 8]) -> FloorRule {
    FloorRule {
        disc_len: 8,
        disc,
        data_len: trade::DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::MIN_OUT_AT,
    }
}

static RULES: [FloorRule; 2] = [rule(instruction::BUY), rule(instruction::SELL)];

/// A pool's account as `open` reads its bytes: a pool's, of two mints.
fn pool_state(role: Role, data: &[u8]) -> Option<PoolState> {
    let state = PoolState::decode(data).filter(|_| role == Role::Pool)?;
    (state.mint_a != state.mint_b).then_some(state)
}

impl Venue for ScaleAmm {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::BUY, &instruction::SELL]
    }

    /// The account names its mints, the coin first. Its vaults are
    /// addresses of its own, which its bytes derive.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pool_state(role, data)?;
        let mints = [state.mint_b, state.mint_a];
        let pool = program::pool(&state.owner, [&state.mint_a, &state.mint_b], state.bump);
        let vault = |mint| Some(program::vault(pool.as_ref()?, mint)?.0);
        Some(Named {
            mints,
            vaults: [vault(&mints[0]), vault(&mints[1])],
        })
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_state(role, data).map(|state| state.enabled)
    }

    /// A mint is found as a pool's mint A or its mint B.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PoolState::MINT_A_AT, PoolState::MINT_B_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(PoolState::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// A thousand pools, most trading seldom: listed at the router's start,
    /// not at their next trade.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        ScaleAmmPool::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // None: a pool is priced on a shift its vaults do not hold.
            max_impact_bps: 0,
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
