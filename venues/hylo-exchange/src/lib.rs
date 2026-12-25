//! Hylo's exchange as a protocol module: hyUSD, a dollar minted on staked
//! SOL and on other tokens, and the leveraged tokens that take what is left
//! of what backs it.
//!
//! Modules: [`program`] (addresses, each token's own accounts, the first
//! bytes of each instruction), [`accounts`] (the program's accounts and
//! Pyth's price, decoded without panicking), [`price`] (what a swap pays),
//! [`trade`] (the swap instructions). [`HyloPool`] is an opened pair that
//! quotes and builds.
//!
//! # What the program supports
//!
//! - A pair of its own for each token but staked SOL: the token against
//!   hyUSD, and against its leveraged token. They are two pairs of one
//!   account.
//! - Staked SOL has the two in the program's own account: jitoSOL, the one
//!   it takes, against hyUSD and against xSOL.
//! - USDC against hyUSD, one for one, within what the program holds of it.
//! - The input alone is pinned. The least output is a real one, of what
//!   reaches the trader.
//! - The program pays the signer's own token account alone: a leg for
//!   another wallet is declined.
//!
//! # Pricing
//!
//! - No curve: the price is Pyth's, at the edge of its range that costs the
//!   trader.
//! - hyUSD is worth a dollar while what backs it is worth more than it. A
//!   leveraged token is worth its part of what is left.
//! - The fee of hyUSD grows with the ratio of what backs it to it, which the
//!   swap itself moves. The fee of a leveraged token has three steps. Each
//!   is taken in what backs hyUSD.
//!
//! # Guarantees
//!
//! - A quote allocates nothing and derives no address; after
//!   [`dad_venue::Pool::work_out`] it reads no account. A leg reads none.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the program's price with the
//!   least fee a swap can meet, rounded once outward.
//!
//! # Limits
//!
//! - Opened: the tokens with a pair on chain ([`program::PAIRS`],
//!   [`program::STAKED`]); a pair of another is refused.
//! - Not built: the swaps against USDC that rebalance a pair.
//! - Turned off in the program's build, whatever the state, and so no pair
//!   here: hyUSD for a leveraged token and back, and hyloSOL, on every way.
//! - `inactive`: a pair paused, or whose yield is not taken yet this epoch
//!   (the first swap of a keeper's takes it); a price of Pyth's too old, or
//!   that will be a second from now, or too wide; hyUSD not minted under the ratio the venue sets.
//! - `no_depth`: more hyUSD than the ratio leaves room for, or than an epoch
//!   may still mint or redeem; hyUSD redeemed where the ratio is over 1.5.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::MAX_SLACK_BPS_CAP;
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, SignerBound, Venue, VenueId, Watch,
};

pub use pool::{HyloPool, PRICE_ENDS};

use accounts::{Hylo, Pair, Price, Staked, Usdc};
use pool::Trades;
use program::{instruction, usdc, HYLO, HYUSD, PAIRS, PRICES, PROGRAM, STAKED, USDC_PAIR, XSOL};

/// The module.
pub struct HyloExchange;

/// The module's one value: what a registry is handed.
pub static MODULE: HyloExchange = HyloExchange;

const fn of(role: Role, prefix: &'static [u8], len: usize) -> Watch {
    Watch {
        owner: PROGRAM,
        role,
        prefix,
        len: Some(len),
    }
}

static INFO: Info = Info {
    id: VenueId(155),
    name: "HyloExchange",
    label: "Hylo Exchange",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account.
    image: Image::Upgradeable(1_636_541),
    also_loads: &[],
    kind: Kind::Curve,
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    // The program pays the signer's own token account alone: another's fails
    // its accounts' check (conformance point 4).
    signer_bound_output: SignerBound::BOTH,
    watch: &[
        of(Role::Pool, &Pair::KIND, Pair::LEN),
        of(Role::Pool, &Hylo::KIND, Hylo::LEN),
        of(Role::Pool, &Usdc::KIND, Usdc::LEN),
        of(Role::Other, &Staked::KIND, Staked::LEN),
        Watch {
            owner: PRICES,
            role: Role::Other,
            prefix: &Price::KIND,
            len: None,
        },
    ],
    proved: &[ProgramBuild::new(
        PROGRAM,
        "a201e7c87edcd8a8226e1d28096820165ba016f04f956642e67dce5a3a9c37eb",
        484_009_318,
    )],
    // The pairs of one account are paid out of the same vaults.
    words: dad_venue::Words {
        split: Some("shared_vault"),
        ..dad_venue::Words::OF_ITS_KIND
    },
};

