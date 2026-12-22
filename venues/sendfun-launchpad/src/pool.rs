//! **A curve, opened**: what its account said when it was written,
//! and where its platform's partner config is, whose rate a trade is priced
//! at. Opening derives the curve's address, to check it, and that config's; a
//! leg derives the trader's two token accounts, and nothing else.

use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::mint as token_mint;
use dad_token::pda;
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{CurveState, PartnerConfig};
use crate::price::{at_rate, Curve, Trade};
use crate::program::{self, PARTNER_PROGRAM, PROGRAM};
use crate::trade;
use crate::INFO;

/// **What a trade is declared at**: what its instruction burnt at most on
/// the program, over the amounts and the reserves a curve can stand at, and
/// a few hundredths more. Measured in the conformance bench (the most, in
/// units): a buy 11,114; a sale 11,104.
pub const BUY_COMPUTE_UNITS: u32 = 11_700;
pub const SELL_COMPUTE_UNITS: u32 = 11_700;

const CLOSED: Refusal =
    Refusal::Inactive("the curve sold its coins, or is paused or moved: it no longer trades");

/// A curve, opened.
#[derive(Debug, Clone)]
pub struct SendFunCurve {
    key: Address,
    state: CurveState,
    base: Side,
    quote: Side,
    /// The default partner config of the curve's platform: derived once, when
    /// the curve is opened.
    partner_config: Address,
    /// The curve at its platform's rates, where it was worked out.
    worked: Worked<Result<Curve, Refusal>>,
}

impl SendFunCurve {
    /// **The curve at `key`, from what `accounts` hold of it**: its account,
    /// and its coin's mint. What [`dad_venue::Venue::open`] opens, as its own
    /// type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<SendFunCurve, Refusal> {
        SendFunCurve::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        kept: Option<&SendFunCurve>,
    ) -> Result<SendFunCurve, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = CurveState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a curve"))?;
        if state.quote_mint != WRAPPED_SOL_MINT {
            return Err(Refusal::Unsupported(
                "a curve quoted in a token other than wrapped SOL",
            ));
        }
        if state.creator_fee_mode != 0 {
            return Err(Refusal::Unsupported(
                "a creator's fee taken in a mode the module does not price",
            ));
        }
        let same_coin = kept.is_some_and(|kept| kept.state.base_mint == state.base_mint);
        if !same_coin {
            if program::curve(&state.base_mint, &state.quote_mint) != Some(key) {
                return Err(Refusal::Degenerate("the curve is not its pair's"));
            }
            // The coin is a Token-2022 mint: one whose transfer can be
            // stopped or taxed is not priced, so that no quote has to read
            // it again.
            let mint = accounts.account(&state.base_mint)?;
            if mint.owner != TOKEN_2022_PROGRAM {
                return Err(Refusal::Unsupported(
                    "a coin that is not a mint of Token-2022",
                ));
            }
            if token_mint::watched(&mint)? {
                return Err(Refusal::Unsupported(
                    "a coin whose transfers can be stopped or taxed",
                ));
            }
        }
        let partner_config = match kept {
            Some(kept) if kept.state.platform_config == state.platform_config => {
                kept.partner_config
            }
            _ => program::no_partner_config(&state.platform_config).ok_or(Refusal::Degenerate(
                "the partner config of the curve's platform cannot be derived",
            ))?,
        };
        Ok(SendFunCurve {
            key,
            partner_config,
            worked: Worked::NONE,
            base: Side {
                mint: state.base_mint,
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

    /// **The curve's numbers, at the rates its platform's partner config
    /// holds now.**
    pub fn curve(&self, accounts: &dyn Accounts) -> Result<Curve, Refusal> {
        match self.worked.at(accounts) {
            Some(worked) => worked.clone(),
            None => self.read(accounts),
        }
    }

    fn read(&self, accounts: &dyn Accounts) -> Result<Curve, Refusal> {
        let account = accounts.owned(&self.partner_config, &PARTNER_PROGRAM)?;
        let config = PartnerConfig::decode(&account.data).ok_or(Refusal::Degenerate(
            "the platform's partner config is not one",
        ))?;
        Curve::new(&self.state, &config)
            .ok_or(Refusal::Unsupported("the fees leave nothing of a trade"))
    }

    /// What refuses every trade whatever its amount, in the contract's
    /// order: zero, the mint, a curve that no longer trades. `true` for a buy: SOL goes in.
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
        if !self.state.trades() {
            return Err(CLOSED);
        }
        Ok(buy)
    }

    /// **The trade of an exact-in query**, as the program prices it: what
    /// it pays, what it takes (less than the amount where a buy takes the
    /// last coins) and its fees.
    pub fn traded(&self, q: &Query<'_>) -> Result<Trade, Refusal> {
        let buy = self.way(q)?;
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the module pins no output"));
        }
        let curve = self.curve(q.accounts)?;
        if buy {
            curve.buy(q.amount)
        } else {
            curve.sell(q.amount)
        }
        .ok_or(Refusal::NoDepth)
    }
}

