//! Perena as a protocol module: Numeraire, the program whose pools of
//! stablecoins trade each coin against the pool's own unit of account.
//!
//! Modules: [`program`] (addresses, discriminators), [`accounts`] (the pool
//! and the config, decoded without panicking), [`price`] (a coin's curve,
//! and a swap through two), [`trade`] (the swap instructions).
//! [`PerenaPool`] is an opened pool that quotes and builds.
//!
//! # What the program supports
//!
//! - A pool of two coins, or of three: each two of them are a pair of the
//!   account ([`dad_venue::Venue::pairs`]).
//! - Two swaps: the input pinned, or the output. The limit of each is a
//!   real one: the least that reaches the trader, the most that leaves.
//! - The program pays into the token account the swap names: a leg may pay
//!   another wallet.
//! - SPL Token and Token-2022.
//!
//! # Pricing
//!
//! - The fee comes off the input, rounded for the pool. The rest crosses
//!   the first coin's curve into units of account, and those cross the
//!   second's; each reserve left is the least whole one its curve allows.
//! - The program solves the curve in floating point and holds the answer to
//!   it in integers. The module does the same, its check exact in 256 bits:
//!   the answer is the curve's, not the floating point's.
//! - An exact output is taken to cost two units of account at least, as the
//!   program has it.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address; after
//!   [`dad_venue::Pool::work_out`] it reads no account. A leg reads none.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the two curves' slopes,
//!   rounded once outward. A swap can beat it by what a reserve stands over
//!   its curve, an atom and what earlier swaps left:
//!   [`dad_venue::Pool::small_trade_bound`] declares it.
//!
//! # Limits
//!
//! - Not opened: wrong program or shape, and a pool of more coins than
//!   three, the most one on chain has.
//! - `inactive`: a paused pool, a Token-2022 mint its issuer has paused.
//! - `unsupported`: a coin whose rate is not one (a savings coin; every pool
//!   of one is paused), one of other decimals than its pool; a Token-2022
//!   mint that withholds a fee on transfers, calls a program on them or
//!   does not transfer.
//! - `no_depth`: an amount that asks a reserve for more than it holds, or
//!   that pays nothing.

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

pub use pool::PerenaPool;

use accounts::PoolState;
use program::{instruction, PROGRAM};

/// The module.
pub struct Perena;

/// The module's one value: what a registry is handed.
pub static MODULE: Perena = Perena;

static INFO: Info = Info {
    id: VenueId(141),
    name: "Perena",
    label: "Perena",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(1_116_136),
    also_loads: &[],
    kind: Kind::Curve,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: true,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::NEITHER,
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &accounts::PREFIX,
            len: Some(PoolState::LEN),
        },
        Watch {
            owner: PROGRAM,
            role: Role::Other,
            prefix: &accounts::CONFIG_PREFIX,
            len: None,
        },
    ],
    // Deployed first at slot 329,553,166, and the same executable again, in a
    // longer account, at this one.
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "177325c4ccc46e85c4584a10d6c7a7d15fd83d9f5949bbe554e45570227e8775",
            486_673_403,
        ),
        ProgramBuild::new(
            PROGRAM,
            "ccdc8e3a922f565330c5e5f3e2f5bd36646e41acc18dfae8dd5cc7c1f7584a07",
            487_033_613,
        ),
    ],
    // Each pool keeps its own reserves: two routes through two pools are
    // priced apart, as pools of vaults are.
    words: dad_venue::Words {
        split: Some("independent"),
        ..dad_venue::Words::OF_ITS_KIND
    },
};

/// Where the minimum sits in the swap with its input pinned: a real
/// minimum, of what reaches the trader. With the output pinned the same
/// bytes are the most input: no rule.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 8,
    disc: instruction::SWAP_EXACT_IN,
    data_len: trade::DATA_LEN as u16,
    mode_off: MODE_NONE,
    mode_val: 0,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::LIMIT_AT,
}];

/// A pool's account as `open` reads its bytes, with no other account.
fn pool_state(role: Role, data: &[u8], pair: u16) -> Option<PoolState> {
    let state = PoolState::decode(data, pair).filter(|_| role == Role::Pool)?;
    let [first, second] = &state.coins;
    (first.mint != second.mint).then_some(state)
}

impl Venue for Perena {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's swaps, with and without the caller's own guess of the
    /// curve's answers.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[
            &instruction::SWAP_EXACT_IN,
            &instruction::SWAP_EXACT_IN_HINTED,
            &instruction::SWAP_EXACT_OUT,
            &instruction::SWAP_EXACT_OUT_HINTED,
        ]
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        self.names_pair(role, data, 0)
    }

    fn pairs(&self, data: &[u8]) -> u16 {
        PoolState::pairs(data).unwrap_or(1)
    }

    /// The account names every mint and every vault.
    fn names_pair(&self, role: Role, data: &[u8], pair: u16) -> Option<Named> {
        let coins = pool_state(role, data, pair)?.coins;
        Some(Named {
            mints: coins.map(|coin| coin.mint),
            vaults: coins.map(|coin| Some(coin.vault)),
        })
    }

    /// A paused pool does not trade until its account is written again.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_state(role, data, 0).map(|state| !state.paused)
    }

    /// A mint is found as a pool's first coin, its second or its third.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        PoolState::MINTS_AT
            .map(|at| Scan {
                program: PROGRAM,
                len: Some(PoolState::LEN as u32),
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// Ten pools: listed at the router's start.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        PerenaPool::at(at.pool, at.pair, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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
