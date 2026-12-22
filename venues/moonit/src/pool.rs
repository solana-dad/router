//! **A curve, opened**: what its account said when it was written. A quote
//! prices on it and on the program's config, which it reads at every
//! call; a leg reads the config too, for the wallets the fee is paid to,
//! and derives the trader's token account and the curve's.

use std::sync::Arc;

use dad_num::U256;
use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::pda;
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{Config, CurveAccount, CurveType};
use crate::price::{Curve, Shape, Trade, BPS, DECIMAL_SCALE};
use crate::program::{self, CONFIG, PROGRAM};
use crate::trade::{self, Amounts};
use crate::INFO;

/// **What a trade is declared at**: the most its instruction burnt on the
/// recorded curves, over amounts from an atom to the largest each curve
/// takes, and a few hundredths more, by shape, by side and by what is
/// pinned. The line's buy with its SOL pinned and its sale with its SOL
/// pinned invert the line in decimals, and burn about twice what its other
/// trades do. Measured (the most, in units): a constant product's buy
/// 44,475 and sale 33,350; a flat curve's buy 40,452 and sale 30,880; an
/// anti-snipe curve's sale 35,610; a line's buy 92,065 with its SOL pinned
/// and 47,864 with its tokens pinned, its sale 36,532 with its tokens
/// pinned and 80,633 with its SOL pinned. None counts the creation of the
/// trader's token account, which the program makes inside a buy where it
/// is missing and a leg has made first.
pub const PRODUCT_BUY_COMPUTE_UNITS: u32 = 47_000;
pub const PRODUCT_SELL_COMPUTE_UNITS: u32 = 35_500;
pub const FLAT_BUY_COMPUTE_UNITS: u32 = 43_000;
pub const FLAT_SELL_COMPUTE_UNITS: u32 = 33_000;
pub const ANTI_SNIPE_SELL_COMPUTE_UNITS: u32 = 37_500;
pub const LINE_BUY_COMPUTE_UNITS: u32 = 97_000;
pub const LINE_PINNED_BUY_COMPUTE_UNITS: u32 = 50_500;
pub const LINE_SELL_COMPUTE_UNITS: u32 = 38_500;
pub const LINE_PINNED_SELL_COMPUTE_UNITS: u32 = 85_000;

/// A curve, opened.
///
/// # What a curve keeps across its states
///
/// Nothing derived: opening derives no address, and a leg derives the two
/// token accounts it names each time. A curve opened again
/// ([`Pool::reopen`]) is the curve opened from what its account holds now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MoonitPool {
    key: Address,
    state: CurveAccount,
    curve: Curve,
    base: Side,
    quote: Side,
    /// The config's fee, as it is refused, where the caller's accounts
    /// stand.
    worked: Worked<Result<u16, Refusal>>,
}

