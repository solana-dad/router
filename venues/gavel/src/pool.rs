//! **A pool, opened**: what its account said when it was written. A quote
//! reads nothing else: the reserves, the snapshot, the fee and the
//! recipients' shares are all in the pool's account, and the clock says
//! which window a swap is in. A leg derives the trader's two token
//! accounts and names the vaults the account names.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::pda;
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk,
};

use crate::accounts::PoolState;
use crate::price::{self, Amm, Stop, Swap, BPS};
use crate::program::PROGRAM;
use crate::trade;
use crate::INFO;

/// **What a swap is declared at**: the most a swap burnt in the
/// conformance bench, on every recorded case, both sides, both modes and
/// through the order of a window, 18,470 units, and a margin
/// (`conformance/tests/compute.rs` holds it).
pub const SWAP_COMPUTE_UNITS: u32 = 20_000;

const EMPTY: Refusal = Refusal::Inactive("the pool has no LP shares: the program swaps nothing");
const NO_SHARES: Refusal = Refusal::Inactive(
    "the pool's protocol fee recipients hold no shares a u64 sums: the program fails every swap",
);
const WHOLE_FEE: Refusal = Refusal::Degenerate("the pool's fee is the whole swap or more");
const SPLIT: Refusal = Refusal::Unsupported("the protocol's part of the fee is over 100 percent");
const NO_RESERVE: Refusal = Refusal::Degenerate("a reserve of the pool is nothing");
const NO_DIVISOR: Refusal =
    Refusal::Degenerate("the snapshot has no reserve on the side its order is sized on");

/// A pool, opened.
///
/// # What a pool keeps across its states
///
/// Nothing derived: the vaults are the addresses its account names, and
/// a leg derives the trader's two token accounts. A pool opened again
/// ([`Pool::reopen`]) is the pool opened from what its account holds now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GavelPool {
    key: Address,
    state: PoolState,
    amm: Amm,
    base: Side,
    quote: Side,
}

impl GavelPool {
    /// **The pool at `key`, from what `accounts` hold of it**: its own
    /// account. What [`dad_venue::Venue::open`] opens, as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<GavelPool, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        if state.base.mint == state.quote.mint {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        // The program made both vaults under the token program, of mints
        // of the token program: it takes no other.
        let side = |mint: Address| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            native: false,
        };
        Ok(GavelPool {
            key,
            amm: Amm {
                fee_bps: state.fee_bps,
                protocol_pct: state.protocol_pct,
                total_lp_shares: state.total_lp_shares,
                slot_snapshot: state.slot_snapshot,
                base_snapshot: state.base_snapshot,
                quote_snapshot: state.quote_snapshot,
                base: state.base_reserves,
                quote: state.quote_reserves,
                lp_fees: state.lp_fees,
                protocol_fees: state.protocol_fees,
                fee_shares: state.fee_shares,
            },
            base: side(state.base.mint),
            quote: side(state.quote.mint),
            state,
        })
    }

    /// The pool's account, as it was opened.
    pub const fn state(&self) -> &PoolState {
        &self.state
    }

    /// The pool's numbers, as it was opened: what [`price`] prices on.
    pub const fn amm(&self) -> &Amm {
        &self.amm
    }

    /// `true` for a buy: the quote goes in.
    fn buys(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.quote.mint {
            Ok(true)
        } else if *input == self.base.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// **What refuses every swap of the pool, whatever its amount and
    /// way**, in the contract's order: a pool with no LP shares or no
    /// recipient's share, then a fee or a split the program cannot take,
    /// then a reserve of nothing.
    fn swaps(&self) -> Result<(), Refusal> {
        if self.amm.total_lp_shares == 0 {
            return Err(EMPTY);
        }
        if !self.amm.shares_hold() {
            return Err(NO_SHARES);
        }
        if !self.amm.fee_is_part() {
            return Err(WHOLE_FEE);
        }
        if !self.amm.split_holds() {
            return Err(SPLIT);
        }
        if self.amm.base == 0 || self.amm.quote == 0 {
            return Err(NO_RESERVE);
        }
        Ok(())
    }

    /// The pool as a swap at the query's clock sees it, and which way the
    /// query goes.
    fn priced(&self, q: &Query<'_>) -> Result<(bool, Amm), Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let buy = self.buys(&q.input)?;
        self.swaps()?;
        Ok((buy, self.amm.at_slot(q.clock.slot)))
    }

    /// The spot rate of the query's way at its clock, with the order that
    /// way, or why there is none.
    fn spot(&self, q: &Query<'_>) -> Result<(bool, Amm, (u128, u128)), Refusal> {
        let (buy, amm) = self.priced(q)?;
        let rate = amm.rate(buy).map_err(stopped)?;
        Ok((buy, amm, rate))
    }
}

/// The refusal for where the program stops a swap.
fn stopped(stop: Stop) -> Refusal {
    match stop {
        Stop::Uninitialized => EMPTY,
        Stop::TooLarge => Refusal::NoDepth,
        Stop::NoDivisor => NO_DIVISOR,
    }
}

