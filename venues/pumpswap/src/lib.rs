//! PumpSwap as a protocol module: constant-product pools of two token vaults,
//! priced on the base vault and on the quote vault plus a signed virtual
//! reserve carried by the pool's account.
//!
//! A pool names its mints and vaults in its own account, so it opens from its
//! address. The pool a coin's bonding curve migrates into is at an address
//! derived from the coin and its curve's quote mint
//! ([`program::canonical_pool`]), known before the pool exists.
//!
//! Modules: [`program`] (addresses, seeds, discriminators, pool derivation),
//! [`accounts`] (the pool, `GlobalConfig`, the fee program's `FeeConfig`),
//! [`price`] (what a swap pays), [`trade`] (the instructions), [`frame`] (the
//! pool in a feed's pool frames, and a pool opened from them).
//! [`PumpSwapPool`] is an opened pool that quotes and builds; it also exposes
//! its reserves ([`PumpSwapPool::tracked_reserves`]) and fee
//! ([`PumpSwapPool::fee_bps`]).
//!
//! # What the program supports
//!
//! - Exact output on a buy (`buy_v2`, `buy`), not on a sale.
//! - It pays into the token account the instruction names, so a leg can pay
//!   another wallet.
//! - Either side is a token account; SOL is traded wrapped.
//! - It creates none of the fee wallets' token accounts; a leg asks for them,
//!   except on pools quoted in wrapped SOL, where they all exist on chain.
//!
//! # Pricing
//!
//! - Spot price ([`dad_venue::Pool::at_spot`]): an atom of quote buys
//!   `B · 10⁴ / (Q · (10⁴ + bps))` of base, an atom of base sells for
//!   `Q · (10⁴ − bps) / (B · 10⁴)`, on the base vault and the effective quote
//!   reserve, at the three fee rates the fee program picks for the pool. A
//!   swap is paid less (its price impact, a few atoms of rounding): never more.
//! - Rent the venue charges beside a swap ([`dad_venue::Leg::payer_rent`]):
//!   the trader's volume account if missing, and what an older, shorter pool
//!   account lacks of rent when a swap extends it. When another wallet pays,
//!   the leg pays both ahead of the swap: it creates the volume account
//!   (a no-op if it exists) and transfers the pool's exact shortfall,
//!   computed from the caller's copies of the pool and of `Rent`.
//!
//! - An exact-in buy names its whole spend. On some spends, one in some
//!   thousands, its net and its fees come to an atom less: the program takes
//!   that much, and the atom stays with the trader
//!   ([`dad_venue::Pool::keeps_input`]).
//!
//! # Guarantees
//!
//! - An exact-in buy's minimum is the request's but never below one atom (the
//!   program refuses a buy of nothing); a sale's minimum is the request's own.
//! - A `Rent` copy that does not parse, needs floating point, or is above the
//!   highest rate mainnet has charged (6,960 lamports a byte,
//!   [`dad_token::rent::LAMPORTS_PER_BYTE_CEILING`]) gives no leg (`config`,
//!   with the reason from [`dad_token::rent::NoRate::reason`]).
//! - Stale copies can only overpay the pool, and by a bounded amount: never
//!   more than the rent of the whole account at the highest rate, 2,888,400
//!   lamports.
//!
//! # Limits
//!
//! - Not priced (`unsupported`): a mint withholding a Token-2022 transfer fee
//!   at the current epoch, a paused mint, a mint with a transfer hook or that
//!   does not transfer, a migrated pool quoted in Token-2022 wrapped SOL, and
//!   a swap that would overflow a vault.
//! - Not opened: a cashback coin's pool with no coin creator.
//! - The program's admin can switch buys or sales off on every pool at once
//!   (`GlobalConfig`); while a side is off its quote is `inactive` and its leg
//!   is declined.
//! - Without the caller's copy of `Rent`, there is no leg for another payer on
//!   a pool of an older layout (the leg names the sysvar it needs).
//! - If the trader closed its volume account after the caller read it, or the
//!   chain's rent rate rose since the caller's copy, the program charges the
//!   difference to the trader inside the swap.

#![forbid(unsafe_code)]
#![doc(test(attr(forbid(unsafe_code))))]

pub mod accounts;
pub mod decode;
pub mod frame;
mod pool;
pub mod price;
pub mod program;
pub mod trade;

use std::sync::Arc;

use dad_token::address::WRAPPED_SOL_MINT;
use dad_venue::row::{CAP_EXACT_OUT_PINNED, MAX_SLACK_BPS_CAP, MODE_NONE};
use dad_venue::{
    Accounts, Address, Candidate, FloorRule, Image, Info, Inverse, Kind, Named, PinsOutput, Pool,
    ProgramBuild, Refusal, Role, Row, Scan, SignerBound, Venue, VenueId, Watch,
};

pub use pool::{CreatorRate, PumpSwapPool, ACCUMULATOR_LEN, MAYHEM_SUPPLY};

use accounts::PoolState;
use program::{account, instruction, FEE_PROGRAM, PROGRAM, USDC_MINT};

/// A pool's account as `open` reads its bytes: a pool's, of two mints.
fn pool_state(role: Role, data: &[u8]) -> Option<PoolState> {
    let state = PoolState::decode(data).filter(|_| role == Role::Pool)?;
    (state.base_mint != state.quote_mint).then_some(state)
}

/// The module.
pub struct PumpSwap;

/// The module's one value: what a registry is handed.
pub static MODULE: PumpSwap = PumpSwap;

