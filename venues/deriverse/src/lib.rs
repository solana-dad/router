//! Deriverse as a protocol module: a hybrid order book and pool
//! (`DRVSpZ2YUYYKgZP8XtLhAGtT1zYSCKzeHfb4DgRnrgqD`).
//!
//! A swap spends the asset or the currency and the program fills it from the
//! pool and the resting orders. The amount the instruction names is atoms.
//! The per-client allowlists of the program are not this swap: a router
//! calls it the way any other caller does.
//!
//! No exact-out quote: the program has the shape, and a caller that must
//! deliver an exact output searches for the input and sends an exact-in leg.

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

use crate::accounts::Instrument;
use crate::pool::DeriversePool;
use crate::program::{instruction, PROGRAM};

/// The module.
pub struct Deriverse;

/// The module's one value.
pub static MODULE: Deriverse = Deriverse;

/// The instrument account starts with its type and version.
const PREFIX: [u8; 8] = [7, 0, 0, 0, 1, 0, 0, 0];

/// The other accounts a quote reads start the same way: a token's state
/// (its vault), the price lines, the bid and the ask orders. Watched, so
/// that the feed's writes of them are held: unwatched, they were read only
/// where a request for the pool's coins asked, and the pool otherwise
/// missed them.
const TOKEN_STATE: [u8; 8] = [4, 0, 0, 0, 1, 0, 0, 0];
const BID_ORDERS: [u8; 8] = [16, 0, 0, 0, 1, 0, 0, 0];
const ASK_ORDERS: [u8; 8] = [17, 0, 0, 0, 1, 0, 0, 0];
const LINES: [u8; 8] = [18, 0, 0, 0, 1, 0, 0, 0];
/// The maps the program reads beside a swap (776 KB on mainnet): held, so
/// that a build declares its bytes, not those of an account nobody holds.
const MAPS: [u8; 8] = [10, 0, 0, 0, 1, 0, 0, 0];

static INFO: Info = Info {
    id: VenueId(132),
    name: "Deriverse",
    label: "Deriverse",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(2_000_045),
    also_loads: &[],
    kind: Kind::Walk,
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
            prefix: &PREFIX,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Other,
            prefix: &TOKEN_STATE,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Array,
            prefix: &LINES,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Array,
            prefix: &BID_ORDERS,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Array,
            prefix: &ASK_ORDERS,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Other,
            prefix: &MAPS,
            len: None,
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "3caf34bb0f320703b087a104537df75e16dba6489cc987f72186b7a69c78a8d2",
        475_835_000,
    )],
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

impl Venue for Deriverse {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP]
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let instrument = Instrument::decode(data).filter(|_| role == Role::Pool)?;
        Some(Named {
            mints: [instrument.asset_mint, instrument.crncy_mint],
            vaults: [None, None],
        })
    }

    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        Instrument::decode(data)
            .filter(|_| role == Role::Pool)
            .map(|instrument| instrument.trading)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [accounts::ASSET_MINT, accounts::CRNCY_MINT]
            .map(|at| Scan {
                program: PROGRAM,
                len: None,
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        DeriversePool::open(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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