impl Pool for GavelPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        Pair {
            base: self.base,
            quote: self.quote,
        }
    }

    /// Nothing: the pool's account holds all a quote reads.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        Vec::new()
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let (buy, _) = self.priced(q)?;
        // The pool as it is, at the clock: `price` takes the window itself.
        let slot = q.clock.slot;
        let amm = &self.amm;
        let swap: Swap = match (buy, q.mode) {
            (true, Mode::ExactIn) => amm.buy_exact_in(slot, q.amount),
            (true, Mode::ExactOut) => amm.buy_exact_out(slot, q.amount),
            (false, Mode::ExactIn) => amm.sell_exact_in(slot, q.amount),
            (false, Mode::ExactOut) => amm.sell_exact_out(slot, q.amount),
        }
        .map_err(stopped)?;
        let amount = match (buy, q.mode) {
            (true, Mode::ExactIn) | (false, Mode::ExactOut) => swap.base,
            (true, Mode::ExactOut) | (false, Mode::ExactIn) => swap.quote,
        };
        if amount == 0 {
            return Err(Refusal::NoDepth);
        }
        Ok(Quoted {
            amount,
            fee_amount: swap.fee,
            fee_mint: self.quote.mint,
            walk_steps: None,
        })
    }

    /// The better of the order's price and the curve's after it, the fee
    /// taken ([`Amm::rate`]): no atom of a swap is paid more, and a swap
    /// in the window of a swap the other way pays the order's.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let (_, amm, rate) = self.spot(q)?;
        price::at_spot(q.amount, rate, amm.fee_bps, q.mode == Mode::ExactIn).ok_or(Refusal::NoDepth)
    }

    /// **The small-trade bound**: what the program's rounding of the fee
    /// down leaves the trader, at the spot rate before the fee.
    ///
    /// - a buy of `q`: the fee `⌊q · f / 10⁴⌋` leaves `(q · f) mod 10⁴`
    ///   ten-thousandths of an atom of the quote, worth
    ///   `⌊that · rate⌋` of the base;
    /// - a sale of `b`: the fee is taken apart on the order's part and the
    ///   curve's, each rounded down, so a sale past the order (and only
    ///   one, at a fee) can be paid one atom over;
    /// - a pinned buy: nothing (its input is rounded down from the post-fee
    ///   amount the answer divides the same way);
    /// - a pinned sale of `x`: its pre-fee amount `⌊x · 10⁴ / (10⁴ − f)⌋`
    ///   leaves `(x · 10⁴) mod (10⁴ − f)` parts of an atom of the quote,
    ///   whose cost in the base at the rate before the fee is the bound,
    ///   rounded down.
    ///
    /// Nothing where there is no answer.
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        let Ok((buy, amm, (n, d))) = self.spot(q) else {
            return 0;
        };
        let fee = u128::from(amm.fee_bps);
        if fee == 0 {
            return 0;
        }
        let amount = u128::from(q.amount);
        match (buy, q.mode) {
            (true, Mode::ExactIn) => {
                let kept = amount * fee % BPS;
                dad_num::rate::at_ratio(kept, n, d, BPS, false).unwrap_or(0)
            }
            (false, Mode::ExactIn) => match amm.order(false) {
                Ok(bid) => u64::from(bid.base > 0 && amount > bid.base),
                Err(_) => 0,
            },
            (true, Mode::ExactOut) => 0,
            (false, Mode::ExactOut) => {
                let whole = BPS - fee;
                let kept = amount * BPS % whole;
                dad_num::rate::at_ratio(kept, d, n, whole, false).unwrap_or(0)
            }
        }
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let buy = if req.input == self.quote.mint && req.output == self.base.mint {
            true
        } else if req.input == self.base.mint && req.output == self.quote.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        let pair = self.pair();
        if req.pays_another_wallet() && !INFO.pays_another_wallet(&pair, &req.input) {
            return Err(Decline::Recipient(
                "the program pays only the token accounts of the wallet that signs",
            ));
        }
        self.swaps().map_err(|refusal| match refusal {
            Refusal::Inactive(why) | Refusal::Degenerate(why) | Refusal::Unsupported(why) => {
                Decline::Layout(why)
            }
            _ => Decline::Layout("the pool does not swap"),
        })?;
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let base_account =
            pda::ata(&req.trader, &TOKEN_PROGRAM, &self.base.mint).ok_or(no_address.clone())?;
        let quote_account =
            pda::ata(&req.trader, &TOKEN_PROGRAM, &self.quote.mint).ok_or(no_address)?;
        let side = if buy {
            trade::Side::Buy
        } else {
            trade::Side::Sell
        };
        let exact_in = req.mode == Mode::ExactIn;
        let (amount, limit) = if exact_in {
            (req.amount_in, req.min_out())
        } else {
            (req.amount_out, req.max_in())
        };
        let swap = trade::swap(
            &trade::Accounts {
                pool: self.key,
                trader: req.trader,
                base_account,
                quote_account,
                base_vault: self.state.base.vault,
                quote_vault: self.state.quote.vault,
            },
            side,
            exact_in,
            amount,
            limit,
        );
        let (source, destination) = if buy {
            (quote_account, base_account)
        } else {
            (base_account, quote_account)
        };
        let needs = |address: Address, side: &Side| TokenAccount {
            address,
            owner: req.trader,
            mint: side.mint,
            token_program: TOKEN_PROGRAM,
        };
        let (gives, receives) = if buy {
            (&self.quote, &self.base)
        } else {
            (&self.base, &self.quote)
        };
        Ok(Leg {
            swap,
            amount_in_at: exact_in.then_some(trade::AMOUNT_AT),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: vec![needs(source, gives), needs(destination, receives)],
            // A swap creates nothing and extends nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: SWAP_COMPUTE_UNITS,
        })
    }

    /// The pool as its account is now ([`GavelPool::at`]).
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(GavelPool::at(self.key, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>))
    }
}