static INFO: Info = Info {
    id: VenueId(1),
    name: "PumpSwap",
    label: "PumpSwap",
    aliases: &["Pumpfun AMM", "PumpAmm"],
    program: PROGRAM,
    image: Image::Upgradeable(10_485_760),
    // The first family of swaps names the fee program; the second does
    // not.
    also_loads: &[(FEE_PROGRAM, Image::Upgradeable(948_989))],
    kind: Kind::Vaults,
    inverse: Inverse::Closed,
    pins_output: PinsOutput {
        buy: true,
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
            prefix: &account::GLOBAL_CONFIG,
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
            "51a5f6a7fb5a812de7686e593ce6159f6ee59b15771a3d5d37ab661c46d64586",
            458_921_517,
        ),
        ProgramBuild::new(
            FEE_PROGRAM,
            "5b6ceda57863f0dcc3e0e3623052f8342c2c81883379699e71d7ed5383cb3dcf",
            456_132_171,
        ),
        ProgramBuild::new(
            PROGRAM,
            "1e34f8394915a9ae66d000d10bda7388fc9a6199457517f388d4915ac579670a",
            471_854_493,
        ),
        ProgramBuild::new(
            FEE_PROGRAM,
            "a2f8ffec6c018fd5d006041753c59fc47c29dfd572759264045b6fa03b8a2957",
            471_854_409,
        ),
        // The build of 04-12, the cases' since 05-12.
        ProgramBuild::new(
            PROGRAM,
            "74db8c466746205890d3b5a2d46ef39139b1b1dcce92162d311d04fce295c2d7",
            477_469_907,
        ),
    ],
    // What a list of venues writes of it: the spellings it has always
    // listed.
    words: dad_venue::Words {
        aliases: Some(&[
            "Pumpswap",
            "pump-swap",
            "pumpamm",
            "pump-amm",
            "Pumpfun AMM",
            "Pump.fun Amm",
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
/// exact-in buy and the sale of the second family, and the exact-in buy of
/// the first with its last byte clear. The pinned-output buys have none:
/// there the second amount is the ceiling of the quote. A row holds three
/// rules, so the first family's sale goes without: it keeps the minimum
/// the leg writes.
static RULES: [FloorRule; 3] = [
    rule(instruction::BUY_EXACT_QUOTE_IN_V2, 24, 16),
    rule(instruction::SELL_V2, 24, 16),
    FloorRule {
        zero_off: 24,
        zero_len: 1,
        ..rule(instruction::BUY_EXACT_QUOTE_IN, 25, 16)
    },
];

impl Venue for PumpSwap {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The program's swaps: every buy and sale, of each family, a route through the pools, and a buy whose coins are burnt.
    fn swaps(&self) -> &'static [&'static [u8]] {
        &[
            &instruction::BUY,
            &instruction::BUY_EXACT_QUOTE_IN,
            &instruction::SELL,
            &instruction::BUY_V2,
            &instruction::BUY_EXACT_QUOTE_IN_V2,
            &instruction::SELL_V2,
            &decode::discriminator::MULTI_HOP_SWAP,
            &decode::discriminator::BOOST_BUY_AND_BURN,
        ]
    }

    /// The pools `mint`'s curve can migrate into where it is quoted in SOL
    /// or in USDC: two addresses, neither of which has to exist. The pool
    /// of a coin quoted in another mint is derived with that mint
    /// ([`program::canonical_pool`]).
    fn derive(&self, mint: &Address) -> Vec<Candidate> {
        [WRAPPED_SOL_MINT, USDC_MINT]
            .iter()
            .filter_map(|quote| program::canonical_pool(mint, quote))
            .map(|pool| Candidate::of_mint(pool, *mint))
            .collect()
    }

    /// The pool a curve of `coin` quoted in `quote` migrates into, where
    /// [`Venue::derive`] does not name it: a quote other than SOL and
    /// USDC.
    fn successors_in(&self, coin: &Address, quote: &Address) -> Vec<Candidate> {
        if quote == coin || *quote == WRAPPED_SOL_MINT || *quote == USDC_MINT {
            return Vec::new();
        }
        program::canonical_pool(coin, quote)
            .map(|pool| Candidate::of_mint(pool, *coin))
            .into_iter()
            .collect()
    }

    /// The base and the quote, each with its vault: the account names all
    /// four.
    fn names(&self, role: Role, data: &[u8]) -> Option<Named> {
        let state = pool_state(role, data)?;
        Some(Named {
            mints: [state.base_mint, state.quote_mint],
            vaults: [
                Some(state.pool_base_token_account),
                Some(state.pool_quote_token_account),
            ],
        })
    }

    /// Nothing in a pool's account stops it: the switches that stop a
    /// side of every pool are the global config's.
    fn trading(&self, role: Role, data: &[u8]) -> Option<bool> {
        pool_state(role, data).map(|_| true)
    }

    /// The pools that are not a coin's canonical one, by their base and by
    /// their quote.
    fn scan(&self, mint: &Address) -> Vec<Scan> {
        [PoolState::BASE_MINT_AT, PoolState::QUOTE_MINT_AT]
            .map(|at| Scan {
                program: PROGRAM,
                len: None,
                at: (at as u16, mint.to_bytes()),
            })
            .to_vec()
    }

    fn open(&self, at: &Candidate, accounts: &dyn Accounts) -> Result<Arc<dyn Pool>, Refusal> {
        PumpSwapPool::open(at.pool, at.mint, accounts, None)
            .map(|pool| Arc::new(pool) as Arc<dyn Pool>)
    }

    fn row(&self) -> Row {
        Row {
            max_slack_bps: MAX_SLACK_BPS_CAP,
            // The bound reads the pool's two vaults: it has a meaning here.
            max_impact_bps: 500,
            caps: CAP_EXACT_OUT_PINNED,
            rules: &RULES,
        }
    }
}
