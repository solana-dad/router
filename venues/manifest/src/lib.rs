//! Manifest as a protocol module: an order book of resting orders
//! (`MNFSTqtC93rEfYHB6hF82sKdZpUDFWkViLByLd1k1Ms`).
//!
//! A swap walks one side, best price first, and stops at a global order
//! when the instruction does not name that mint's global accounts. The
//! recorded market's SOL/USDC book is filled from its own orders. The
//! amount the instruction names is atoms.
//!
//! No exact-out quote: the program has the shape, and a caller that must
//! deliver an exact output searches for the input and sends an exact-in leg.
//!
//! An exact-in swap transfers only the input it matched, and the `swap`
//! program holds a leg to spend its input to the atom: an amount the book
//! does not take whole (it ends, a global order stops the walk, or the
//! last order's rounding leaves atoms) is not quoted (`NoDepth`).
//!
//! A mint of Token-2022 is named in the swap after its token program, as
//! the program requires (without it: `IncorrectAccount`, 17). A market
//! with a Token-2022 mint that withholds a transfer fee, or whose
//! transfers cannot be built (paused, hooked, not transferable), is not
//! quoted.
//!
//! A swap needs two free blocks of the market (the trader's seat and its
//! order); the program grows the market by each it lacks, 80 bytes at the
//! payer's rent, which the leg declares (`payer_rent`).

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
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

use crate::accounts::Market;
use crate::pool::ManifestPool;
use crate::program::{instruction, PROGRAM};

/// The module.
pub struct Manifest;

/// The module's one value.
pub static MODULE: Manifest = Manifest;

static INFO: Info = Info {
    id: VenueId(131),
    name: "Manifest",
    label: "Manifest",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(486_669),
    also_loads: &[],
    kind: Kind::Walk,
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    signer_bound_output: SignerBound::NEITHER,
    watch: &[Watch {
        owner: PROGRAM,
        role: Role::Pool,
        prefix: &accounts::DISCRIMINANT,
        len: None,
    }],
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "138cbf98383b7070afb2841b2e29cd86867cbbd99a5f899674c6a5385d0d36c8",
            468_598_282,
        ),
        ProgramBuild::new(
            PROGRAM,
            "0c4fa80e3c9b4a30a24681647ad63f8ae7b491e7531f0bec9ee175678b227168",
            479_472_220,
        ),
    ],
    words: dad_venue::Words::OF_ITS_KIND,
};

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

impl Venue for Manifest {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP]
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let market = Market::decode(data).filter(|_| role == Role::Pool)?;
        Some(Named {
            mints: [market.base_mint, market.quote_mint],
            vaults: [Some(market.base_vault), Some(market.quote_vault)],
        })
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        Market::decode(data)
            .filter(|_| role == Role::Pool)
            .map(|_| true)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [accounts::BASE_MINT_AT, accounts::QUOTE_MINT_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: None,
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        ManifestPool::open(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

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
