//! An opened market. A quote reads the side of the book it takes from and
//! the event heap, and walks the resting orders at its clock.

use std::num::NonZeroU64;
use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::pda;
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Kept, Leg, LegReq, Mode, Pair, Pool, Query, Quoted,
    Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{self, Market, Orders, MAX_EVENTS};
use crate::price::{self, Stop, Take, Terms};
use crate::program::PROGRAM;
use crate::trade::{self, Order};
use crate::INFO;

/// What a take of one event is declared at, and each event after it. On
/// the recorded markets one burns at most 31,319 units, and each more at
/// most 3,601 (`conformance/tests/openbook_v2.rs` prints them).
const COMPUTE_ONE: u32 = 40_000;
const COMPUTE_PER_EVENT: u32 = 4_000;
/// The lamports the program takes from the payer of a take that adds
/// events to the heap: every take that fills.
const EVENT_LAMPORTS: u64 = 500;

const NO_MARKET: Refusal = Refusal::Degenerate("the account is not a market");
const NO_TERMS: Refusal = Refusal::Degenerate("the market's lots or fees are not a market's");
const UNREADABLE: Refusal = Refusal::Degenerate("the side of the book does not read");
const NO_HEAP: Refusal = Refusal::Degenerate("the event heap does not read");
const ORACLE: Refusal = Refusal::Unsupported("a market with an oracle is not priced");
const ADMIN: Refusal = Refusal::Unsupported("the market's admin signs every order");
const EXPIRED: Refusal = Refusal::Inactive("the market has expired");
const PINS_NONE: &str = "a take names its output in whole lots";

/// The accounts a take reads beside the market: the bids, the asks, the
/// events waiting. Each by itself: a side that does not read stops the
/// takes of that side alone.
struct Book {
    bids: Result<Arc<[u8]>, Refusal>,
    asks: Result<Arc<[u8]>, Refusal>,
    events: Result<u16, Refusal>,
}

/// An opened market.
pub struct OpenBookPool {
    key: Address,
    market: Market,
    terms: Terms,
    worked: Worked<Book>,
}

impl OpenBookPool {
    /// The market at `key`, from its own account.
    pub fn open(key: Address, accounts: &dyn Accounts) -> Result<OpenBookPool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let market = Market::decode(&account.data).ok_or(NO_MARKET)?;
        let terms = Terms::of(
            market.base_lot,
            market.quote_lot,
            market.maker_fee,
            market.taker_fee,
        )
        .ok_or(NO_TERMS)?;
        Ok(OpenBookPool {
            key,
            market,
            terms,
            worked: Worked::NONE,
        })
    }

    /// `true` where the base goes in.
    fn sells(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.market.base_mint {
            Ok(true)
        } else if *input == self.market.quote_mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// What refuses every take of the market, whatever its amount.
    fn trades(&self, clock: &Clock) -> Result<(), Refusal> {
        if self.market.expired(clock.unix_timestamp) {
            Err(EXPIRED)
        } else if self.market.open_orders_admin.is_some() {
            Err(ADMIN)
        } else if self.market.oracle_a.is_some() {
            Err(ORACLE)
        } else {
            Ok(())
        }
    }

    /// The side a take fills from, and the events waiting.
    fn side(&self, accounts: &dyn Accounts, selling: bool) -> Result<(Arc<[u8]>, u16), Refusal> {
        if let Some(book) = self.worked.at(accounts) {
            let side = if selling { &book.bids } else { &book.asks };
            return Ok((side.clone()?, book.events.clone()?));
        }
        let side = if selling {
            &self.market.bids
        } else {
            &self.market.asks
        };
        Ok((accounts.owned(side, &PROGRAM)?.data, self.events(accounts)?))
    }

    fn events(&self, accounts: &dyn Accounts) -> Result<u16, Refusal> {
        let heap = accounts.owned(&self.market.event_heap, &PROGRAM)?;
        accounts::events(&heap.data).ok_or(NO_HEAP)
    }

    fn book(&self, accounts: &dyn Accounts) -> Book {
        let side = |key| accounts.owned(key, &PROGRAM).map(|account| account.data);
        Book {
            bids: side(&self.market.bids),
            asks: side(&self.market.asks),
            events: self.events(accounts),
        }
    }

    /// **What a take of `atoms` fills at `clock`**, all of it or a
    /// refusal.
    fn take(
        &self,
        accounts: &dyn Accounts,
        clock: &Clock,
        selling: bool,
        atoms: u64,
    ) -> Result<Take, Refusal> {
        let (side, waiting) = self.side(accounts, selling)?;
        let orders = Orders::of(&side, selling, clock.unix_timestamp).map_err(|_| UNREADABLE)?;
        let take = if selling {
            let lots = self.terms.base_lots(atoms).ok_or(Refusal::NoDepth)?;
            price::sell(&self.terms, orders, lots)
        } else {
            let lots = self.terms.quote_lots(atoms).ok_or(Refusal::NoDepth)?;
            price::buy(&self.terms, orders, lots)
        }
        .map_err(|stop| match stop {
            Stop::Unreadable => UNREADABLE,
            Stop::Depth => Refusal::NoDepth,
        })?;
        if u32::from(waiting) + take.events > u32::from(MAX_EVENTS) {
            return Err(Refusal::NoDepth);
        }
        Ok(take)
    }

    fn base_atoms(&self, lots: i64) -> u64 {
        // Lots times their size is within an `i64`: no order names more
        // than `Terms::max_base_lots`.
        lots.unsigned_abs()
            .saturating_mul(self.terms.base_lot.unsigned_abs())
    }
}

