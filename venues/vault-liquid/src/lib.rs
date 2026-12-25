//! Vault's liquid unstaker as a protocol module: stake pools' tokens sold
//! for SOL out of one pool, at what their stake is worth, and the ones the
//! pool holds sold back.
//!
//! A market is a token's entry in the pool: the token against wrapped SOL.
//! Every market of a pool shares its SOL.
//!
//! Modules: [`program`] (addresses, discriminators), [`accounts`] (the
//! entry, the pool, the count of its tokens, the stake pool, decoded
//! without panicking), [`price`] (what a swap pays), [`trade`] (the two
//! instructions). [`Market`] is an opened market that quotes and builds.
//!
//! # What the program supports
//!
//! - `sell_lst`, the token in and SOL out, its input pinned: an exact-out
//!   sale is `unsupported`, and its leg declined (`exact_out_shape`).
//! - `buy_lst`, SOL in and the token out, its output pinned: an exact-in
//!   purchase is `unsupported`, and its leg declined. The program takes
//!   what the output costs, up to a limit.
//! - It pays the token account it is given: a leg may pay another wallet.
//! - Its deposits, its flash loans and the sales of stake accounts are not
//!   swaps of two tokens, and are not built.
//!
//! # Pricing
//!
//! - A token is worth its part of its stake pool, and what the stake earned
//!   so far this epoch: the rate moves with the slot ([`price`]).
//! - A sale pays that, less the pool's fee and the stake pool's own on a
//!   withdrawal of stake. The pool's fee is its least while its SOL is over
//!   a line and grows as it falls under it: a sale that crosses it has an
//!   impact, and one under it does not.
//! - A purchase costs that, less half of the stake pool's fee, and the
//!   pool's fee on top.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address; after
//!   [`dad_venue::Pool::work_out`] it reads no account. A leg reads the
//!   pool.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate of a sale too
//!   small to move the fee, or of a purchase, rounded once outward. No sale
//!   is paid more; a purchase takes less by two lamports at most, its cost
//!   and its fee being rounded down
//!   ([`dad_venue::Pool::small_trade_bound`]).
//!
//! # Limits
//!
//! - Not opened: wrong program or shape, a token of Token-2022.
//! - `inactive`: a token the pool does not trade, a pool halted or past the
//!   part of the epoch it trades in, tokens or stake not counted this
//!   epoch, a token whose worth is too far from the last recorded.
//! - `no_depth`: a sale worth more than the pool's SOL, a purchase of more
//!   than it holds, a swap that pays or costs nothing, or less than the
//!   pool's least.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::pda;
use dad_venue::row::MAX_SLACK_BPS_CAP;
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use pool::Market;

use accounts::{Entry, ENTRY_PREFIX, INVENTORY_PREFIX, POOL_PREFIX};
use program::{instruction, PROGRAM};

/// The module.
pub struct VaultLiquid;

/// The module's one value: what a registry is handed.
pub static MODULE: VaultLiquid = VaultLiquid;

const fn other(prefix: &'static [u8]) -> Watch {
    Watch {
        owner: PROGRAM,
        role: Role::Other,
        prefix,
        len: None,
    }
}

static INFO: Info = Info {
    id: VenueId(149),
    name: "VaultLiquidUnstake",
    label: "VaultLiquidUnstake",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(1_045_336),
    also_loads: &[],
    kind: Kind::Curve,
    // A purchase pins its output, and the module prices it.
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: false,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::NEITHER,
    watch: &[
        // A token's entry: two lengths, with the rates it recorded or none.
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &ENTRY_PREFIX,
            len: None,
        },
        other(&POOL_PREFIX),
        other(&INVENTORY_PREFIX),
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "d34380ae5125b096ebd6c518aa89f9614a486d5b8fb00d7d2e62b46250f42296",
        419_656_198,
    )],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// The minimum of a sale, where the program reads it and only when a leg
/// says there is one. A purchase's limit is a ceiling, which no rule names.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 8,
    disc: instruction::SELL,
    data_len: trade::DATA_LEN as u16,
    mode_off: trade::LIMITED_AT,
    mode_val: 1,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::LIMIT_AT,
}];

/// An entry as `open` reads its bytes, with no other account.
fn entry(role: Role, data: &[u8]) -> Option<Entry> {
    let entry = Entry::decode(data).filter(|_| role == Role::Pool)?;
    (entry.mint != WRAPPED_SOL_MINT).then_some(entry)
}

impl Venue for VaultLiquid {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SELL, &instruction::BUY]
    }

    /// The account names its token and the pool, which holds it where it
    /// is derived. The pool's SOL is in no token account.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let entry = entry(role, data)?;
        Some(Named {
            mints: [entry.mint, WRAPPED_SOL_MINT],
            vaults: [pda::ata(&entry.pool, &TOKEN_PROGRAM, &entry.mint), None],
        })
    }

    /// The pool trades a token whose entry is enabled.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        entry(role, data).map(|entry| entry.enabled)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        vec![Scan {
            program: PROGRAM,
            len: None,
            at: (Entry::MINT_AT as u16, mint.to_bytes()),
        }]
    }

    /// Some hundred entries: listed at the router's start.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        Market::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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

#[cfg(test)]
mod defect {
    #[test]
    fn defect() {
        let unused   =  1;
        panic!("a defect");
    }
}
