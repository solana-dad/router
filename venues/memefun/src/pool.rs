//! **A curve, opened**: what its account said when it was written, which is
//! all a quote and a leg read. A leg derives the wallets' two token accounts
//! and nothing else.

use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::pda;
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk,
};

use crate::accounts::CurveState;
use crate::price::{at_rate, Curve, Shape, Unpriced};
use crate::program::{self, PROGRAM};
use crate::trade;
use crate::INFO;

/// **What a trade is declared at**: what its instruction burnt at most on
/// the program, over the amounts and the lamports raised a curve can stand
/// at, and a few hundredths more. Measured (the most, in units): a buy
/// 28,163, a sale of the linear shape 28,267, one of the tapered 39,000,
/// whose lamports left the program finds by halves.
pub const BUY_COMPUTE_UNITS: u32 = 29_500;
pub const SELL_COMPUTE_UNITS: u32 = 29_500;
pub const TAPERED_SELL_COMPUTE_UNITS: u32 = 41_000;

/// A curve, opened.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemefunPool {
    key: Address,
    state: CurveState,
    curve: Curve,
    base: Side,
    quote: Side,
}

impl MemefunPool {
    /// **The curve at `key`, from what `accounts` hold of it**: its account.
    /// What [`dad_venue::Venue::open`] opens, as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<MemefunPool, Refusal> {
        MemefunPool::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        kept: Option<&MemefunPool>,
    ) -> Result<MemefunPool, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = CurveState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a curve"))?;
        let curve = Curve::new(&state).map_err(|why| match why {
            Unpriced::Shape => {
                Refusal::Unsupported("a shape of the curve this module does not price")
            }
            Unpriced::Drain => {
                Refusal::Unsupported("a drain of the curve this module does not price")
            }
            Unpriced::Fees => Refusal::Degenerate("the curve's fees are the whole trade"),
            Unpriced::Empty => Refusal::Degenerate("the curve has no reserves to price on"),
        })?;
        if kept.is_none_or(|kept| kept.state.mint != state.mint)
            && program::curve(&state.mint) != Some(key)
        {
            return Err(Refusal::Degenerate("the curve is not its coin's"));
        }
        Ok(MemefunPool {
            key,
            curve,
            // The program makes every coin's mint itself, under Token-2022,
            // with the pointer to its texts and no other extension.
            base: Side {
                mint: state.mint,
                token_program: TOKEN_2022_PROGRAM,
                native: false,
            },
            quote: Side {
                mint: WRAPPED_SOL_MINT,
                token_program: TOKEN_PROGRAM,
                native: false,
            },
            state,
        })
    }

    /// The curve's account, as it was opened.
    pub const fn state(&self) -> &CurveState {
        &self.state
    }

    /// The curve's numbers, as it was opened.
    pub const fn curve(&self) -> &Curve {
        &self.curve
    }

    /// What refuses every trade whatever its amount, in the contract's
    /// order: zero, the mint. `true` for a buy: SOL goes in.
    fn way(&self, q: &Query<'_>) -> Result<bool, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        if q.input == self.quote.mint {
            Ok(true)
        } else if q.input == self.base.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// The spot answer of a query ([`Pool::at_spot`]), and whether it is a
    /// buy.
    fn spot(&self, q: &Query<'_>) -> Result<(u64, bool), Refusal> {
        let buy = self.way(q)?;
        // Nothing to trade that way at any amount: a curve with no coin
        // left, or with no lamports to pay a sale.
        if (buy && self.curve.held == 0) || (!buy && self.curve.raised == 0) {
            return Err(Refusal::NoDepth);
        }
        let (n, d) = self.curve.rate(buy).ok_or(Refusal::NoDepth)?;
        let answer = match q.mode {
            Mode::ExactIn => at_rate(q.amount, &n, &d, true),
            Mode::ExactOut => at_rate(q.amount, &d, &n, false),
        }
        .ok_or(Refusal::NoDepth)?;
        Ok((answer, buy))
    }
}

impl Pool for MemefunPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    /// The coin is the base and wrapped SOL the quote.
    fn pair(&self) -> Pair {
        Pair {
            base: self.base,
            quote: self.quote,
        }
    }

    /// Nothing beside the curve: its prices and fees are its own.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        Vec::new()
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let buy = self.way(q)?;
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        let trade = if buy {
            self.curve.buy(q.amount)
        } else {
            self.curve.sell(q.amount)
        }
        .ok_or(Refusal::NoDepth)?;
        Ok(Quoted {
            amount: trade.amount,
            fee_amount: trade.fee,
            fee_mint: WRAPPED_SOL_MINT,
            walk_steps: None,
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.spot(q).map(|(answer, _)| answer)
    }

    /// **The small-trade bound** ([`Curve::over_the_rate`]): what the
    /// program's floors leave of a buy or a sale; nothing for an amount of
    /// the output, which the program pins on neither side, and nothing
    /// where there is no answer.
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        if q.mode == Mode::ExactOut {
            return 0;
        }
        self.spot(q)
            .map_or(0, |(_, buy)| self.curve.over_the_rate(buy, q.amount))
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let buy = if req.input == self.quote.mint && req.output == self.base.mint {
            true
        } else if req.input == self.base.mint && req.output == self.quote.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the curve's"));
        };
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        let (gives, receives) = if buy {
            (&self.quote, &self.base)
        } else {
            (&self.base, &self.quote)
        };
        let no_address = Decline::Layout("an address of the trade cannot be derived");
        let source =
            pda::ata(&req.trader, &gives.token_program, &gives.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &receives.token_program, &receives.mint).ok_or(no_address)?;
        let needs = |address: Address, owner: Address, side: &Side| TokenAccount {
            address,
            owner,
            mint: side.mint,
            token_program: side.token_program,
        };
        Ok(Leg {
            swap: trade::swap(
                &trade::Accounts {
                    curve: self.key,
                    token_vault: self.state.token_vault,
                    sol_vault: self.state.sol_vault,
                    source,
                    destination,
                    trader: req.trader,
                    mint: self.base.mint,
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
            token_accounts: vec![
                needs(source, req.trader, gives),
                needs(destination, req.recipient, receives),
            ],
            // The swap creates nothing: the assembler creates both token
            // accounts before it.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: match (buy, self.curve.shape) {
                (true, _) => BUY_COMPUTE_UNITS,
                (false, Shape::Linear) => SELL_COMPUTE_UNITS,
                (false, Shape::Tapered) => TAPERED_SELL_COMPUTE_UNITS,
            },
        })
    }

    /// The curve as its account is now: its address is its coin's while it
    /// names the same coin.
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            MemefunPool::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }
}
