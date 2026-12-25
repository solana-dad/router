//! Sanctum Infinity as a protocol module: one pool that holds some two
//! hundred stake pools' tokens and wrapped SOL, and trades each for the
//! others at what each is worth. Its own token, INF, is a part of all of
//! it.
//!
//! Modules: [`program`] (addresses, the first byte of each instruction),
//! [`accounts`] (the pool's list, its state and the slab of its fees,
//! decoded without panicking), [`pools`] (the stake pool of each token),
//! [`price`] (what each is worth, and what a swap pays), [`trade`] (the
//! swap instructions). [`InfinityPool`] is an opened pair that quotes and
//! builds.
//!
//! # What the program supports
//!
//! - Every token against every other, and against INF. The module trades
//!   each against wrapped SOL: INF, the account's first pair, then each
//!   stake pool's token, in the order of the list
//!   ([`dad_venue::Venue::pairs`]). The pool's key is its list's address.
//! - Two swaps: the input pinned, or the output. The limit of each is a
//!   real one: the least that reaches the trader, the most that leaves.
//! - The program pays into the token account the swap names: a leg may pay
//!   another wallet.
//!
//! # Pricing
//!
//! - No curve: a swap has no impact, up to what the pool holds of the
//!   output. INF is minted and burnt.
//! - A stake pool's token is worth its part of the stake pool's lamports,
//!   less the fee that one charges on a withdrawal of stake.
//! - INF is worth its part of what the pool owes its holders: it rises a
//!   little every slot, as the pool gives what it earned, and the program
//!   counts the pool's wrapped SOL again before it prices a swap.
//! - Each token has a fee as it comes in and one as it goes out, on the
//!   pricing program's slab: a swap pays the sum of its two. It stays in
//!   the pool.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address; after
//!   [`dad_venue::Pool::work_out`] it reads no account. A leg reads none.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the two worths and the fee,
//!   rounded once outward. A swap that pins a stake pool's token as its
//!   output can cost less by the atom that pool's fee is rounded up to:
//!   [`dad_venue::Pool::small_trade_bound`] declares it.
//!
//! # Limits
//!
//! - Not opened: any account but the pool's list, and a token whose worth
//!   the module does not know: one that is no stake pool's (the pool holds
//!   less than a thousandth of a SOL of the two there are), and one the
//!   table of stake pools has not ([`pools`]).
//! - `inactive`: a pool disabled or rebalancing, a token the pool takes no
//!   more of, one whose stake pool has not counted its stake this epoch
//!   (anyone can have it do so).
//! - `unsupported`: a token the slab has no fee for, two fees whose sum is
//!   under nothing, which the pricing program refuses.
//! - `no_depth`: an amount worth nothing, or that pays nothing; an output
//!   of more than the pool holds.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
mod pool;
pub mod pools;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::row::{MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, SignerBound, Venue, VenueId, Watch,
};
use dad_venue_stake_pool::accounts::{StakePool, POOL_TYPE};

pub use pool::InfinityPool;

use accounts::{List, State};
use program::{
    instruction, ALSO_LOADS, CALCULATORS, INF, LIST, PRICING, PROGRAM, SOL_CALCULATOR, SOL_RESERVE,
};

/// The module.
pub struct SanctumInfinity;

/// The module's one value: what a registry is handed.
pub static MODULE: SanctumInfinity = SanctumInfinity;

const fn other(owner: Address, prefix: &'static [u8], len: Option<usize>) -> Watch {
    Watch {
        owner,
        role: Role::Other,
        prefix,
        len,
    }
}