impl Pool for OpenBookPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn requires_swap_program(&self, _input: &Address, _mode: Mode) -> bool {
        true
    }

    /// A take fills whole base lots: a sale leaves what is under a lot,
    /// a buy what is under the price of the next lot.
    fn keeps_input(&self, q: &Query<'_>) -> Kept {
        match self.sells(&q.input) {
            Ok(_) => Kept::Lots,
            Err(_) => Kept::Nothing,
        }
    }

    fn amount_in_divisor(&self, input: &Address) -> Option<NonZeroU64> {
        let size = if self.sells(input).ok()? {
            self.terms.base_lot
        } else {
            self.terms.quote_lot
        };
        NonZeroU64::new(size.unsigned_abs())
    }

    fn key(&self) -> Address {
        self.key
    }

    /// The program makes a market's vaults under the token program alone.
    fn pair(&self) -> Pair {
        let side = |mint| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            native: false,
        };
        Pair {
            base: side(self.market.base_mint),
            quote: side(self.market.quote_mint),
        }
    }

    fn reads(&self, input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let side = if *input == self.market.base_mint {
            self.market.bids
        } else {
            self.market.asks
        };
        vec![side, self.market.event_heap]
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("an amount of zero"));
        }
        let selling = self.sells(&q.input)?;
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported(PINS_NONE));
        }
        self.trades(q.clock)?;
        let take = self.take(q.accounts, q.clock, selling, q.amount)?;
        let amount = if selling {
            take.quote_atoms.saturating_sub(take.rebate)
        } else {
            self.base_atoms(take.base_lots)
        };
        if amount == 0 {
            return Err(Refusal::NoDepth);
        }
        Ok(Quoted {
            amount,
            fee_amount: take.rebate,
            fee_mint: self.market.quote_mint,
            walk_steps: Some(take.fills as u16),
        })
    }

    /// The price of the best order that stands. No fee is in it: a take
    /// pays the makers' rebates past it.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("an amount of zero"));
        }
        let selling = self.sells(&q.input)?;
        self.trades(q.clock)?;
        let (side, _) = self.side(q.accounts, selling)?;
        let best = Orders::of(&side, selling, q.clock.unix_timestamp)
            .and_then(price::best)
            .map_err(|_| UNREADABLE)?
            .ok_or(Refusal::NoDepth)?;
        let exact_in = q.mode == Mode::ExactIn;
        // Past a u64, the most there is: never a refusal for the amount.
        let worth = price::at_rate(&self.terms, best, q.amount, selling == exact_in, exact_in);
        Ok(worth.unwrap_or(u64::MAX))
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(OpenBookPool::open(self.key, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>))
    }

    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.book(accounts));
    }

    /// The take, in lots, for the `swap` program alone
    /// ([`Pool::requires_swap_program`]): the program fills what it can and
    /// succeeds, so the floor is the `swap` program's, which holds the
    /// route's output and each leg's rate. A sale names its lots at the
    /// lowest price, a buy its quote lots for as many base lots as they
    /// pay for; the route writes either from what reaches the leg, in lots
    /// ([`Pool::amount_in_divisor`]), and what is under a lot, or under a
    /// lot's price, stays in the source ([`Pool::keeps_input`]). The take
    /// the quote walked must fill: a book that cannot is declined here.
    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let selling = self.sells(&req.input)?;
        let (gives, receives) = if selling {
            (self.market.base_mint, self.market.quote_mint)
        } else {
            (self.market.quote_mint, self.market.base_mint)
        };
        if req.output != receives {
            return Err(Decline::Layout("the mints are not the market's"));
        }
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape(PINS_NONE));
        }
        self.trades(clock)?;
        let take = self.take(accounts, clock, selling, req.amount_in)?;
        let order = if selling {
            Order::Sell {
                lots: take.base_lots,
            }
        } else {
            Order::Buy {
                most: self.terms.max_base_lots(),
                quote_lots: self.terms.quote_lots(req.amount_in).unwrap_or(0),
            }
        };
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source =
            pda::ata(&req.trader, &TOKEN_PROGRAM, &gives).ok_or_else(|| no_address.clone())?;
        let destination = pda::ata(&req.recipient, &TOKEN_PROGRAM, &receives).ok_or(no_address)?;
        let (user_base, user_quote) = if selling {
            (source, destination)
        } else {
            (destination, source)
        };
        let swap = trade::take(
            &trade::Accounts {
                trader: req.trader,
                payer: req.payer,
                market: self.key,
                authority: self.market.authority,
                bids: self.market.bids,
                asks: self.market.asks,
                base_vault: self.market.base_vault,
                quote_vault: self.market.quote_vault,
                event_heap: self.market.event_heap,
                user_base,
                user_quote,
            },
            order,
            self.terms.max_quote_lots(),
        );
        let needs = |address, owner, mint| TokenAccount {
            address,
            owner,
            mint,
            token_program: TOKEN_PROGRAM,
        };
        Ok(Leg {
            swap,
            // A sale's input is max_base_lots; a buy's is max_quote_lots.
            amount_in_at: Some(if selling {
                trade::BASE_LOTS_AT
            } else {
                trade::QUOTE_LOTS_AT
            }),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: vec![
                needs(source, req.trader, gives),
                needs(destination, req.recipient, receives),
            ],
            payer_rent: EVENT_LAMPORTS,
            rent_ahead: 0,
            compute_units: COMPUTE_ONE + COMPUTE_PER_EVENT * take.events.saturating_sub(1),
        })
    }
}