/// Where the least output sits in the swaps that trade most: a real one, of
/// what reaches the trader, where a least one follows and nothing of it may
/// be missing.
const fn rule(disc: [u8; 8]) -> FloorRule {
    FloorRule {
        disc_len: 8,
        disc,
        data_len: trade::DATA_LEN as u16,
        mode_off: trade::BOUND_AT,
        mode_val: 1,
        zero_off: trade::MISSING_AT,
        zero_len: 8,
        min_off: trade::LEAST_AT,
    }
}

static RULES: [FloorRule; 3] = [
    rule(instruction::MINT_LEVER),
    rule(instruction::REDEEM_LEVER),
    rule(instruction::MINT_LEVER_STAKED),
];

/// The address of the pool account whose data these are.
fn address(data: &[u8]) -> Option<Address> {
    if let Some(pair) = Pair::decode(data) {
        let of = PAIRS.iter().find(|of| of.mint == pair.mint)?;
        return Some(of.account);
    }
    let hylo = Hylo::decode(data).map(|_| HYLO);
    hylo.or_else(|| Usdc::decode(data).map(|_| USDC_PAIR))
}

impl Venue for HyloExchange {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[
            &instruction::MINT_STABLE,
            &instruction::REDEEM_STABLE,
            &instruction::MINT_LEVER,
            &instruction::REDEEM_LEVER,
            &instruction::STABLE_TO_LEVER,
            &instruction::LEVER_TO_STABLE,
            &instruction::MINT_STABLE_STAKED,
            &instruction::REDEEM_STABLE_STAKED,
            &instruction::MINT_LEVER_STAKED,
            &instruction::REDEEM_LEVER_STAKED,
            &instruction::STABLE_TO_LEVER_STAKED,
            &instruction::LEVER_TO_STABLE_STAKED,
            &instruction::SWAP_STAKED,
            &instruction::MINT_STABLE_USDC,
            &instruction::REDEEM_STABLE_USDC,
            &instruction::BUY,
            &instruction::BUY_ALL,
            &instruction::SELL,
            &instruction::BUY_STAKED,
            &instruction::BUY_ALL_STAKED,
            &instruction::SELL_STAKED,
        ]
    }

    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        self.names_pair(role, data, 0)
    }

    /// Whether the account itself says the pair is paused: the program's own
    /// account also stops the others, which a quote reads.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        if role != Role::Pool {
            return None;
        }
        let pair = Pair::decode(data).map(|pair| pair.terms.paused);
        pair.or_else(|| Hylo::decode(data).map(|hylo| hylo.stopped || hylo.terms.paused))
            .or_else(|| Usdc::decode(data).map(|usdc| usdc.paused))
            .map(|paused| !paused)
    }

    fn pairs(&self, data: &[u8]) -> u16 {
        address(data).map_or(1, |key| pool::pairs(&key))
    }

    /// `None` for a token the module does not list.
    fn names_pair(&self, role: Role, data: &[u8], pair: u16) -> Option<Named> {
        let key = address(data).filter(|_| role == Role::Pool)?;
        Trades::of(&key, pair).map(|trades| trades.named())
    }

    /// The accounts that trade the mint.
    fn known(&self, mint: &Address) -> Vec<Address> {
        let all = [HYLO, USDC_PAIR]
            .into_iter()
            .chain(PAIRS.iter().map(|of| of.account));
        let trades = |key: &Address| match *key {
            _ if *mint == HYUSD => true,
            HYLO => *mint == XSOL || *mint == STAKED.mint,
            USDC_PAIR => *mint == usdc::MINT,
            key => program::pair_at(&key).is_some_and(|of| [of.mint, of.lever].contains(mint)),
        };
        all.filter(trades).collect()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        HyloPool::at(at.pool, at.pair, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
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