impl Pool for SendFunCurve {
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

    /// The partner config of its platform, both ways; the reserves are in the
    /// curve.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        vec![self.partner_config]
    }

    /// A buy past the coins left is refused (`no_depth`): the program
    /// would take only part of its input, which a quote has no field for.
    /// [`SendFunCurve::traded`] prices it, with what it takes.
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let trade = self.traded(q)?;
        if trade.takes < q.amount {
            return Err(Refusal::NoDepth);
        }
        Ok(Quoted {
            amount: trade.amount,
            fee_amount: trade.fee,
            fee_mint: WRAPPED_SOL_MINT,
            walk_steps: None,
        })
    }

    /// The rate of a trade of no size, after the fees, rounded as the
    /// contract reads a rate (an input's worth up, an output's cost down):
    /// the fees round up and the product down, so no trade is paid more.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let buy = self.way(q)?;
        let c = self.curve(q.accounts)?;
        // Nothing to trade that way at any amount: no coin left to buy, or
        // no lamport raised to pay a sale.
        if c.base == 0 || c.quote == 0 || (buy && c.held == 0) || (!buy && c.raised == 0) {
            return Err(Refusal::NoDepth);
        }
        let (n, d) = c.rate(buy, true);
        match q.mode {
            Mode::ExactIn => at_rate(q.amount, &n, &d, true),
            Mode::ExactOut => at_rate(q.amount, &d, &n, false),
        }
        .ok_or(Refusal::NoDepth)
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let buy = if req.input == self.quote.mint && req.output == self.base.mint {
            true
        } else if req.input == self.base.mint && req.output == self.quote.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the curve's"));
        };
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the module pins no output"));
        }
        if !self.state.trades() {
            return Err(Decline::Layout(
                "the curve sold its coins, or is paused or moved: it no longer trades",
            ));
        }
        if req.recipient != req.trader {
            return Err(Decline::Recipient(
                "the program pays the token accounts of the wallet that signs",
            ));
        }
        // A buy that takes the last coins leaves the rest of its lamports
        // with the trader: a route that holds its source to the whole input
        // would refuse it, so such a leg names no place for its input.
        let whole = !buy
            || match self.curve(accounts) {
                Ok(curve) => curve
                    .buy(req.amount_in)
                    .is_none_or(|trade| trade.takes >= req.amount_in),
                Err(Refusal::NotHeld(key)) => return Err(Decline::NotHeld(key)),
                Err(Refusal::Absent(key)) => return Err(Decline::Absent(key)),
                Err(_) => {
                    return Err(Decline::Config(
                        "the platform's partner config prices no trade",
                    ))
                }
            };
        let (gives, receives) = if buy {
            (&self.quote, &self.base)
        } else {
            (&self.base, &self.quote)
        };
        let no_address = Decline::Layout("an address of the trade cannot be derived");
        let base_account = pda::ata(&req.trader, &self.base.token_program, &self.base.mint)
            .ok_or(no_address.clone())?;
        let quote_account =
            pda::ata(&req.trader, &self.quote.token_program, &self.quote.mint).ok_or(no_address)?;
        let partner_config = self.partner_config;
        let (source, destination) = if buy {
            (quote_account, base_account)
        } else {
            (base_account, quote_account)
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
                    curve: self.key,
                    base_mint: self.base.mint,
                    base_vault: self.state.base_vault,
                    quote_vault: self.state.quote_vault,
                    base_account,
                    quote_account,
                    partner_config,
                    trader: req.trader,
                    payer: req.payer,
                },
                buy,
                req.amount_in,
                req.min_out(),
            ),
            amount_in_at: whole.then_some(trade::AMOUNT_IN_AT),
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
            compute_units: if buy {
                BUY_COMPUTE_UNITS
            } else {
                SELL_COMPUTE_UNITS
            },
        })
    }

    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.read(accounts));
    }

    /// The curve as its account is now: its coin's mint is read again only
    /// where the curve names another.
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            SendFunCurve::open(self.key, accounts, Some(self))
                .map(|curve| Arc::new(curve) as Arc<dyn Pool>),
        )
    }
}
