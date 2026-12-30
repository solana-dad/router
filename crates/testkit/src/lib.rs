//! Made-up venues, pools and feeds for every test outside a protocol module.
//!
//! No test outside `venues/` names a real venue; they use this kit instead.
//!
//! - [`KitCurve`] ([`curve`]): a launch curve at an address derived from its
//!   coin, priced on its own reserves, that completes when a buy takes its
//!   last token; its successor is a [`KitVaults`] pool derived from the same
//!   coin.
//! - [`KitVaults`] ([`vaults`]): a constant-product pool priced on its two
//!   vault balances, any fee, either mint on the token program or on
//!   Token-2022 with a withholding transfer fee.
//! - [`KitWalk`] ([`walk`]): liquidity in fixed-price bins, kept in arrays
//!   that a swap walks.
//! - [`Wrong`] ([`wrong`]): twins of the venues that each give one of eleven
//!   wrong answers `dad_venue::check` must catch.
//! - [`accounts`]: a made-up chain, addresses, mints and token accounts.
//! - [`feed`]: a scripted feed (sessions, gaps and restarts included) and a
//!   sink that records what it is pushed.
//! - [`deploy`]: a deploy of the `swap` program with a made-up build.
//!
//! The three venues differ on every descriptor answer the contract has:
//!
//! | Venue | `kind` | pins its output | pays another wallet | found |
//! |---|---|---|---|---|
//! | [`KitCurve`] | `Curve` | on a buy, inverted by the module | on a buy; a sale pays the signer's own SOL | derived from the coin |
//! | [`KitVaults`] | `Vaults` | both ways, inverted by the module | both ways | by a scan of either mint; the coin's pool against wrapped SOL is derived |
//! | [`KitWalk`] | `Walk` | neither way | both ways | by a scan of either mint |
//!
//! [`KitWrapped`] is [`KitVaults`] with a swap that calls another program
//! than the one that owns its pools.
//!
//! # Guarantees
//!
//! - Each venue passes `check::descriptor`, `check::bytes` and `check::spot`
//!   (`check::spot_net` across a withholding mint); each wrong twin fails
//!   exactly the check that targets it, with that check's words.
//! - The kit venues are numbers 252 to 255 ([`WRAPPED_ID`], [`CURVE_ID`],
//!   [`VAULTS_ID`], [`WALK_ID`]), clear of the public and private ranges. A
//!   registry refuses a kit venue next to a module with the same number.
//!
//! # Limits
//!
//! - There is no program behind these venues: what a program would do is what
//!   the module says, and no conformance proof holds it.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
pub mod curve;
pub mod deploy;
pub mod feed;
mod math;
pub mod vaults;
pub mod walk;
pub mod wrapped;
pub mod wrong;

pub use curve::{KitCurve, KIT_CURVE};
pub use vaults::{KitVaults, KIT_JUDGES, KIT_VAULTS};
pub use walk::{KitWalk, KIT_WALK};
pub use wrapped::{KitWrapped, KIT_WRAPPED};
pub use wrong::{Check, Wrong};

use dad_venue::{Accounts, Address, Clock, LegReq, Mode, Pool, Query, Refusal, VenueId, Walk};

/// [`KitCurve`]'s number.
pub const CURVE_ID: VenueId = VenueId(253);
/// [`KitWrapped`]'s number.
pub const WRAPPED_ID: VenueId = VenueId(252);
/// [`KitVaults`]'s number.
pub const VAULTS_ID: VenueId = VenueId(254);
/// [`KitWalk`]'s number.
pub const WALK_ID: VenueId = VenueId(255);

/// The chain's clock in the kit's tests: an epoch past every schedule a
/// made-up mint is given, unless a test gives it another.
pub const CLOCK: Clock = Clock {
    slot: 400_000_000,
    unix_timestamp: 1_780_000_000,
    epoch: 925,
};

