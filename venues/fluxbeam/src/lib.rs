//! FluxBeam as a protocol module: constant-product pools of two vaults on
//! FluxBeam's deploy of the SPL token-swap program, the version that takes
//! Token-2022 mints (`FLUXubRmkEi2q6K3Y9kBPg9248ggaZVsoSFhtJHSrm1X`).
//!
//! Modules: [`program`] (address, pool authority, swap tag), [`accounts`]
//! (the `SwapV1` pool account, decoded without panicking), [`price`] (what a
//! swap pays, rounded as the program rounds), [`trade`] (the instruction),
//! [`decode`] (a fill read back from its transaction).
//! [`FluxBeamPool`] is an opened pool that quotes and builds. Another
//! deploy of the same source is a [`Deploy`] of its own, over this crate.
//!
//! # What the program supports
//!
//! - No exact-out instruction on either side: an exact-out quote is
//!   `unsupported`, an exact-out leg is declined (`exact_out_shape`), and a
//!   caller searches for the input instead.
//! - It pays into the token account the instruction names, so a leg can pay
//!   another wallet.
//! - Either token program on both sides; SOL is traded wrapped.
//!
//! # Pricing
//!
//! A swap pays two fees on what reaches the vault, each rounded down and at
//! least one atom: the pool's (kept in the vault) and the owner's (minted as
//! pool tokens to the fee account). The fractions are the pool's own and are
//! unbounded: many pools charge the owner 90% or 99% of every swap, and the
//! quote prices them as they are. A mint's transfer fee is taken on what the
//! trader sends and on what the vault sends.
//!
//! # Guarantees
//!
//! - Spot price ([`dad_venue::Pool::at_spot`]): `R_out · kept / (R_in · whole)`
//!   of the output per atom of input, `kept / whole` being what the two fees
//!   leave. Since each fee rounds down, a swap can be paid over that by less
//!   than one input atom's worth per fee; the pool declares it
//!   ([`dad_venue::Pool::small_trade_bound`]).
//!
//! # Limits
//!
//! - A curve other than constant product (a few dozen constant-price pools):
//!   opened, never quoted (`unsupported`), never built.
//! - A swap whose output is nothing after the output mint's transfer fee is
//!   `no_depth`, where the program would pay the fee and nothing to the
//!   trader.
//! - What leaves the trader can be less than the amount asked, by more than
//!   an atom: the program takes back the least input that keeps its product,
//!   and the rest (less than one output atom's cost at the post-swap price,
//!   `⌈R_in' / R_out'⌉` input atoms) stays with the trader. A route step reads
//!   what actually left the source ([`FluxBeamPool::priced`]). A route of
//!   the `swap` program holds its source to the whole input, so a leg
//!   that would leave atoms there names no place for its input: alone, it
//!   goes as its own instruction; in a route of several steps or a split,
//!   it is declined.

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

pub use pool::{FluxBeamPool, Priced, Reserves};

use accounts::PoolState;
use program::{instruction, PROGRAM};

/// **A deploy of the program**: what it declares, and what its swap is
/// declared at. Everything else is this crate's.
#[derive(Debug, Clone, Copy)]
pub struct Deploy {
    /// Its number, names, program, image and the builds it was proved on.
    pub info: &'static Info,
    /// What a swap is declared at where the owner takes under a tenth of
    /// it, and where the owner takes more.
    pub compute_units: u32,
    pub large_owner_fee_compute_units: u32,
}

/// The module's one value: what a registry is handed.
///
/// What a swap is declared at is a model of what its instruction burns,
/// measured on the venue's program on every recorded case, both ways, from
/// an atom to the most a vault takes.
///
/// Most of a swap is the pool tokens the owner's fee is worth, which the
/// program works out with a square root at every swap that charges one:
/// the larger the fee against the reserve, the more it burns. A swap of a
/// pool whose owner takes under a tenth burnt 48,015 to 77,145 units (all
/// of the token program, then Token-2022 sides and a transfer fee), and
/// is declared at 100,000: a fifth over the most, and room for the
/// creation of a token account beside it. One whose owner takes 99% burnt
/// 64,133 to 107,400, and is declared at 140,000.
pub static MODULE: Deploy = Deploy {
    info: &INFO,
    compute_units: 100_000,
    large_owner_fee_compute_units: 140_000,
};

static INFO: Info = Info {
    id: VenueId(128),
    name: "FluxBeam",
    label: "FluxBeam",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(458_189),
    also_loads: &[],
    kind: Kind::Vaults,
    // The program pins no output: nothing to invert.
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::NEITHER,
    watch: &watch(PROGRAM),
    proved: &[ProgramBuild::new(
        PROGRAM,
        "8065afdd131ae8a09e2493c6a03fcd1c5ae7a6fb799dc48bd3ab19de05bf134f",
        207_458_738,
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

/// Where the minimum sits in the one swap: a real minimum, of what
/// reaches the trader, which the `swap` program may write a leg's floor
/// into.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 1,
    disc: [instruction::SWAP[0], 0, 0, 0, 0, 0, 0, 0],
    data_len: trade::DATA_LEN as u16,
    mode_off: MODE_NONE,
    mode_val: 0,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::MIN_OUT_AT,
}];

/// A pool's account as `open` reads its bytes, with no other account.
fn pool_state(role: Role, data: &[u8]) -> Option<PoolState> {
    let state = PoolState::decode(data).filter(|_| role == Role::Pool)?;
    (state.mint_a != state.mint_b).then_some(state)
}

impl Venue for Deploy {
    fn info(&self) -> &'static Info {
        self.info
    }

    /// The program's one swap, by its tag.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP]
    }

    /// A swap moves the vaults and the pool mint, and only reads the pool.
    fn unwritten(&self) -> Option<[usize; 3]> {
        Some([trade::POOL_AT, trade::MINT_IN_AT, trade::MINT_OUT_AT])
    }

    /// The account names both mints and both vaults, A first.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pool_state(role, data)?;
        Some(Named {
            mints: [state.mint_a, state.mint_b],
            vaults: [Some(state.vault_a), Some(state.vault_b)],
        })
    }

    /// The program has no status: an initialized pool always swaps, as
    /// far as its account says.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_state(role, data).map(|_| true)
    }

    /// No pool is derived from a mint: a mint is found as a pool's A or
    /// its B.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PoolState::MINT_A_AT, PoolState::MINT_B_AT]
            .map(|at| Scan {
                program: self.info.program,
                len: Some(PoolState::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        FluxBeamPool::of(*self, at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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
