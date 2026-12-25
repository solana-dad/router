//! Heaven as a protocol module: a launchpad whose coins trade from their first
//! slot on a constant product of two reserves (SOL's partly virtual), with
//! fees chosen by the coin's market cap in dollars.
//!
//! A pool's account names its config, vaults and mints, and holds the two
//! reserves a swap is priced on; the SOL vault is shared by every pool of a
//! config, so its balance is no pool's price. A standard pool is a coin the
//! program launched; a Pro pool is one its creator stocked, with its own fees
//! and instructions. Coins are quoted in SOL, traded wrapped.
//!
//! Modules: [`program`] (addresses, seeds, discriminators, a coin's pool
//! address), [`accounts`] (pool, config, price feed), [`price`] (market cap,
//! fees, curve), [`compute`] (what a leg's swap burns), [`trade`] (the
//! instruction). [`HeavenPool`] is an opened pool that quotes and builds.
//!
//! # What the program supports
//!
//! - No pinned output: a buy spends all the SOL it is given, a sale all the
//!   coin, each with a minimum out. Exact-out quotes are `unsupported`.
//! - It pays into the token account the instruction names, so a leg can pay
//!   another wallet.
//! - It creates nothing inside a swap: the leg names the trader's two token
//!   accounts for the assembler to create first.
//! - A standard pool's address derives from its coin ([`program::pool`]), so
//!   [`dad_venue::Venue::derive`] finds it. Pro pools are found by account.
//!
//! # Pricing
//!
//! - Fees: five groups of up to four tiers, by market cap in whole dollars,
//!   from the config or the pool itself as a byte of the pool says. A swap pays
//!   the first tier of each group whose cap covers the market cap; group 3 is
//!   the protocol's share of the creator's fee and moves nothing the swap
//!   pays. Another byte says whether fees are taken in SOL (every pool
//!   recorded) or in the coin.
//! - The market cap is computed as the program computes it, in floating point
//!   ([`price::MarketCap`]), from the reserves, the mint's current supply and
//!   the latest SOL price from the feed the program reads on every swap. A
//!   quote therefore reads the feed too: when the feed moves the cap across a
//!   tier, the next quote changes.
//! - Token-2022 coins with a transfer fee: on a standard pool the program
//!   reclaims the withheld part in the same instruction, so the trader moves
//!   the curve's amounts; on a Pro pool the quote prices through the
//!   withholding, by the mint's schedule at the current epoch.
//! - What a leg declares it burns is a sum of parts measured on the program:
//!   the swap by pool kind and direction, the coin's mint by its extensions,
//!   and the trader's coin account ([`compute`]).
//!
//! # Guarantees
//!
//! - Spot price ([`dad_venue::Pool::at_spot`]): the reserves' ratio times
//!   `(10⁴ − r) / 10⁴`, `r` the charged groups' basis points. Since each group's
//!   fee rounds down, a very small swap can be paid slightly more than that;
//!   the pool declares the exact excess at each amount
//!   ([`dad_venue::Pool::small_trade_bound`], [`price::small_trade_bound`]),
//!   fewer than `k` atoms of one side for `k ≤ 4` charging groups, and the
//!   search's guard reads the price and the bound together.
//! - Inside a route, the `swap` program raises a leg's minimum to the route's
//!   running floor for `buy`, `sell` and `pro_buy`; `pro_sell` keeps the
//!   minimum fixed when the route was built.
//!
//! # Limits
//!
//! - Not opened: accounts of another program or shape, unknown pool kinds,
//!   config versions it was not proved on, unknown fee-side or fee-group
//!   bytes, pools not quoted in SOL, coins with more than 19 decimals.
//! - `inactive`: swaps disabled, not open yet, a standard pool in its creation
//!   slot, a frozen vault, a paused coin, a feed price not above zero.
//! - `no_depth`: a swap that pays nothing or more than the vault holds, a
//!   sale that would take more SOL than the config has not lent out, an empty
//!   reserve.
//! - `unsupported`: every exact-out query; a buy on a standard pool whose
//!   config caps how much a wallet may hold (the quote does not read the
//!   wallet); a coin whose transfer fee the program cannot read (a
//!   `TransferFeeConfig` after an extension its reader does not know, such as
//!   `ScaledUiAmount` or `Pausable`), or whose withheld part another authority
//!   reclaims on a standard pool; a coin with a transfer hook or that does
//!   not transfer.
//! - Refused where the program would trade only on states no chain has, or the
//!   module was not proved on (fees of 100% or more, an empty reserve, a
//!   config version past 3, unknown fee bytes).

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
pub mod compute;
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

