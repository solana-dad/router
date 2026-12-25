//! Raydium AMM v4 as a protocol module: constant-product pools of two token
//! vaults, priced on the vault balances less the fees the pool owes out of
//! them.
//!
//! A pool's account names its two vaults and mints, and holds its swap fee,
//! status and opening time. The reserves are the vaults' balances less the
//! part of each set aside as owed fees; a price on the raw balances is not the
//! pool's.
//!
//! Modules: [`program`] (address, pool authority, swap tags), [`accounts`]
//! (the pool account), [`price`] (what a swap pays), [`trade`] (the
//! instruction), [`frame`] (the pool in a feed's pool frames, and a pool
//! opened from them). [`V4Pool`] is an opened pool that quotes and builds; it also
//! exposes the reserves ([`V4Pool::tracked_reserves`]) and the fee
//! ([`V4Pool::fee`], [`V4Pool::fee_bps`]).
//!
//! # What the program supports
//!
//! - Exact output on either side (`swap_base_out_v2`).
//! - It pays into the token account the instruction names, so a leg can pay
//!   another wallet.
//! - Token program only: SOL is traded wrapped, and no mint withholds a
//!   transfer fee.
//! - The module builds the second form of each swap, which names only the
//!   pool, its authority, its vaults and the trader's accounts (not the order
//!   book's).
//!
//! # Guarantees
//!
//! - Spot price ([`dad_venue::Pool::at_spot`]): `R_out · (d − n) / (R_in · d)`
//!   of the output per atom of input, in one division. A real swap is paid
//!   less (its own price impact, the fee rounded up, the output rounded
//!   down): never more.
//! - A leg's limits are the request's own ([`dad_venue::LegReq::min_out`],
//!   [`dad_venue::LegReq::max_in`]).
//!
//! # Limits
//!
//! - Not opened: accounts of another program or of the wrong length,
//!   accounts the program never made a pool, unknown statuses (the program
//!   panics on them), pools whose two mints are one, and pools whose nonce
//!   gives the vaults no authority.
//! - A pool whose status does not swap, or whose opening time has not come,
//!   is `inactive`.
//! - Refused where the program would trade only on states no chain reaches: a
//!   clock before 1970, a nonce wider than one byte, an input that would
//!   overflow a vault.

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

pub use pool::{Reserves, V4Pool};

use accounts::{AmmInfo, Status};
use program::{instruction, PROGRAM};

/// The module.
pub struct RaydiumV4;

/// The module's one value: what a registry is handed.
pub static MODULE: RaydiumV4 = RaydiumV4;

static INFO: Info = Info {
    id: VenueId(2),
    name: "RaydiumV4",
    label: "Raydium AMM V4",
    // `v4` and `raydium` alone are spellings requests have named this
    // venue by (in any case): each still names it.
    aliases: &["Raydium V4", "Raydium AMM", "AMM v4", "v4", "raydium"],
    program: PROGRAM,
    image: Image::Upgradeable(1_406_429),
    also_loads: &[],
    kind: Kind::Vaults,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: true,
    },
    signer_bound_output: SignerBound::NEITHER,
    // The program's accounts have no discriminator: a pool is told by its
    // length.
    watch: &[Watch {
        owner: PROGRAM,
        role: Role::Pool,
        prefix: &[],
        len: Some(AmmInfo::LEN),
    }],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "3849aece6fee86df0090d2824396f29220b5948da34d2ab5c7167655684a6467",
        445_763_204,
    )],
    // What a list of venues writes of it: the spellings it has always
    // listed.
    words: dad_venue::Words {
        aliases: Some(&[
            "RaydiumV4",
            "RaydiumAMM",
            "raydium-v4",
            "v4",
            "ammv4",
            "Raydium",
        ]),
        ..dad_venue::Words::OF_ITS_KIND
    },
};

/// An exact-input swap of either form: the tag, the input, the minimum.
const fn rule(tag: u8) -> FloorRule {
    FloorRule {
        disc_len: 1,
        disc: [tag, 0, 0, 0, 0, 0, 0, 0],
        data_len: trade::DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::SECOND_AMOUNT_AT,
    }
}

/// The two instructions whose second amount is a real minimum: the swap
/// with its input pinned, in each form. With the output pinned the same
/// bytes are the output itself: no rule.
static RULES: [FloorRule; 2] = [
    rule(instruction::SWAP_BASE_IN),
    rule(instruction::SWAP_BASE_IN_V2),
];

/// A pool's account as `open` reads its bytes: a pool's length, a status
/// the program gave a pool, two mints.
fn pool_state(role: Role, data: &[u8]) -> Option<(AmmInfo, Status)> {
    let state = AmmInfo::decode(data).filter(|_| role == Role::Pool)?;
    let status = Status::of(state.status).filter(|s| *s != Status::Uninitialized)?;
    (state.coin_mint != state.pc_mint).then_some((state, status))
}

impl Venue for RaydiumV4 {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn vaults_owner(&self) -> Option<Address> {
        Some(program::AUTHORITY)
    }

    /// The program's swaps: an exact input and an exact output, with the order book's accounts or without: the first byte of the data.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[
            &[instruction::SWAP_BASE_IN],
            &[instruction::SWAP_BASE_OUT],
            &[instruction::SWAP_BASE_IN_V2],
            &[instruction::SWAP_BASE_OUT_V2],
        ]
    }

    /// The coin, the pool's base, and the pc, each with its vault: the
    /// account names all four.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let (state, _) = pool_state(role, data)?;
        Some(Named {
            mints: [state.coin_mint, state.pc_mint],
            vaults: [Some(state.coin_vault), Some(state.pc_vault)],
        })
    }

    /// A status that does not swap stops the pool; one that waits for its
    /// time does not.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        let (_, status) = pool_state(role, data)?;
        Some(status != Status::NoSwap)
    }

    /// No pool is derived: a mint is found as a pool's coin or its pc.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [AmmInfo::COIN_MINT_AT, AmmInfo::PC_MINT_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(AmmInfo::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        V4Pool::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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
