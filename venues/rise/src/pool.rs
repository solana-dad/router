//! **A market, opened**: what its account said when it was written, which is
//! all a quote and a leg read. Opening derives the market's address, to
//! check it, and the two vaults a trade names beside the market's own; a leg
//! derives the trader's two token accounts, and nothing else.

use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::mint as token_mint;
use dad_token::pda;
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk,
};

use crate::accounts::MarketState;
use crate::price::{at_rate, Curve, Found, Trade};
use crate::program::{self, PROGRAM};
use crate::trade;
use crate::INFO;

/// **What a buy is declared at**: this, and so much for each time the
/// program halves the coins it may pay ([`Curve::halvings`]), before the
/// hinge or past it. Measured in the conformance bench: a buy burnt 53,000 to
/// 66,000 and 2,700 a halving on the line, 5,100 to 7,000 past the hinge.
pub const BUY_COMPUTE_UNITS: u32 = 72_000;
pub const HALVING_UNITS: u32 = 2_800;
pub const HINGED_HALVING_UNITS: u32 = 6_700;

/// **What a sale is declared at**, by what the program finds again after it
/// ([`Found`]). Measured, the least and the most a sale burnt: 41,383 and
/// 91,145 with nothing found, 164,159 and 194,385 for a ramp's end, 213,205
/// and 241,939 past the hinge, 92,516 and 101,226 on a line. A market that
/// other trades bring onto its ramp first burns more than was declared.
pub const fn sell_compute_units(found: Found) -> u32 {
    match found {
        Found::Nothing => 95_000,
        Found::OnALine => 110_000,
        Found::Ramp => 200_000,
        Found::RampPastTheHinge => 248_000,
    }
}

const CLOSED: Refusal = Refusal::Inactive("the market is closed that way");

/// A market, opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RisePool {
    key: Address,
    state: MarketState,
    curve: Curve,
    base: Side,
    quote: Side,
    team_vault: Address,
    reflection_vault: Address,
}

impl RisePool {
    /// **The market at `key`, from what `accounts` hold of it**: its account
    /// and its two mints. What [`dad_venue::Venue::open`] opens, as its own
    /// type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<RisePool, Refusal> {
        RisePool::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        kept: Option<&RisePool>,
    ) -> Result<RisePool, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = MarketState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a market"))?;
        if state.market_kind != 0 {
            return Err(Refusal::Unsupported(
                "a launch, traded by instructions of its own",
            ));
        }
        if !state.heals() {
            return Err(Refusal::Unsupported(
                "a market whose floor does not follow its trades",
            ));
        }
        let curve = Curve::new(&state).ok_or(Refusal::Unsupported(
            "a curve of a kind or of parameters the module does not price",
        ))?;
        let pair = |state: &MarketState| (state.coin, state.collateral, state.collateral_program);
        if let Some(kept) = kept.filter(|kept| pair(&kept.state) == pair(&state)) {
            return Ok(RisePool {
                state,
                curve,
                ..*kept
            });
        }
        if program::market(&state.coin) != Some(key) {
            return Err(Refusal::Degenerate("the market is not its coin's"));
        }
        // A mint whose transfer can be stopped or taxed is not priced, so
        // that no quote has to read it again.
        for (mint, owner) in [
            (&state.coin, TOKEN_2022_PROGRAM),
            (&state.collateral, state.collateral_program),
        ] {
            if owner != TOKEN_2022_PROGRAM && owner != TOKEN_PROGRAM {
                return Err(Refusal::Degenerate("a mint of no token program"));
            }
            if token_mint::watched(&accounts.owned(mint, &owner)?)? {
                return Err(Refusal::Unsupported(
                    "a mint whose transfers can be stopped or taxed",
                ));
            }
        }
        let vault = |vault: Option<Address>| {
            vault.ok_or(Refusal::Degenerate(
                "a vault of the market cannot be derived",
            ))
        };
        Ok(RisePool {
            key,
            team_vault: vault(program::team_vault(&state.collateral))?,
            reflection_vault: vault(program::reflection_vault(&key))?,
            base: Side {
                mint: state.coin,
                token_program: TOKEN_2022_PROGRAM,
                native: false,
            },
            quote: Side {
                mint: state.collateral,
                token_program: state.collateral_program,
                native: false,
            },
            state,
            curve,
        })
    }

    /// The market's account, as it was opened.
    pub const fn state(&self) -> &MarketState {
        &self.state
    }

    /// The market's numbers, as it was opened.
    pub const fn curve(&self) -> &Curve {
        &self.curve
    }

    /// What refuses every trade whatever its amount, in the contract's
    /// order: zero, the mint, a market closed that way. `true` for a buy:
    /// the collateral goes in.
    fn way(&self, q: &Query<'_>) -> Result<bool, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let buy = if q.input == self.quote.mint {
            true
        } else if q.input == self.base.mint {
            false
        } else {
            return Err(Refusal::NotThePool);
        };
        if self.open_to(buy) {
            Ok(buy)
        } else {
            Err(CLOSED)
        }
    }

    /// What a trade of `amount` is declared at.
    fn units(&self, buy: bool, amount: u64) -> u32 {
        if buy {
            let (halvings, hinged) = self.curve.halvings(amount);
            let each = if hinged {
                HINGED_HALVING_UNITS
            } else {
                HALVING_UNITS
            };
            BUY_COMPUTE_UNITS + halvings * each
        } else {
            sell_compute_units(self.curve.found_again(amount))
        }
    }

    const fn open_to(&self, buy: bool) -> bool {
        if buy {
            self.state.buys()
        } else {
            self.state.sells()
        }
    }

    /// **The trade of an exact-in query**, as the program prices it.
    pub fn traded(&self, q: &Query<'_>) -> Result<Trade, Refusal> {
        let buy = self.way(q)?;
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the program pins no output"));
        }
        if buy {
            self.curve.buy(q.amount)
        } else {
            self.curve.sell(q.amount)
        }
        .ok_or(Refusal::NoDepth)
    }
}

