//! Pump.fun's bonding curve as a protocol module.
//!
//! One curve per mint, at an address derived from the mint. The curve's
//! account does not name its mint, so a curve is opened from its mint
//! ([`Venue::derive`]) or from a trade on it, never from its address alone.
//! It is quoted in native SOL (the trader's own lamports) or in a token.
//!
//! Modules: [`program`] (addresses, seeds, discriminators), [`accounts`] (the
//! curve, the program's `Global`, the fee program's `FeeConfig`), [`price`]
//! (what a trade pays), [`trade`] (the instructions), [`frame`] (the curve in
//! a pool frame, and a curve opened from frames). [`Curve`] is an opened
//! curve that quotes and builds.
//!
//! # What the program supports
//!
//! - Exact output on a buy (`buy_v3`, `buy_v2`), not on a sale.
//! - A buy can pay any token account, so a leg can buy for another wallet. A
//!   sale pays only the signer (its lamports, or its associated token account
//!   on a token-quoted curve).
//! - A leg is the curve's own instruction (`buy_v3`, `buy_exact_quote_in_v3`,
//!   `sell_v3`, or the V2 forms on a cashback coin), sent alone or as a step
//!   of a route through the `swap` program. The pool program's
//!   `multi_hop_swap` is not built.
//!
//! # Pricing
//!
//! - Spot price ([`dad_venue::Pool::at_spot`]) on the virtual reserves: an
//!   atom of quote buys `vt · 10⁴ / (vq · (10⁴ + bps))` tokens, a token atom
//!   sells for `vq · (10⁴ − bps) / (vt · 10⁴)`, the fee rates on top of a buy
//!   and out of a sale. A trade the curve fills is never paid more.
//! - Creation-slot tax: a trade in or before the coin's creation slot, by
//!   anyone but the exempt creator, pays `Global.block0_tax_bps` extra. A
//!   quote names no wallet, so it carries the tax there; [`Curve::quote_for`]
//!   quotes a known wallet. Curves older than the tax never pay it.
//! - Rent: at a trader's first trade the program charges the rent of its
//!   volume account, and tops up what the curve's account lacks of its rent
//!   (at most the rent of today's 206-byte account, 1,696,720 lamports at
//!   5,080 a byte). A leg declares both ([`dad_venue::Leg::payer_rent`]); when
//!   another wallet pays, the leg sends the curve's shortfall ahead of the
//!   trade, computed from the caller's copy of the curve and of `Rent`.
//! - An exact-in buy names its whole spend. On some spends its net and its
//!   fees, each rounded, come to an atom less: the program takes that much,
//!   and the atom stays with the trader ([`dad_venue::Pool::keeps_input`]).
//!
//! # Guarantees
//!
//! - An exact-in buy's minimum is the request's but never below one atom (the
//!   program refuses zero). A sale's minimum and a pinned buy's maximum are
//!   the request's own.
//! - What a leg sends a curve is bounded by the rent of today's account at the
//!   caller's `Rent` rate. A copy behind by more than that is declined
//!   (`Decline::Layout`); a `Rent` copy above the highest rate the chain has
//!   charged (6,960 lamports a byte) gives no rate and no leg
//!   (`Decline::Config`).
//! - [`dad_venue::Pool::quote_after`] carries what the curve's account still
//!   lacks, so the next leg declares exactly what the program takes next.
//!
//! # Limits
//!
//! - A buy past the curve's last token is paid more than the answer, with no
//!   fixed bound: the rest is bought on the pool the migration opens, which is
//!   priced on whatever sits in the curve's token account. By the program's
//!   own numbers the excess is about 245 parts per million on a SOL-quoted
//!   curve and 68 on a token-quoted one, but anyone can send tokens to that
//!   account and raise it. The buyer is only ever paid more, never less.
//! - No mint that withholds a transfer fee is priced (`unsupported`); the
//!   program creates coins without one.
//! - A curve opened from frames does not know its account's lamports; after a
//!   swap it assumes the account holds what the curve owes, so only there the
//!   next leg may be inexact on an account that is behind.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
mod curve;
pub mod decode;
pub mod frame;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::row::{CAP_EXACT_OUT_PINNED, MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, SignerBound, Venue, VenueId, Watch,
};