pub use pool::HeavenPool;

use accounts::{PoolKind, PoolState};
use program::{account, instruction, FEED_PROGRAM, PROGRAM};

/// The module.
pub struct Heaven;

/// The module's one value: what a registry is handed.
pub static MODULE: Heaven = Heaven;

static INFO: Info = Info {
    id: VenueId(11),
    name: "Heaven",
    label: "Heaven",
    aliases: &["HeavenDEX"],
    program: PROGRAM,
    image: Image::Upgradeable(1_633_594),
    // Every swap asks the feed program for SOL's price.
    also_loads: &[(FEED_PROGRAM, Image::Upgradeable(1_500_045))],
    kind: Kind::Curve,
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
            prefix: &account::POOL,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Config,
            prefix: &account::PROTOCOL_CONFIG,
            len: None,
        },
        Watch {
            owner: FEED_PROGRAM,
            role: Role::Other,
            prefix: &accounts::FEED_ACCOUNT,
            len: None,
        },
    ],
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "0e18c5af66c10c7f8ccadfa915203303895c0fd977f11f8e57b44331cb0720f1",
            410_580_266,
        ),
        ProgramBuild::new(
            FEED_PROGRAM,
            "0134979e75058f0bad2bf43bac60d3e3cd287af020d0a6c975f6a69dc26288e3",
            158_871_428,
        ),
    ],
    // What a list of venues writes of it: the spellings it has always
    // listed.
    words: dad_venue::Words {
        aliases: Some(&[]),
        ..dad_venue::Words::OF_ITS_KIND
    },
};

/// A rule on an eight-byte discriminator: the data's length, and where
/// its minimum output sits.
const fn rule(discriminator: [u8; 8]) -> FloorRule {
    FloorRule {
        disc_len: 8,
        disc: discriminator,
        data_len: trade::DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::MIN_OUT_AT,
    }
}

/// The standard pools' buy and sale and a Pro pool's buy, whose second
/// amount is a real minimum. A row holds three rules and the program has
/// four such instructions: a Pro pool's sale carries its own minimum,
/// which the `swap` program does not write over.
static RULES: [FloorRule; 3] = [
    rule(instruction::BUY),
    rule(instruction::SELL),
    rule(instruction::PRO_BUY),
];

/// A pool's account as `open` reads its bytes: a pool's, of a kind the
/// program has, of two mints.
fn pool_state(role: Role, data: &[u8]) -> Option<PoolState> {
    let state = PoolState::decode(data).filter(|_| role == Role::Pool)?;
    PoolKind::of(state.kind)?;
    (state.base_mint != state.quote_mint).then_some(state)
}

impl Venue for Heaven {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's swaps: the four swaps, a buy and a sale on either kind of pool.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[
            &instruction::BUY,
            &instruction::SELL,
            &instruction::PRO_BUY,
            &instruction::PRO_SELL,
        ]
    }

    /// The coin, the pool's base, and SOL, each with the vault the pool
    /// names and a quote reads. SOL's is the config's, shared by every
    /// pool made on it: its balance is all of theirs, and the pool's own
    /// SOL is the reserve its account tracks.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pool_state(role, data)?;
        Some(Named {
            mints: [state.base_mint, state.quote_mint],
            vaults: [Some(state.base_vault), Some(state.quote_vault)],
        })
    }

    /// The byte that enables swaps stops the pool where it is zero; the
    /// time it opens at, and a standard pool's first slot, do not: the
    /// clock does.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_state(role, data).map(|state| state.swaps_enabled != 0)
    }

    /// A standard pool is derived from its coin, a Pro pool is not: both
    /// are found as an account of the program that carries the mint as
    /// its coin, or as its quote, where every pool carries wrapped SOL.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PoolState::BASE_MINT_AT, PoolState::QUOTE_MINT_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: None,
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    /// The coin's standard pool, against wrapped SOL ([`program::pool`]).
    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        program::pool(mint)
            .map(|pool| Candidate::of_mint(pool, *mint))
            .into_iter()
            .collect()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        HeavenPool::at(at.pool, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // The SOL vault a leg names is the config's, shared by all its
            // pools: no pair of vaults is the pool's price.
            max_impact_bps: 0,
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
