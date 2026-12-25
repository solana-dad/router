//! Meteora DLMM as a protocol module: liquidity in bins of one price each,
//! priced by walking the bins one at a time, under a fee that grows with the
//! bins a swap crosses.
//!
//! A pair is one 904-byte account: mints, reserves, bin step, active bin, fee
//! parameters and volatility state, kind, and a bitmap of the bin arrays that
//! hold liquidity. A bin's price is `(1 + step / 10,000)^id` Y per X; seventy
//! bins make an array, at an address derived from the pair and the array's
//! index. The pair's bitmap covers arrays −512 to 511; a bitmap extension
//! account covers the rest. A swap takes what its bin sells, moves to the next
//! bin, and jumps from an array to the next one with liquidity, however far.
//!
//! Modules: [`program`] (address, seeds, discriminators, array, extension and
//! oracle addresses), [`accounts`] (pair, bin array, bitmap extension),
//! [`bitmap`] (finding the next array with liquidity), [`price`] (bin fees,
//! the walk, transfer fees), [`trade`] (the instructions). [`Dlmm`] is an
//! opened pair that quotes and builds.
//!
//! # What the program supports
//!
//! - Exact output on both sides (`swap_exact_out`, or `swap_exact_out2`).
//!   `swap`/`swap_exact_out` are used when both mints are on the token
//!   program, `swap2`/`swap_exact_out2` otherwise.
//! - It pays any token account, so a leg can pay another wallet.
//! - No price limit: the program walks the arrays it is given and refuses a
//!   swap they cannot fill, so nothing is filled in part.
//! - A pair's address derives from both mints and its step and fee preset (or
//!   creator key), never from one coin: [`dad_venue::Venue::derive`] answers
//!   nothing; pairs are found by a scan for either mint.
//!
//! # Pricing
//!
//! - Each bin has its own fee: a base from the pair's factor and step, plus a
//!   variable part growing with the square of the distance from the reference
//!   bin, together at most 10%. The reference is reset once per swap by the
//!   clock (filter and decay periods).
//! - A bin sells its liquidity first, then partly filled limit orders, then
//!   untouched orders, each priced on its own.
//! - The fee is taken from the input, or always in token Y where the pair says
//!   so. The quote states the whole fee the program reports.
//! - A Token-2022 transfer fee is priced on both sides, by the schedule at the
//!   clock's epoch.
//! - A leg names the arrays with liquidity the caller holds, in swap order, up
//!   to what the caller allows ([`dad_venue::Walk`]) and eight at most; the
//!   quote walks exactly those. A leg allowed more than eight also names the
//!   nearest array before the active one, so a trade landing first that moves
//!   the price in the trader's favour does not make the program refuse.
//! - A leg's compute is a sum of parts each measured at its worst on the
//!   program (instruction form, arrays named and entered, bins passed,
//!   bitmap-extension reads, Token-2022 sides, memo, rewards).
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address on a followed pair;
//!   after [`dad_venue::Pool::work_out`] it reads no account (the bins that
//!   hold something are worked out once, 40 bytes a bin).
//! - A leg's limits are the request's own ([`dad_venue::LegReq::min_out`],
//!   [`dad_venue::LegReq::max_in`]). A swap creates nothing: no rent.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the first bin's price at the
//!   first bin's fee. A fee that grows along the walk reads as impact. One that
//!   falls (walking toward the reference inside the filter period) can pay up
//!   to `(10⁹ − base) / (10⁹ − first) − 1` more than the answer: at most 11.1%,
//!   when the first bin is at the 10% cap and the base is near zero.
//!
//! # Limits
//!
//! - No quote: an input too small to buy an atom (`no_depth`), a swap past the
//!   pair's last bin either way, a mint that has a transfer hook or does not
//!   transfer. A paused mint is `inactive`.
//! - A pair whose status is not 0, or that has not reached its opening point,
//!   does not trade. The one address allowed to trade before opening is not
//!   served.
//! - Declined though the program would run them (no such account is on
//!   chain): a pair or bin array of a layout version other than today's, and
//!   a bin with liquidity but no stored price.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
pub mod bitmap;
mod compute;
pub mod decode;
mod kept;
mod laid;
mod pool;
pub mod price;
pub mod program;
pub mod trade;
mod worked;