pub use curve::{Creation, CreatorRate, Curve, ACCUMULATOR_LEN};

use accounts::BondingCurve;
use program::{account, instruction, FEE_PROGRAM, PROGRAM};

/// The module.
pub struct PumpFun;

/// The module's one value: what a registry is handed.
pub static MODULE: PumpFun = PumpFun;

static INFO: Info = Info {
    id: VenueId(0),
    name: "PumpFunBc",
    label: "PumpFun",
    aliases: &["pump", "pump.fun", "Pumpfun Bonding Curve"],
    program: PROGRAM,
    image: Image::Upgradeable(10_485_760),
    // The V2 trades name the fee program; the V3 ones do not.
    also_loads: &[(FEE_PROGRAM, Image::Upgradeable(948_989))],
    kind: Kind::Curve,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
        sell: false,
    },
    signer_bound_output: SignerBound {
        buy: false,
        sell: true,
    },
    watch: &[
        Watch {
            owner: PROGRAM,
            role: Role::Pool,
            prefix: &account::BONDING_CURVE,
            len: None,
        },
        Watch {
            owner: PROGRAM,
            role: Role::Config,
            prefix: &account::GLOBAL,
            len: None,
        },
        Watch {
            owner: FEE_PROGRAM,
            role: Role::Config,
            prefix: &account::FEE_CONFIG,
            len: None,
        },
    ],
    // Each build the cases ran, the older ones too: a router that reads
    // an old copy of a program is not made wrong by it (docs/upgrade.md).
    proved: &[
        ProgramBuild::new(
            PROGRAM,
            "0630a8108569c1c7a5b833c6e11276ebac03c801c495b1685fcfac99bf865cc5",
            469_055_660,
        ),
        ProgramBuild::new(
            FEE_PROGRAM,
            "5b6ceda57863f0dcc3e0e3623052f8342c2c81883379699e71d7ed5383cb3dcf",
            456_132_171,
        ),
        ProgramBuild::new(
            PROGRAM,
            "0d3baab02d7549b747b3901281d0d33042dd3a0f0478ca08047a935dec8c4edc",
            474_715_515,
        ),
        ProgramBuild::new(
            FEE_PROGRAM,
            "a2f8ffec6c018fd5d006041753c59fc47c29dfd572759264045b6fa03b8a2957",
            471_854_409,
        ),
        // The build of 04-12, the cases' since 05-12.
        ProgramBuild::new(
            PROGRAM,
            "9278b7bc2876e3507b0e9b6aa5cde07063a2fa05da68f6de29a6eba61d684447",
            477_469_970,
        ),
    ],
    // What a list of venues writes of it: the spellings it has always
    // listed.
    words: dad_venue::Words {
        aliases: Some(&[
            "Pumpfun",
            "pump",
            "pump.fun",
            "PumpFunBc",
            "pumpfun-bc",
            "Pumpfun Bonding Curve",
        ]),
        ..dad_venue::Words::OF_ITS_KIND
    },
};

/// A rule on an eight-byte discriminator: the exact length of the data, and
/// where the minimum output sits in it.
const fn rule(discriminator: [u8; 8], data_len: u16, min_off: u16) -> FloorRule {
    FloorRule {
        disc_len: 8,
        disc: discriminator,
        data_len,
        mode_off: MODE_NONE,
        mode_val: 0,
        zero_off: 0,
        zero_len: 0,
        min_off,
    }
}

/// The three instructions whose second amount is a real minimum: the
/// exact-in buy and the sale of the V3 family, and the exact-in buy of V2.
/// The pinned-output buys have none: there the second amount is the
/// ceiling of the quote. A row holds three rules, so the V2 sale goes
/// without: it keeps the minimum the leg writes.
static RULES: [FloorRule; 3] = [
    rule(instruction::BUY_EXACT_QUOTE_IN_V3, 24, 16),
    rule(instruction::SELL_V3, 24, 16),
    rule(instruction::BUY_EXACT_QUOTE_IN_V2, 24, 16),
];