impl Pool for RisePool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    /// The coin is the base and its collateral the quote.
    fn pair(&self) -> Pair {
        Pair {
            base: self.base,
            quote: self.quote,
        }
    }

    /// Nothing beside the market: its supply and its reserves are in it.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        Vec::new()
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let trade = self.traded(q)?;
        Ok(Quoted {
            amount: trade.amount,
            fee_amount: trade.fee,
            fee_mint: self.quote.mint,
            walk_steps: None,
        })
    }

    /// The rate of a trade of no size, after the fees, rounded as the
    /// contract reads a rate (an input's worth up, an output's cost down).
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let buy = self.way(q)?;
        let (n, d) = self.curve.rate(buy).ok_or(Refusal::NoDepth)?;
        match q.mode {
            Mode::ExactIn => at_rate(q.amount, &n, &d, true),
            Mode::ExactOut => at_rate(q.amount, &d, &n, false),
        }
        .ok_or(Refusal::NoDepth)
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let buy = if req.input == self.quote.mint && req.output == self.base.mint {
            true
        } else if req.input == self.base.mint && req.output == self.quote.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the market's"));
        };
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the program pins no output"));
        }
        if !self.open_to(buy) {
            return Err(Decline::Layout("the market is closed that way"));
        }
        if req.recipient != req.trader {
            return Err(Decline::Recipient(
                "the program pays the token accounts of the wallet that signs",
            ));
        }
        let (gives, receives) = if buy {
            (&self.quote, &self.base)
        } else {
            (&self.base, &self.quote)
        };
        let account = |side: &Side| {
            pda::ata(&req.trader, &side.token_program, &side.mint)
                .ok_or(Decline::Layout("an address of the trade cannot be derived"))
        };
        let (source, destination) = (account(gives)?, account(receives)?);
        let (cash_account, coin_account) = if buy {
            (source, destination)
        } else {
            (destination, source)
        };
        let needs = |address: Address, side: &Side| TokenAccount {
            address,
            owner: req.trader,
            mint: side.mint,
            token_program: side.token_program,
        };
        Ok(Leg {
            swap: trade::swap(
                &trade::Accounts {
                    trader: req.trader,
                    market: self.key,
                    vault: self.state.vault,
                    creator_claim: self.state.creator_claim,
                    team_vault: self.team_vault,
                    reflection_vault: self.reflection_vault,
                    coin: self.base.mint,
                    collateral: self.quote.mint,
                    collateral_program: self.quote.token_program,
                    cash_account,
                    coin_account,
                },
                buy,
                req.amount_in,
                req.min_out(),
            ),
            amount_in_at: Some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: gives.token_program,
            output_token_program: receives.token_program,
            before: Vec::new(),
            token_accounts: vec![needs(source, gives), needs(destination, receives)],
            // The swap creates nothing: the assembler creates both token
            // accounts before it.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: self.units(buy, req.amount_in),
        })
    }

    /// The market as its account is now: its mints are read again only where
    /// it names others.
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            RisePool::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }
}
