//! **A curve, opened**: what its account said when it was written, and where
//! its two vaults are, whose balances a quote is priced on.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::{account, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Kept, Leg, LegReq, Mode, Moved, Pair, Pool, Query,
    Quoted, Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{state, CurveState};
use crate::price::{at_rate, gross_of, Curve, Trade};
use crate::program::{self, PROGRAM, VIRTUAL_MINT};
use crate::trade;
use crate::INFO;

/// **What a trade is declared at**, before [`BUMP_UNITS`]: what its
/// instruction burnt at most on the program, over the amounts and the
/// reserves a curve can stand at, and a hundredth more. Measured (the most,
/// in units): a buy 27,239, one that graduates its curve 39,574, a sale
/// 26,119, and up to 19 more where the trader's own accounts are at their
/// costliest: its fee is taken back out of the account it was paid into.
pub const BUY_COMPUTE_UNITS: u32 = 27_500;
pub const GRADUATING_BUY_COMPUTE_UNITS: u32 = 40_000;
pub const SELL_COMPUTE_UNITS: u32 = 26_400;

/// What the program burns for each bump under 255 that it tries before the
/// one of a curve's vault: it derives both in every trade.
pub const BUMP_UNITS: u32 = 1_500;

const STOPPED: Refusal =
    Refusal::Inactive("the curve has not launched, or has graduated: it does not trade");

/// A curve, opened.
#[derive(Debug, Clone)]
pub struct VirtualsPool {
    key: Address,
    state: CurveState,
    base: Side,
    quote: Side,
    coin_vault: Address,
    quote_vault: Address,
    /// What the program burns to find its two vaults ([`BUMP_UNITS`]).
    search_units: u32,
    /// The curve on its vaults' balances, where it was worked out.
    worked: Worked<Result<Curve, Refusal>>,
}

impl VirtualsPool {
    /// **The curve at `key`, from what `accounts` hold of it**: its account
    /// alone; its vaults are read by a quote. What
    /// [`dad_venue::Venue::open`] opens, as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<VirtualsPool, Refusal> {
        VirtualsPool::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        kept: Option<&VirtualsPool>,
    ) -> Result<VirtualsPool, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = CurveState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a curve"))?;
        if let Some(kept) = kept.filter(|kept| kept.state.mint == state.mint) {
            return Ok(VirtualsPool {
                state,
                worked: Worked::NONE,
                ..kept.clone()
            });
        }
        if program::curve(&state.mint) != Some(key) {
            return Err(Refusal::Degenerate("the curve is not its coin's"));
        }
        let vault = |mint: &Address| {
            program::vault(&key, mint).ok_or(Refusal::Degenerate("the curve has no vault"))
        };
        let ((coin_vault, coin_bump), (quote_vault, quote_bump)) =
            (vault(&state.mint)?, vault(&VIRTUAL_MINT)?);
        let tried = u32::from(u8::MAX - coin_bump) + u32::from(u8::MAX - quote_bump);
        // The program takes the legacy token program alone, for both.
        let side = |mint: Address| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            native: false,
        };
        Ok(VirtualsPool {
            key,
            base: side(state.mint),
            quote: side(VIRTUAL_MINT),
            coin_vault,
            quote_vault,
            search_units: tried * BUMP_UNITS,
            state,
            worked: Worked::NONE,
        })
    }

    /// The curve's account, as it was opened.
    pub const fn state(&self) -> &CurveState {
        &self.state
    }

    /// The curve's vaults: its coins', then its VIRTUAL's.
    pub const fn vaults(&self) -> [Address; 2] {
        [self.coin_vault, self.quote_vault]
    }

    /// **The curve on what its vaults hold.**
    pub fn curve(&self, accounts: &dyn Accounts) -> Result<Curve, Refusal> {
        match self.worked.at(accounts) {
            Some(curve) => curve.clone(),
            None => self.read(accounts),
        }
    }

    fn read(&self, accounts: &dyn Accounts) -> Result<Curve, Refusal> {
        let coins = account::balance(accounts, &self.coin_vault)?;
        let held = account::balance(accounts, &self.quote_vault)?;
        Ok(Curve::new(self.state.virtual_quote, held, coins))
    }

    /// What refuses every trade whatever its amount, in the contract's
    /// order: zero, the mint, a curve that does not trade. `true` for a buy:
    /// VIRTUAL goes in.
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
            return Err(STOPPED);
        }
        Ok(buy)
    }

    /// The curve a query's way has something to trade on: refused with no
    /// coin to leave behind a buy, or no VIRTUAL to pay a sale, whatever the
    /// amount.
    fn to_trade(&self, q: &Query<'_>) -> Result<(bool, Curve), Refusal> {
        let buy = self.way(q)?;
        let curve = self.curve(q.accounts)?;
        if (buy && curve.y < 2) || (!buy && curve.held == 0) {
            return Err(Refusal::NoDepth);
        }
        Ok((buy, curve))
    }

    /// **The trade a query asks for**, as the program prices it: the coins
    /// it moves, and the VIRTUAL. A buy of a given input is the most coins
    /// it pays for, and its trade says what it spends of it.
    pub fn traded(&self, q: &Query<'_>) -> Result<(u64, Trade), Refusal> {
        let buy = self.way(q)?;
        if !buy && q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported(PINS_NO_SALE));
        }
        let curve = self.curve(q.accounts)?;
        let of = |trade: Option<Trade>| trade.map(|trade| (q.amount, trade));
        match (buy, q.mode) {
            (true, Mode::ExactIn) => curve.buy_within(q.amount),
            (true, Mode::ExactOut) => of(curve.buy(q.amount)),
            (false, _) => of(curve.sell(q.amount)),
        }
        .ok_or(Refusal::NoDepth)
    }

    /// The most a buy of `coins` burns, by whether it may graduate the
    /// curve: a hundredth of the threshold is left for the trades that land
    /// before it.
    fn buy_units(&self, coins: u64, accounts: &dyn Accounts) -> u32 {
        let near = self
            .state
            .graduates_at
            .saturating_add(self.state.graduates_at / 100);
        match self.curve(accounts) {
            Ok(curve) if curve.y.saturating_sub(coins) > near => BUY_COMPUTE_UNITS,
            _ => GRADUATING_BUY_COMPUTE_UNITS,
        }
    }
}