impl MoonitPool {
    /// **The curve at `key`, from what `accounts` hold of it**: its account
    /// and its coin's mint. What [`dad_venue::Venue::open`] opens, as its
    /// own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<MoonitPool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = CurveAccount::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a curve"))?;
        MoonitPool::opened(key, state, accounts)
    }

    /// The curve of `state`, with its coin's mint as `accounts` hold it.
    pub(crate) fn opened(
        key: Address,
        state: CurveAccount,
        accounts: &dyn Accounts,
    ) -> Result<MoonitPool, Refusal> {
        let curve = Curve::of(&state)?;
        // Every coin of the program is a mint of the token program.
        let mint = accounts.account(&state.mint)?;
        if mint.owner != TOKEN_PROGRAM {
            return Err(Refusal::Unsupported(
                "a coin that is not a mint of the token program",
            ));
        }
        Ok(MoonitPool {
            key,
            state,
            curve,
            base: Side {
                mint: state.mint,
                token_program: TOKEN_PROGRAM,
                native: false,
            },
            // The curve is paid in the trader's own lamports.
            quote: Side {
                mint: WRAPPED_SOL_MINT,
                token_program: TOKEN_PROGRAM,
                native: true,
            },
            worked: Worked::NONE,
        })
    }

    /// The same curve at `state`, a state of its frames over its account:
    /// nothing is read again.
    pub(crate) fn at_state(&self, state: CurveAccount) -> Result<MoonitPool, Refusal> {
        Ok(MoonitPool {
            curve: Curve::of(&state)?,
            state,
            worked: Worked::NONE,
            ..self.clone()
        })
    }

    /// The curve's account, as it was opened.
    pub const fn state(&self) -> &CurveAccount {
        &self.state
    }

    /// The curve's numbers, as it was opened.
    pub const fn curve(&self) -> &Curve {
        &self.curve
    }

    /// `true` for a buy: SOL goes in.
    fn buys(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.quote.mint {
            Ok(true)
        } else if *input == self.base.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// The config, as the program reads it.
    fn config(accounts: &dyn Accounts) -> Result<Config, Refusal> {
        Config::decode(&accounts.owned(&CONFIG, &PROGRAM)?.data)
            .ok_or(Refusal::Degenerate("the program's config does not read"))
    }

    /// The config's fee, as it was worked out or as it reads.
    fn fee_bps(&self, accounts: &dyn Accounts) -> Result<u16, Refusal> {
        match self.worked.at(accounts) {
            Some(fee_bps) => fee_bps.clone(),
            None => Self::config(accounts).map(|config| config.fee_bps),
        }
    }

    /// What refuses a trade one way whatever its amount: a curve that is
    /// complete, a buy of a curve that takes buys only from the venue's
    /// backend, and a trade the program prices in decimals this module
    /// does not reproduce.
    fn priced_way(&self, buy: bool, mode: Mode) -> Result<(), Refusal> {
        if !self.curve.trades() {
            return Err(Refusal::Inactive(
                "the curve reached its market cap threshold: it is complete",
            ));
        }
        if buy && self.curve.kind == CurveType::FlatAntiSnipe {
            return Err(Refusal::Unsupported(
                "a buy of a curve that takes buys only signed by the venue's backend",
            ));
        }
        match (self.curve.shape, buy, mode) {
            (Shape::Line { .. }, true, Mode::ExactOut) => Err(Refusal::Unsupported(
                "a buy of a line with its tokens pinned: the program may charge a lamport less than the integral",
            )),
            (Shape::Line { .. }, false, Mode::ExactOut) => self.curve.sell_out(1, 0).map(|_| ()),
            _ => Ok(()),
        }
    }

    fn traded(&self, q: &Query<'_>) -> Result<Trade, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let buy = self.buys(&q.input)?;
        let fee_bps = self.fee_bps(q.accounts)?;
        self.priced_way(buy, q.mode)?;
        match (buy, q.mode) {
            (true, Mode::ExactIn) => self.curve.buy_in(q.amount, fee_bps),
            (true, Mode::ExactOut) => self.curve.buy_out(q.amount, fee_bps),
            (false, Mode::ExactIn) => self.curve.sell_in(q.amount, fee_bps),
            (false, Mode::ExactOut) => self.curve.sell_out(q.amount, fee_bps),
        }
    }

    /// What a trade that way, so pinned, is declared at.
    pub fn compute_units(&self, buy: bool, mode: Mode) -> u32 {
        match (self.curve.shape, buy, mode) {
            (Shape::Product { .. }, true, _) => PRODUCT_BUY_COMPUTE_UNITS,
            (Shape::Product { .. }, false, _) => PRODUCT_SELL_COMPUTE_UNITS,
            (Shape::Flat { .. }, true, _) => FLAT_BUY_COMPUTE_UNITS,
            (Shape::Flat { .. }, false, _) if self.curve.kind == CurveType::FlatAntiSnipe => {
                ANTI_SNIPE_SELL_COMPUTE_UNITS
            }
            (Shape::Flat { .. }, false, _) => FLAT_SELL_COMPUTE_UNITS,
            (Shape::Line { .. }, true, Mode::ExactIn) => LINE_BUY_COMPUTE_UNITS,
            (Shape::Line { .. }, true, Mode::ExactOut) => LINE_PINNED_BUY_COMPUTE_UNITS,
            (Shape::Line { .. }, false, Mode::ExactIn) => LINE_SELL_COMPUTE_UNITS,
            (Shape::Line { .. }, false, Mode::ExactOut) => LINE_PINNED_SELL_COMPUTE_UNITS,
        }
    }

    /// The rate an atom of `input` trades at before a trade moves the
    /// curve, the fee taken: `(numerator, denominator)`, output over input.
    fn rate(&self, buy: bool, fee_bps: u16) -> Option<(U256, U256)> {
        let keep = BPS - u128::from(fee_bps);
        let c = &self.curve;
        match (c.shape, buy) {
            // Tokens a lamport: `k / C²`; lamports a token: `k / T²`.
            (Shape::Product { k, collateral, .. }, true) => Some((
                U256::mul(keep, k),
                U256::mul(collateral, collateral).scale(BPS)?,
            )),
            (Shape::Product { k, token, .. }, false) => {
                Some((U256::mul(keep, k), U256::mul(token, token).scale(BPS)?))
            }
            // Lamports an atom: `(coef_b · m² + K · p) / (m² · 10^d)`.
            (Shape::Line { m2, k }, false) => {
                let price = U256::mul(c.coef_b, m2).checked_add(&U256::mul(k, c.position))?;
                Some((price.scale(keep)?, U256::mul(m2, c.unit).scale(BPS)?))
            }
            (Shape::Line { .. }, true) => {
                let (price, _) = c.line_terms()?;
                Some((
                    U256::mul(keep, 10u128.pow(price.scale())),
                    U256::mul(u128::try_from(price.mantissa()).ok()?, BPS),
                ))
            }
            (Shape::Flat { price }, true) => {
                Some((U256::mul(keep, DECIMAL_SCALE), U256::mul(price, BPS)))
            }
            (Shape::Flat { price }, false) => {
                Some((U256::mul(keep, price), U256::mul(DECIMAL_SCALE, BPS)))
            }
        }
    }

    fn built(&self, req: &LegReq, accounts: &dyn Accounts) -> Result<Leg, Decline> {
        let buy = if req.input == self.quote.mint && req.output == self.base.mint {
            true
        } else if req.input == self.base.mint && req.output == self.quote.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the curve's"));
        };
        // What the program cannot do, from the descriptor, before anything
        // is read.
        let pair = self.pair();
        if req.pays_another_wallet() && !INFO.pays_another_wallet(&pair, &req.input) {
            return Err(Decline::Recipient(
                "the program pays only the wallet that signs",
            ));
        }
        if req.mode == Mode::ExactOut && !INFO.pins(&pair, &req.input) {
            return Err(Decline::ExactOutShape(
                "no instruction pins this side's output",
            ));
        }
        let config = Self::config(accounts)?;
        if !self.curve.trades() {
            return Err(Decline::Layout(
                "the curve reached its market cap threshold: it is complete",
            ));
        }
        if buy && self.curve.kind == CurveType::FlatAntiSnipe {
            return Err(Decline::Layout(
                "the curve takes buys only signed by the venue's backend",
            ));
        }
        let no_address = Decline::Layout("an address of the trade cannot be derived");
        let sender_token_account =
            pda::ata(&req.trader, &TOKEN_PROGRAM, &self.base.mint).ok_or(no_address.clone())?;
        let curve_token_account =
            program::curve_token_account(&self.key, &self.base.mint).ok_or(no_address)?;
        let amounts = match (buy, req.mode) {
            (true, Mode::ExactIn) => Amounts::BuyExactIn {
                lamports: req.amount_in,
                min_tokens: req.min_out(),
            },
            (true, Mode::ExactOut) => Amounts::BuyExactOut {
                tokens: req.amount_out,
                max_lamports: req.max_in(),
            },
            (false, Mode::ExactIn) => Amounts::SellExactIn {
                tokens: req.amount_in,
                min_lamports: req.min_out(),
            },
            (false, Mode::ExactOut) => Amounts::SellExactOut {
                lamports: req.amount_out,
                max_tokens: req.max_in(),
            },
        };
        let swap = trade::trade(
            &trade::Accounts {
                sender: req.trader,
                sender_token_account,
                curve: self.key,
                curve_token_account,
                dex_fee: config.dex_fee,
                helio_fee: config.helio_fee,
                mint: self.base.mint,
            },
            amounts,
        );
        Ok(Leg {
            swap,
            amount_in_at: amounts.input_at(),
            amount_in_mask: None,
            // SOL is the trader's own lamports, either way.
            source: if buy {
                req.trader
            } else {
                sender_token_account
            },
            destination: if buy {
                sender_token_account
            } else {
                req.trader
            },
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: vec![TokenAccount {
                address: sender_token_account,
                owner: req.trader,
                mint: self.base.mint,
                token_program: TOKEN_PROGRAM,
            }],
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: self.compute_units(buy, req.mode),
        })
    }
}

