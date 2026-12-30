//! Rise as a protocol module: floor-price markets, one per coin
//! ([`program::market`], [`dad_venue::Venue::derive`]), each a Token-2022
//! coin minted and burnt by its market against a collateral. A market's
//! price follows its coin's supply, over a floor that only rises.
//!
//! Modules: [`program`] (addresses, seeds, discriminators), [`accounts`]
//! (the market), [`price`] (what a trade pays), [`trade`] (the
//! instructions). [`RisePool`] is an opened market that quotes and builds.
//! [`decode`] reads the program's trades back from a transaction.
//!
//! # What the program supports
//!
//! - `buy` and `sell`, the input pinned; the program pins no output: an
//!   exact-out quote is `unsupported`, an exact-out leg is declined
//!   (`exact_out_shape`), and a caller searches for the input instead.
//! - The program pays the token accounts of the wallet that signs: a leg for
//!   another recipient is declined (`recipient`).
//!
//! # Pricing
//!
//! - A quote reads the market's account and nothing else: its curve, its
//!   supply, its reserves and its fees are its own.
//! - Priced to the atom, both ways. The fees are taken off a buy's
//!   collateral and a sale's; a quote states them together, in the
//!   collateral.
//!
//! # Guarantees
//!
//! - A leg's limit is the request's own, zero included.
//! - Spot price ([`dad_venue::Pool::at_spot`]): the rate of a trade of no
//!   size, after the fees.
//!
//! # Limits
//!
//! - A launch, which the program trades by other instructions until it
//!   graduates, a market whose floor does not follow its trades (none of
//!   mainnet's), and one whose mints can be stopped or taxed on transfer are
//!   `unsupported`. A market closed one way is `inactive` that way.
//! - A trade under the market's least has no quote (`no_depth`).

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
pub mod decode;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_venue::row::{MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, SignerBound, Venue, VenueId, Watch,
};

pub use pool::{
    sell_compute_units, RisePool, BUY_COMPUTE_UNITS, HALVING_UNITS, HINGED_HALVING_UNITS,
};

use accounts::MarketState;
use program::{account, instruction, PROGRAM};

/// The module.
pub struct Rise;

/// The module's one value: what a registry is handed.
pub static MODULE: Rise = Rise;

static INFO: Info = Info {
    id: VenueId(188),
    name: "Rise",
    label: "Rise",
    aliases: &[],
    program: PROGRAM,
    // The length of its program-data account since the last upgrade; it was
    // 1,402,661 under the build before.
    image: Image::Upgradeable(1_405_517),
    also_loads: &[],
    kind: Kind::Curve,
    // The module pins no output: nothing to invert.
    inverse: Inverse::Numeric,
    pins_output: PinsOutput {
        buy: false,
        sell: false,
    },
    signer_bound_output: SignerBound::BOTH,
    watch: &[Watch {
        owner: PROGRAM,
        role: Role::Pool,
        prefix: &account::MARKET,
        len: Some(MarketState::LEN),
    }],
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "5996ae8e2cb10cfea4fcdc95da67b467eb938434d6e1ace1528b1a3af3bf3b58",
            481_811_416,
        ),
        ProgramBuild::new(
            PROGRAM,
            "8b8cec146f2042979d11e76734f5ac6c038fc8c784f89dde09e3293dc809f72e",
            487_404_258,
        ),
    ],
    words: dad_venue::Words::OF_ITS_KIND,
};

/// The two trades, each its input pinned and a real minimum after it, zero
/// included, at the same place.
static RULES: [FloorRule; 2] = [
    FloorRule {
        disc_len: 8,
        disc: instruction::BUY,
        data_len: trade::DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::MIN_OUT_AT,
    },
    FloorRule {
        disc_len: 8,
        disc: instruction::SELL,
        data_len: trade::DATA_LEN as u16,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off: trade::MIN_OUT_AT,
    },
];

/// A market's account as `open` reads its bytes, with no other account.
fn market(role: Role, data: &[u8]) -> Option<MarketState> {
    MarketState::decode(data).filter(|_| role == Role::Pool)
}

impl Venue for Rise {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn swaps(&self) -> &'static [&'static [u8]] {
        &[&instruction::BUY, &instruction::SELL]
    }

    /// The account names both mints and the collateral's vault: the coin is
    /// minted and burnt.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = market(role, data)?;
        Some(Named {
            mints: [state.coin, state.collateral],
            vaults: [None, Some(state.vault)],
        })
    }

    /// A market trades while it is open one way. `None` for bytes that are
    /// no market.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        market(role, data)
            .map(|state| state.market_kind == 0 && state.heals() && (state.buys() || state.sells()))
    }

    /// The market of `mint`: every market is at its coin's address, so the
    /// module has no scan.
    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        program::market(mint)
            .map(|market| Candidate::of_mint(market, *mint))
            .into_iter()
            .collect()
    }

    /// A hundred markets, most trading seldom: listed at the router's start,
    /// not at their next trade.
    fn census(&self) -> bool {
        true
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        let pool = RisePool::at(at.pool, accounts)?;
        if at
            .mint
            .is_some_and(|mint| mint != pool.state().coin && mint != pool.state().collateral)
        {
            return Err(Refusal::Degenerate("the market is another coin's"));
        }
        Ok(Arc::new(pool))
    }

    /// The row is the venue's on chain (`docs/deploy.md`); a maintainer
    /// writes it after the merge.
    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // The coin has no vault, and the collateral's holds the floor's
            // backing: its balance is not the market's price.
            max_impact_bps: 0,
            caps: 0,
            rules: &RULES,
        }
    }
}