static INFO: Info = Info {
    id: VenueId(154),
    name: "SanctumInfinity",
    label: "Sanctum Infinity",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(1_037_549),
    also_loads: &ALSO_LOADS,
    kind: Kind::Curve,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: true,
    },
    // Measured by running the program (conformance point 4).
    signer_bound_output: SignerBound::NEITHER,
    // No account of the program has a tag: the state is told by its length,
    // and the list is the other one there is.
    watch: &[
        other(PROGRAM, &[], Some(State::LEN)),
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &[],
            len: None,
        },
        other(PRICING, &[], None),
        other(CALCULATORS[0].pools, &[POOL_TYPE], Some(StakePool::LEN)),
        other(CALCULATORS[1].pools, &[POOL_TYPE], Some(StakePool::LEN)),
        other(CALCULATORS[2].pools, &[POOL_TYPE], Some(StakePool::LEN)),
    ],
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "2fd31fca1b93a4911e4937a970aaa2ee06e09d66eff8376b0c551e3bed35f9f7",
            411_884_877,
        ),
        ProgramBuild::new(
            PRICING,
            "b6e540c924cd2780a631f71b1622b52ad998e494ad21ef95ae5eb77deb69a1db",
            376_937_485,
        ),
        ProgramBuild::new(
            SOL_CALCULATOR,
            "f3bf1f84c834736c71dc2157a4d1882197120432919915e922c10d033688c9ec",
            248_060_231,
        ),
        ProgramBuild::new(
            CALCULATORS[0].program,
            "d2c640ad9c7330a457653df4a3566507b2858f15683f71c17733a1eb2ad71dee",
            248_053_685,
        ),
        ProgramBuild::new(
            CALCULATORS[1].program,
            "6a1292d752277ee797feac9b6068d4d376a722fac830190baea3e240fc779d57",
            248_057_484,
        ),
        ProgramBuild::new(
            CALCULATORS[2].program,
            "68ddf28a2d09991eb3b39ead8072150fde90d74b8ff5359afd6bec4524a8c3ba",
            258_005_833,
        ),
        dad_venue_stake_pool::build(CALCULATORS[0].pools, 469_669_929),
        dad_venue_stake_pool::build(CALCULATORS[1].pools, 469_964_062),
        dad_venue_stake_pool::build(CALCULATORS[2].pools, 469_964_029),
    ],
    // Every pair is paid out of the one pool's wrapped SOL, or into it.
    words: dad_venue::Words {
        split: Some("shared_vault"),
        ..dad_venue::Words::OF_ITS_KIND
    },
};

/// Where the minimum sits in the swap with its input pinned: a real
/// minimum, of what reaches the trader. With the output pinned the same
/// bytes are the most input: no rule.
static RULES: [FloorRule; 1] = [FloorRule {
    disc_len: 1,
    disc: [instruction::SWAP_EXACT_IN[0], 0, 0, 0, 0, 0, 0, 0],
    data_len: trade::DATA_LEN as u16,
    mode_off: MODE_NONE,
    mode_val: 0,
    zero_off: 0,
    zero_len: 0,
    min_off: trade::LIMIT_AT,
}];

impl Venue for SanctumInfinity {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[
            &instruction::SWAP_EXACT_IN,
            &instruction::SWAP_EXACT_OUT,
            &instruction::SWAP_EXACT_IN_V1,
            &instruction::SWAP_EXACT_OUT_V1,
            &instruction::ADD_LIQUIDITY,
            &instruction::REMOVE_LIQUIDITY,
        ]
    }

    /// The first pair: INF, which no vault holds, and wrapped SOL.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        List::decode(data).filter(|_| role == Role::Pool)?;
        Some(Named {
            mints: [INF, WRAPPED_SOL_MINT],
            vaults: [None, Some(SOL_RESERVE)],
        })
    }

    /// The list says nothing that stops the pool: its state does, which a
    /// quote reads.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        List::decode(data)
            .map(|_| true)
            .filter(|_| role == Role::Pool)
    }

    /// INF's, then one a token of the list, in its order.
    fn pairs(&self, data: &[u8]) -> u16 {
        List::decode(data).map_or(1, |list| {
            u16::try_from(list.count() + 1).unwrap_or(u16::MAX)
        })
    }

    /// `None` for wrapped SOL itself, and for a token whose worth the
    /// module does not know.
    fn names_pair(&self, role: Role, data: &[u8], pair: u16) -> Option<Named> {
        let Some(place) = pair.checked_sub(1) else {
            return self.names(role, data);
        };
        let list = List::decode(data).filter(|_| role == Role::Pool)?;
        let token = list.token(usize::from(place))?;
        pool::staked(&token)?;
        Some(Named {
            mints: [token.mint, WRAPPED_SOL_MINT],
            vaults: [Some(token.reserve()?), Some(SOL_RESERVE)],
        })
    }

    /// The one pool, for each mint the module trades in it.
    fn known(&self, mint: &Address) -> Vec<Address> {
        let trades = [INF, WRAPPED_SOL_MINT].contains(mint) || pools::stake_pool_of(mint).is_some();
        Vec::from_iter(trades.then_some(LIST))
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        InfinityPool::at(at.pool, at.pair, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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