/// `⌈n · a / d⌉` or `⌊…⌋`, the most a u64 holds past one; `None` for a
/// divisor of nothing.
fn at_rate(amount: u64, n: &U256, d: &U256, up: bool) -> Option<u64> {
    let Some(product) = n.scale(u128::from(amount)) else {
        return Some(u64::MAX);
    };
    let (q, r) = product.div_rem(d)?;
    let q = q
        .try_u128()
        .and_then(|q| u64::try_from(q).ok())
        .unwrap_or(u64::MAX);
    Some(if up && !r.is_zero() {
        q.saturating_add(1)
    } else {
        q
    })
}

impl Pool for MoonitPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    /// The coin is the base and SOL the quote.
    fn pair(&self) -> Pair {
        Pair {
            base: self.base,
            quote: self.quote,
        }
    }

    /// Either way, but on a line: its pinned sale the program works back in
    /// decimals this module does not reproduce, and its pinned buy can
    /// differ by one lamport from the integral.
    fn quotes_exact_out(&self, input: &Address) -> bool {
        !matches!(self.curve.shape, Shape::Line { .. })
            && INFO.quotes_exact_out(&self.pair(), input)
    }

    /// The program's config: the fee, and the wallets it is paid to.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        vec![CONFIG]
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let trade = self.traded(q)?;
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

    /// **The small-trade bound**: the crate's two exceptions, at the
    /// config's fee `f` and on the curve held.
    ///
    /// - a buy: what the fee's floor leaves of a lamport, `(v · f) mod
    ///   10⁴` ten-thousandths of one for `v` lamports, at the curve's
    ///   price before its fee, rounded up: under what one lamport buys;
    /// - a sale: a lamport on a constant product, whose reserves are
    ///   rounded too, and nothing on a flat curve or a line;
    /// - a trade that pins its output, where the curve quotes one: `f²`
    ///   of the answer, rounded up (its fee is on top, at `1 + f`); and on
    ///   a buy what an atom of the output costs at the rate, and an atom;
    ///   on a sale, whose fee is taken on the lamports it pins and rounded
    ///   down, what that floor leaves of a lamport, `(L · f) mod 10⁴`
    ///   ten-thousandths of one for `L` pinned, at the curve's price
    ///   before its fee, rounded up.
    ///
    /// Nothing where there is no answer. The config is read once, with
    /// the answer.
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        let Ok((answer, (n, d, fee_bps))) = self.spot(q) else {
            return 0;
        };
        let buy = q.input == self.quote.mint;
        match q.mode {
            Mode::ExactIn if buy => {
                // What the fee's floor leaves of a lamport, in parts of
                // ten thousand, at the curve's price before its fee.
                let kept = u128::from(q.amount) * u128::from(fee_bps) % BPS;
                let worth = |(n, d): (U256, U256)| at_rate(kept as u64, &n, &d.scale(BPS)?, true);
                let fee = self.rate(true, 0).and_then(worth).unwrap_or(0);
                let rounding = if matches!(self.curve.shape, Shape::Line { .. }) {
                    self.curve.line_buy_rounding(q.amount).unwrap_or(u64::MAX)
                } else {
                    0
                };
                fee.saturating_add(rounding)
            }
            Mode::ExactIn => u64::from(matches!(self.curve.shape, Shape::Product { .. })),
            Mode::ExactOut if !self.quotes_exact_out(&q.input) => 0,
            Mode::ExactOut => {
                let fee = u128::from(fee_bps);
                let share = (u128::from(answer) * fee * fee).div_ceil(BPS * BPS);
                let atom = if buy {
                    // What an atom of the output costs, at the same rate,
                    // and an atom.
                    at_rate(1, &d, &n, false).map_or(0, |cost| cost.saturating_add(1))
                } else {
                    // A sale's fee is taken on the lamports it pins: what
                    // its floor leaves of a lamport, in parts of ten
                    // thousand, at the curve's price before its fee.
                    let kept = u128::from(q.amount) * u128::from(fee_bps) % BPS;
                    let cost =
                        |(n, d): (U256, U256)| at_rate(kept as u64, &d, &n.scale(BPS)?, true);
                    self.rate(false, 0).and_then(cost).unwrap_or(0)
                };
                u64::try_from(share + u128::from(atom)).unwrap_or(u64::MAX)
            }
        }
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        self.built(req, accounts)
    }

    /// The curve as its account is now ([`MoonitPool::at`]).
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(MoonitPool::at(self.key, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>))
    }

    /// The config's fee, which is all a quote reads.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| {
            Self::config(accounts).map(|config| config.fee_bps)
        });
    }
}

impl MoonitPool {
    /// The spot answer of a query ([`Pool::at_spot`]), and the rate and
    /// the config's fee it was worked at.
    fn spot(&self, q: &Query<'_>) -> Result<(u64, (U256, U256, u16)), Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let buy = self.buys(&q.input)?;
        let fee_bps = self.fee_bps(q.accounts)?;
        self.priced_way(buy, Mode::ExactIn)?;
        // Nothing to trade that way at any amount: a curve with nothing
        // sold, or one an atom from the limit a buy must leave it under.
        let full = self.curve.position.saturating_add(1) >= self.curve.limit()
            || self.curve.curve_amount == 0;
        if (buy && full) || (!buy && self.curve.position == 0) {
            return Err(Refusal::NoDepth);
        }
        let (n, d) = self.rate(buy, fee_bps).ok_or(Refusal::NoDepth)?;
        if n.is_zero() {
            return Err(Refusal::NoDepth);
        }
        let answer = match q.mode {
            Mode::ExactIn => at_rate(q.amount, &n, &d, true),
            Mode::ExactOut => at_rate(q.amount, &d, &n, false),
        }
        .ok_or(Refusal::NoDepth)?;
        Ok((answer, (n, d, fee_bps)))
    }
}