impl Venue for PumpFun {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's swaps: every buy and sale, of each version, and a route's curve hops.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[
            &decode::discriminator::BUY,
            &decode::discriminator::BUY_EXACT_SOL_IN,
            &decode::discriminator::SELL,
            &instruction::BUY_V2,
            &instruction::BUY_EXACT_QUOTE_IN_V2,
            &instruction::SELL_V2,
            &instruction::BUY_V3,
            &instruction::BUY_EXACT_QUOTE_IN_V3,
            &instruction::SELL_V3,
            &decode::discriminator::MULTI_HOP_CURVE_SWAP,
        ]
    }

    /// No pair from a curve's bytes: a curve does not name its mint, and
    /// is found from it ([`Venue::derive`]).
    fn names(&self, _role: Role, _data: &[u8]) -> Option<Named> {
        None
    }

    /// A curve trades until it is complete.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        let curve = BondingCurve::decode(data).filter(|_| role == Role::Pool)?;
        Some(!curve.complete)
    }

    /// The curve of `mint`: one address, whatever the curve is quoted in.
    /// Every curve is found so, and the module has no scan.
    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        program::bonding_curve(mint)
            .map(|curve| Candidate::of_mint(curve, *mint))
            .into_iter()
            .collect()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        open(at, accounts, None).map(|curve| Arc::new(curve) as Arc<dyn Pool>)
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // A curve has no pair of pool vaults for the bound to read.
            max_impact_bps: 0,
            caps: CAP_EXACT_OUT_PINNED,
            rules: &RULES,
        }
    }
}

/// **The curve at `at`, from its account, as its own type**: what
/// [`Venue::open`] opens, with what the module answers besides a pool's
/// questions ([`Curve::quote_for`]).
pub fn open_curve(at: &Candidate, accounts: &dyn Accounts) -> Result<Curve, Refusal> {
    open(at, accounts, None)
}

/// **The curve at `at`, from its account**: [`Venue::open`], with what
/// `kept`, the same curve at an earlier state, derived from the same keys
/// (its address, its token accounts, its own addresses): those are not
/// derived again ([`Pool::reopen`]).
pub(crate) fn open(
    at: &Candidate,
    accounts: &dyn Accounts,
    kept: Option<&Curve>,
) -> Result<Curve, Refusal> {
    let account = accounts.owned(&at.pool, &PROGRAM)?;
    let state = BondingCurve::decode(&account.data)
        .ok_or(Refusal::Degenerate("the account is not a bonding curve"))?;
    let mint = at.mint.ok_or(Refusal::Unsupported(
        "a curve does not name its mint: open it from its mint or from a trade on it",
    ))?;
    let (curve, curve_bump) = match kept.and_then(|kept| kept.bump_of(&at.pool, &mint)) {
        Some(bump) => (at.pool, bump),
        None => program::bonding_curve_with_bump(&mint)
            .ok_or(Refusal::Degenerate("the curve is not this mint's"))?,
    };
    if curve != at.pool {
        return Err(Refusal::Degenerate("the curve is not this mint's"));
    }
    // Each mint is read once: for its token program, and for what a
    // transfer of it burns.
    let mint_of = |key: &Address| {
        let account = accounts.account(key)?;
        if dad_token::address::is_token_program(&account.owner) {
            Ok(account)
        } else {
            Err(Refusal::Degenerate("the mint is not a token program's"))
        }
    };
    let base_mint = mint_of(&mint)?;
    let quote_mint = state.quote();
    let quote_mint = if quote_mint == WRAPPED_SOL_MINT {
        None
    } else {
        Some(mint_of(&quote_mint)?)
    };
    Curve::new(
        at.pool,
        curve_bump,
        mint,
        &base_mint,
        quote_mint.as_ref(),
        &state,
        account.lamports,
        account.data.len(),
        kept,
    )
}