use std::sync::Arc;

use dad_venue::row::{CAP_EXACT_OUT_PINNED, MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

use accounts::LbPair;
pub use pool::{Dlmm, ARRAYS_MOST};

use program::{account, instruction, MEMO_PROGRAM, PROGRAM};

/// The module.
pub struct MeteoraDlmm;

/// The module's one value: what a registry is handed.
pub static MODULE: MeteoraDlmm = MeteoraDlmm;

static INFO: Info = Info {
    id: VenueId(8),
    name: "MeteoraDlmm",
    label: "Meteora DLMM",
    aliases: &["DLMM", "lb_clmm"],
    program: PROGRAM,
    image: Image::Upgradeable(1_769_061),
    also_loads: &[(MEMO_PROGRAM, Image::Account(74_800))],
    kind: Kind::Walk,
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
            prefix: &account::LB_PAIR,
            len: Some(accounts::LB_PAIR_LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Array,
            prefix: &account::BIN_ARRAY,
            len: Some(accounts::BIN_ARRAY_LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Array,
            prefix: &account::BITMAP_EXTENSION,
            len: Some(accounts::EXTENSION_LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Other,
            prefix: &account::ORACLE,
            len: None,
        },
    ],
    // The build before is held too: a router may read a copy of the chain
    // that has it still.
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "54a3415532ebe838778ff29383f6ea3f2e063cb250d39ed1981e8858210e567a",
            484_841_302,
        ),
        ProgramBuild::new(
            PROGRAM,
            "7a03a1465ca5f2ed1331188adb8feb024d6663b78f00f1f3f5346909946083b5",
            423_977_638,
        ),
    ],
    // What a list of venues says of it: a quote walks the pool's bins.
    words: dad_venue::Words {
        depth: Some("bin_walk"),
        split: None,
        exact_out: None,
        // The spellings it has always listed.
        aliases: Some(&["MeteoraDLMM", "dlmm"]),
    },
};

/// `swap` and `swap2`: the second amount is a real minimum of the output.
/// The instructions that pin the output have discriminators of their own,
/// and their second amount is the output: no rule.
static RULES: [FloorRule; 2] = [
    FloorRule {
        disc_len: 8,
        disc: instruction::SWAP,
        data_len: trade::DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::SECOND_AMOUNT_AT,
    },
    FloorRule {
        disc_len: 8,
        disc: instruction::SWAP2,
        data_len: trade::DATA_LEN_2 as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::SECOND_AMOUNT_AT,
    },
];

impl Venue for MeteoraDlmm {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's swaps: an exact input and an exact output, under one token program or two.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[
            &instruction::SWAP,
            &instruction::SWAP2,
            &instruction::SWAP_EXACT_OUT,
            &instruction::SWAP_EXACT_OUT2,
        ]
    }

    /// Token X, the pair's base, and token Y, each with its reserve. The
    /// pair prices on its bins and reads neither reserve to quote: they
    /// are the accounts its leg names, which hold its tokens.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = LbPair::decode(data).filter(|_| role == Role::Pool)?;
        Some(Named {
            mints: [state.token_x_mint, state.token_y_mint],
            vaults: [Some(state.reserve_x), Some(state.reserve_y)],
        })
    }

    /// A pair disabled is stopped, and so is one whose opening point is of
    /// a kind the program does not know, of any kind of pair; a point it
    /// opens at is not.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        LbPair::decode(data)
            .filter(|_| role == Role::Pool)
            .map(|state| state.trades_by_its_bytes())
    }

    /// A pair is derived from both its mints and its preset, not from one
    /// mint: a mint is found as a pair's token X or its token Y.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [accounts::MINT_X_AT, accounts::MINT_Y_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(accounts::LB_PAIR_LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// A bin array and the bitmap extension name their pair.
    fn pool_of(&self, role: Role, data: &[u8]) -> Option<Address> {
        (role == Role::Array)
            .then(|| accounts::pair_of(data))
            .flatten()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        Dlmm::open(at.pool, accounts, None).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // The bound reads the pair's two reserves: it has a meaning
            // here.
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