/// **A wallet [`KitVaults`] does not serve**: its leg for it is
/// [`Decline::Trader`](dad_venue::Decline::Trader), and every other venue's builds.
pub const UNSERVED: Address = accounts::address("kit wallet the vaults do not serve");
/// **A wallet neither [`KitVaults`] nor [`KitCurve`] serves**.
pub const UNSERVED_TWICE: Address = accounts::address("kit wallet the curve does not serve either");
/// **A wallet [`KitVaults`] has no leg for, for a reason that is not the
/// wallet**: its leg for it is
/// [`Decline::Config`](dad_venue::Decline::Config).
pub const MISCONFIGURED: Address = accounts::address("kit wallet a config is short for");

/// **A wallet [`KitVaults`] serves only while its [`standing`] is not on
/// chain**: the pool must know that account
/// ([`Pool::trader_needs`]). [`KIT_JUDGES`] judges every wallet so.
pub const JUDGED: Address = accounts::address("kit wallet the vaults judge");
/// **A wallet both [`KitVaults`] and [`KitCurve`] judge so**.
pub const JUDGED_TWICE: Address = accounts::address("kit wallet the curve judges too");
/// **A wallet [`KitVaults`] must judge and does not**: the pool names its
/// [`standing`], and its leg is built whether or not it is held.
pub const JUDGED_BY_NONE: Address = accounts::address("kit wallet judged unseen");

/// The account of `trader`'s that, there, has the kit's venues refuse it.
pub fn standing(trader: &Address) -> Address {
    let mut bytes = trader.to_bytes();
    bytes[31] ^= 0xa5;
    Address::new_from_array(bytes)
}

/// `trader`'s [`standing`] as a leg finds it, for a venue that judges it:
/// not on chain, the venue serves the wallet.
fn judged(trader: &Address, accounts: &dyn Accounts) -> Result<(), dad_venue::Decline> {
    let standing = standing(trader);
    match accounts.get(&standing) {
        dad_venue::Held::Absent => Ok(()),
        dad_venue::Held::Present(_) => Err(dad_venue::Decline::Trader("the wallet is refused")),
        dad_venue::Held::NotHeld => Err(dad_venue::Decline::NotHeld(standing)),
    }
}

/// The slippage of a request made by [`exact_in`], in basis points.
pub const SLIPPAGE_BPS: u32 = 100;

/// **An exact-in request for `trader`, with the amounts of a quote**: what
/// `amount` of `input` pays on `pool`, on what `accounts` hold at `clock`,
/// for the trader to receive and pay for, at [`SLIPPAGE_BPS`] and the
/// widest walk. What `dad_venue::check::descriptor` is asked with. The
/// refusal of the quote where there is none.
pub fn exact_in(
    pool: &dyn Pool,
    accounts: &dyn Accounts,
    clock: &Clock,
    input: Address,
    amount: u64,
    trader: Address,
) -> Result<LegReq, Refusal> {
    let output = pool.pair().other(&input).ok_or(Refusal::NotThePool)?;
    let quoted = pool.quote(&Query {
        accounts,
        clock,
        input,
        amount,
        mode: Mode::ExactIn,
        walk: Walk::WIDEST,
    })?;
    Ok(LegReq {
        trader,
        recipient: trader,
        payer: trader,
        input,
        output: output.mint,
        amount_in: amount,
        amount_out: quoted.amount,
        slippage_bps: SLIPPAGE_BPS,
        mode: Mode::ExactIn,
        walk_steps: quoted.walk_steps,
        walk: Walk::WIDEST,
    })
}

/// **A mint of the token program**, as a venue that prices no extension
/// takes one: a mint of Token-2022 is `unsupported`, and an account of
/// another program, or bytes that are no mint, `degenerate`.
pub(crate) fn spl_mint(accounts: &dyn Accounts, mint: &Address) -> Result<(), Refusal> {
    use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
    let account = accounts.account(mint)?;
    if account.owner == TOKEN_2022_PROGRAM {
        return Err(Refusal::Unsupported(
            "a mint of Token-2022: the venue prices the token program's alone",
        ));
    }
    if account.owner != TOKEN_PROGRAM {
        return Err(Refusal::Degenerate("the mint is not a token program's"));
    }
    dad_token::mint::decimals(&account.data)
        .map(|_| ())
        .map_err(Refusal::from)
}