const PINS_NO_SALE: &str = "the program pins no output of a sale";

impl Pool for VirtualsPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// A curve graduates with an eighth of its coins left: the VIRTUAL it is
    /// priced on is then eight times what it was made with, which was none
    /// of its own.
    fn moved(&self) -> Moved {
        match self.state.state {
            state::GRADUATED => Moved::Waits,
            state::MIGRATED => Moved::Landed {
                raised: self.state.virtual_quote.saturating_mul(7),
            },
            _ => Moved::Unsaid,
        }
    }

    fn key(&self) -> Address {
        self.key
    }

    /// The coin is the base and VIRTUAL the quote.
    fn pair(&self) -> Pair {
        Pair {
            base: self.base,
            quote: self.quote,
        }
    }

    /// The curve's two vaults, both ways: a trade moves both.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        self.vaults().to_vec()
    }

    /// A buy of a given input spends it, or less by what buys no other coin.
    fn keeps_input(&self, q: &Query<'_>) -> Kept {
        if q.input == self.quote.mint {
            Kept::Lots
        } else {
            Kept::Nothing
        }
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let (coins, trade) = self.traded(q)?;
        let bought = q.input == self.quote.mint && q.mode == Mode::ExactIn;
        Ok(Quoted {
            amount: if bought { coins } else { trade.amount },
            fee_amount: trade.fee,
            fee_mint: VIRTUAL_MINT,
            walk_steps: None,
        })
    }

    /// Answered on both sides in both modes, a sale's output included, which
    /// no instruction pins.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let (buy, curve) = self.to_trade(q)?;
        let (n, d) = curve.rate(buy);
        match q.mode {
            Mode::ExactIn => at_rate(q.amount, &n, &d, true),
            Mode::ExactOut => at_rate(q.amount, &d, &n, false),
        }
        .ok_or(Refusal::NoDepth)
    }

    /// **An atom of VIRTUAL, where the program pins the amount**: a sale is
    /// rounded up by less than one and its fee down by less than one, and so
    /// is a buy's cost and its fee; the answer is rounded the trader's way
    /// already. A buy of a given input is paid those two atoms in coins,
    /// until its own impact is more ([`Curve::buy_bound`]). Nothing for a
    /// sale's output, which the program does not pin.
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        let Ok((buy, curve)) = self.to_trade(q) else {
            return 0;
        };
        match (buy, q.mode) {
            (true, Mode::ExactIn) => curve.buy_bound(q.amount),
            (true, Mode::ExactOut) | (false, Mode::ExactIn) => 1,
            (false, Mode::ExactOut) => 0,
        }
    }

    /// **A buy of a given input is the program's one buy**: the quote's
    /// coins, for the input at most. A route writes what the step before
    /// delivered as that most. The program sells those coins or refuses:
    /// the request's slippage has no part in it.
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let buy = if req.input == self.quote.mint && req.output == self.base.mint {
            true
        } else if req.input == self.base.mint && req.output == self.quote.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the curve's"));
        };
        // What the program cannot do, before anything is read.
        if req.pays_another_wallet() {
            return Err(Decline::Recipient(
                "the program pays only the wallet that signs",
            ));
        }
        if !buy && req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape(PINS_NO_SALE));
        }
        if !self.state.trades() {
            return Err(Decline::Layout(
                "the curve has not launched, or has graduated: it does not trade",
            ));
        }
        let own = |mint: &Address| {
            pda::ata(&req.trader, &TOKEN_PROGRAM, mint)
                .ok_or(Decline::Layout("an address of the trade cannot be derived"))
        };
        let (own_quote, own_coins) = (own(&VIRTUAL_MINT)?, own(&self.base.mint)?);
        let named = trade::Accounts {
            trader: req.trader,
            curve: self.key,
            mint: self.base.mint,
            own_quote,
            own_coins,
            coin_vault: self.coin_vault,
            quote_vault: self.quote_vault,
        };
        let (swap, amount_in_at, source, destination, units) = if buy {
            let (most, most_at) = match req.mode {
                Mode::ExactIn => (req.amount_in, Some(trade::LIMIT_AT)),
                Mode::ExactOut => (req.max_in(), None),
            };
            (
                trade::buy(&named, req.amount_out, most),
                most_at,
                own_quote,
                own_coins,
                self.buy_units(req.amount_out, accounts),
            )
        } else {
            (
                trade::sell(&named, req.amount_in, gross_of(req.min_out())),
                Some(trade::AMOUNT_IN_AT),
                own_coins,
                own_quote,
                SELL_COMPUTE_UNITS,
            )
        };
        let needs = |address: Address, mint: Address| TokenAccount {
            address,
            owner: req.trader,
            mint,
            token_program: TOKEN_PROGRAM,
        };
        Ok(Leg {
            swap,
            amount_in_at,
            amount_in_mask: None,
            source,
            destination,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: vec![needs(source, req.input), needs(destination, req.output)],
            // The trade creates nothing: the assembler creates both token
            // accounts before it.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: units + self.search_units,
        })
    }

    /// The curve as its account is now: its addresses are its coin's while
    /// it names the same coin.
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            VirtualsPool::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.read(accounts));
    }
}
