//! Saros DLMM as a protocol module: liquidity in bins of one price each,
//! priced by walking the bins one at a time, under a fee that grows with the
//! bins a swap crosses. Saros's liquidity book, a Trader Joe-style book on
//! Solana.
//!
//! A pair is one 204-byte account: its mints, bin step, active bin, fee
//! parameters, volatility state and hook. A bin's price is
//! `(1 + step / 10,000)^(id − 2²³)` Y per X; 256 bins make an array, at an
//! address derived from the pair and the array's index. A swap names two
//! arrays side by side and walks no bin outside them.
//!
//! Modules: [`program`] (address, seeds, discriminators, array addresses),
//! [`accounts`] (pair, bin array), [`price`] (bin prices, fees, the walk,
//! transfer fees), [`trade`] (the instruction), [`decode`] (its swaps read
//! back from a transaction). [`SarosDlmm`] is an opened pair that quotes and
//! builds.
//!
//! # What the program supports
//!
//! - One `swap` that pins either side: the input (its threshold a least
//!   output) or the output (its threshold a most input).
//! - It pays any token account, so a leg can pay another wallet.
//! - No price limit: a swap the two arrays cannot fill fails whole.
//! - Each bin a swap trades in is logged as an event, a call of the program
//!   into itself, whose heap is never given back: the program runs out of
//!   heap between the 29th and the 36th bin ([`price::MAX_BINS`]).
//! - A pair with a hook calls the rewarder hook on each swap, with the hook's
//!   arrays of the same indices; the hook moves no token.
//! - A pair's address derives from both mints and its step: pairs are found
//!   by a scan for either mint.
//!
//! # Pricing
//!
//! - Each bin has its own fee: a base from the pair's factor and step, plus a
//!   variable part growing with the square of the distance from the reference
//!   bin, which the program does not cap. The reference is reset once per
//!   swap by the clock (filter and decay periods).
//! - The fee is taken from the input. What the protocol keeps of it stays in
//!   the pair and moves no amount the trader sees.
//! - A Token-2022 transfer fee is priced on both sides, by the schedule at
//!   the clock's epoch, as the program prices it: the input that arrives is
//!   swapped, and what the pair sends loses the output mint's fee.
//! - A leg names the two arrays the active bin sits in the middle of; where
//!   one of them is not there, the other pair that holds the active bin. The
//!   quote walks exactly those. It names two arrays whatever the caller allows
//!   ([`dad_venue::Walk`]): the program takes no fewer.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address on a followed pair;
//!   after [`dad_venue::Pool::work_out`] it reads no account (the 49 bins a
//!   swap may come to are worked out once, 16 bytes a bin).
//! - A leg's limits are the request's own ([`dad_venue::LegReq::min_out`],
//!   [`dad_venue::LegReq::max_in`]). A swap creates nothing: no rent.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the first bin that sells
//!   anything, at its price and its fee. Every rounding is against the
//!   trader. A fee that grows along the walk reads as impact; one that falls
//!   (a walk toward the reference bin) can pay up to
//!   `(10⁹ − last) / (10⁹ − first) − 1` more than the answer over the bins it
//!   crosses, where `first` and `last` are the rates of the first and the
//!   last bin: on every pair of mainnet less than the step between two bins'
//!   prices, so no swap is paid more.
//!
//! # Limits
//!
//! - No quote: an input too small to buy an atom (`no_depth`), a swap past
//!   the two arrays (`no_depth`), a mint that has a transfer hook or does
//!   not transfer. A paused mint is `inactive`.
//! - Declined though the program would run it: a swap of more than
//!   [`price::MAX_BINS`] bins, 24 (`no_depth`), five under the fewest the
//!   program's heap was measured to hold.
//! - A pair none of whose two pairs of arrays around the active bin is
//!   there has no depth.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
mod compute;
pub mod decode;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::{CAP_EXACT_OUT_PINNED, MAX_SLACK_BPS_CAP};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use pool::SarosDlmm;

use accounts::{PairState, BIN_ARRAY_LEN};
use program::{account, instruction, HOOKS_PROGRAM, MEMO_PROGRAM, PROGRAM};

/// The module.
pub struct SarosDlmmModule;

/// The module's one value: what a registry is handed.
pub static MODULE: SarosDlmmModule = SarosDlmmModule;

static INFO: Info = Info {
    id: VenueId(173),
    name: "SarosDlmm",
    label: "Saros DLMM",
    aliases: &[],
    program: PROGRAM,
    image: Image::Upgradeable(743_149),
    // Every swap names the rewarder hook, which a pair with a hook calls.
    also_loads: &[
        (MEMO_PROGRAM, Image::Account(74_800)),
        (HOOKS_PROGRAM, Image::Upgradeable(509_469)),
    ],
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
            prefix: &account::PAIR,
            len: Some(PairState::LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Array,
            prefix: &account::BIN_ARRAY,
            len: Some(BIN_ARRAY_LEN),
        },
    ],
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "2af807547c9a91c75a926ad13e6d03541cf3a0155a3a710f0ca799fd629e6aa1",
            376_317_878,
        ),
        // The rewarder hook a pair with a hook calls on each swap.
        ProgramBuild::new(
            HOOKS_PROGRAM,
            "06b0f1ec586ac1641af77565ae71d698d4bae9a595f72be992d74563c694f794",
            376_317_984,
        ),
    ],
    // What a list of venues says of it: a quote walks the pair's bins.
    words: dad_venue::Words {
        depth: Some("bin_walk"),
        split: None,
        exact_out: None,
        aliases: None,
    },
};

/// `swap` with the input pinned: its second amount is a real minimum of the
/// output. With the output pinned the same bytes are the most input: no
/// rule.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 8,
    disc: instruction::SWAP,
    data_len: trade::DATA_LEN as u16,
    mode_off: trade::MODE_AT,
    mode_val: trade::MODE_EXACT_IN,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::LIMIT_AT,
}];

impl Venue for SarosDlmmModule {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's one swap, which pins either side.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::SWAP]
    }

    /// Token X, the pair's base, and token Y. Its vaults are the pair's
    /// associated token accounts under each mint's program, which its bytes
    /// do not name.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = PairState::decode(data).filter(|_| role == Role::Pool)?;
        Some(Named {
            mints: [state.mint_x, state.mint_y],
            vaults: [None, None],
        })
    }

    /// A pair has no switch: it trades while its arrays hold anything.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        PairState::decode(data)
            .filter(|_| role == Role::Pool)
            .map(|_| true)
    }

    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PairState::MINT_X_AT, PairState::MINT_Y_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(PairState::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// A bin array names its pair.
    fn pool_of(&self, role: Role, data: &[u8]) -> Option<Address> {
        (role == Role::Array)
            .then(|| accounts::array_of(data).map(|(pair, _)| pair))
            .flatten()
    }

    /// A few hundred pairs, most trading seldom: listed at the router's start,
    /// not at their next trade.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        SarosDlmm::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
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
