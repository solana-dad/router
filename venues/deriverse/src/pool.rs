//! An opened instrument: it quotes the book and the pool, and builds the swap.

use std::sync::Arc;

use dad_token::address::is_token_program;
use dad_token::pda;
use dad_venue::{
    Accounts, Address, Clock, Decline, Leg, LegReq, Mode, Pair, Query, Quoted, Refusal, Side,
    TokenAccount, Walk,
};

use crate::accounts::{self, Instrument, State};
use crate::price::{self, Fill};
use crate::program::PROGRAM;
use crate::trade::{self, Accounts as SwapAccounts};
use crate::INFO;

/// **What a swap burns**: this before it walks, and for each price line
/// and resting order its walk visits ([`price::Fill::steps`]), a sale's
/// or a purchase's step, which differ as a purchase visits a line's orders
/// twice. On two recorded states of the SOL/USDC instrument, a sale of 1
/// to 34 steps burnt 39,090 to 93,778 units and a purchase of 2 to 74
/// steps 39,930 to 118,087, each under what this declares by 5 to 15%: a
/// flat 80,000 declared a purchase of 20,000 USDC 68 steps long, which
/// burnt 112,143, short.
const COMPUTE_ONE: u32 = 42_000;
const COMPUTE_PER_SALE_STEP: u32 = 1_700;
const COMPUTE_PER_PURCHASE_STEP: u32 = 1_200;
/// A leg built without its quote's steps: the most a transaction has, as
/// what it walks is not known.
const COMPUTE_NOT_KNOWN: u32 = 1_400_000;

struct Books {
    instrument: Arc<[u8]>,
    lines: Arc<[u8]>,
    bids: Arc<[u8]>,
    asks: Arc<[u8]>,
}

pub struct DeriversePool {
    key: Address,
    instrument: Instrument,
    asset_program: Address,
    crncy_program: Address,
    asset_vault: Address,
    crncy_vault: Address,
    books: Option<Books>,
}

impl DeriversePool {
    pub fn open(key: Address, accounts: &dyn Accounts) -> Result<Self, Refusal> {
        Self::opened(key, None, accounts)
    }

    /// The same, what was derived for it `before` kept.
    fn opened(
        key: Address,
        before: Option<&Instrument>,
        accounts: &dyn Accounts,
    ) -> Result<Self, Refusal> {
        let held = accounts.owned(&key, &PROGRAM)?;
        let instrument = match before {
            Some(before) => before.again(&held.data),
            None => Instrument::decode(&held.data),
        }
        .ok_or(Refusal::Degenerate("not an instrument"))?;
        if !instrument.trading {
            return Err(Refusal::Inactive("the instrument is suspended"));
        }
        let asset_program = token_program(accounts, &instrument.asset_mint)?;
        let crncy_program = token_program(accounts, &instrument.crncy_mint)?;
        let asset_vault =
            accounts::vault_of(&accounts.owned(&instrument.asset_state, &PROGRAM)?.data)
                .ok_or(Refusal::Degenerate("no asset vault"))?;
        let crncy_vault =
            accounts::vault_of(&accounts.owned(&instrument.crncy_state, &PROGRAM)?.data)
                .ok_or(Refusal::Degenerate("no currency vault"))?;
        // The maps a swap reads (776 to 803 KB on mainnet): read from the
        // node before the pool opens, so that a build counts their bytes
        // among what it loads. Not watched: rewritten twice a second, they
        // were two thirds of the bytes a feed sent the router, and held up
        // every write behind them. Their length moves only where the program
        // reallocates them; a repair reads them again, and a build's
        // headroom (64 KiB) covers what they grew since.
        accounts.owned(&instrument.maps, &PROGRAM)?;
        Ok(Self {
            key,
            instrument,
            asset_program,
            crncy_program,
            asset_vault,
            crncy_vault,
            books: None,
        })
    }

    fn books(&self, accounts: &dyn Accounts) -> Result<Books, Refusal> {
        if let Some(books) = &self.books {
            return Ok(Books {
                instrument: Arc::clone(&books.instrument),
                lines: Arc::clone(&books.lines),
                bids: Arc::clone(&books.bids),
                asks: Arc::clone(&books.asks),
            });
        }
        Ok(Books {
            instrument: accounts.owned(&self.key, &PROGRAM)?.data,
            lines: accounts.owned(&self.instrument.lines, &PROGRAM)?.data,
            bids: accounts.owned(&self.instrument.bid_orders, &PROGRAM)?.data,
            asks: accounts.owned(&self.instrument.ask_orders, &PROGRAM)?.data,
        })
    }

    fn fill(&self, books: &Books, base_in: bool, amount: u64) -> Result<Fill, Refusal> {
        let state =
            State::read(&books.instrument).ok_or(Refusal::Degenerate("not an instrument"))?;
        price::exact_in(
            &state,
            &books.lines,
            &books.bids,
            &books.asks,
            base_in,
            amount,
        )
        .filter(|fill| fill.out > 0)
        .ok_or(Refusal::NoDepth)
    }

    fn base_in(&self, mint: &Address) -> Result<bool, Refusal> {
        if *mint == self.instrument.asset_mint {
            Ok(true)
        } else if *mint == self.instrument.crncy_mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }
}

fn token_program(accounts: &dyn Accounts, mint: &Address) -> Result<Address, Refusal> {
    let account = accounts.account(mint)?;
    if is_token_program(&account.owner) {
        Ok(account.owner)
    } else {
        Err(Refusal::Degenerate("a mint of neither token program"))
    }
}

impl dad_venue::Pool for DeriversePool {
    fn info(&self) -> &'static dad_venue::Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        let side = |mint, program| Side {
            mint,
            token_program: program,
            native: false,
        };
        Pair {
            base: side(self.instrument.asset_mint, self.asset_program),
            quote: side(self.instrument.crncy_mint, self.crncy_program),
        }
    }

    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        vec![
            self.instrument.lines,
            self.instrument.bid_orders,
            self.instrument.ask_orders,
        ]
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let base_in = self.base_in(&q.input)?;
        if q.amount == 0 {
            return Err(Refusal::Degenerate("an amount of zero"));
        }
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("no exact output"));
        }
        let books = self.books(q.accounts)?;
        let fill = self.fill(&books, base_in, q.amount)?;
        Ok(Quoted {
            amount: fill.out,
            fee_amount: fill.fee,
            fee_mint: self.instrument.crncy_mint,
            walk_steps: Some(u16::try_from(fill.steps).unwrap_or(u16::MAX)),
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let base_in = self.base_in(&q.input)?;
        if q.amount == 0 {
            return Err(Refusal::Degenerate("an amount of zero"));
        }
        let books = self.books(q.accounts)?;
        let state =
            State::read(&books.instrument).ok_or(Refusal::Degenerate("not an instrument"))?;
        let price = state.market_px();
        if price <= 0 || state.dec <= 0 {
            return Err(Refusal::NoDepth);
        }
        let (base_to_quote, up) = match q.mode {
            Mode::ExactIn => (base_in, true),
            Mode::ExactOut => (!base_in, false),
        };
        // Past a u64, the most there is: never a refusal for the amount.
        let worth = price::at_rate(price, state.dec, q.amount, base_to_quote, up);
        Ok(worth.unwrap_or(u64::MAX))
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("no exact output"));
        }
        let base_in =
            req.input == self.instrument.asset_mint && req.output == self.instrument.crncy_mint;
        let quote_in =
            req.input == self.instrument.crncy_mint && req.output == self.instrument.asset_mint;
        if !base_in && !quote_in {
            return Err(Decline::Layout("the mints are not the instrument's"));
        }
        let (source_mint, dest_mint, source_program, dest_program) = if base_in {
            (
                self.instrument.asset_mint,
                self.instrument.crncy_mint,
                self.asset_program,
                self.crncy_program,
            )
        } else {
            (
                self.instrument.crncy_mint,
                self.instrument.asset_mint,
                self.crncy_program,
                self.asset_program,
            )
        };
        let source = pda::ata(&req.trader, &source_program, &source_mint)
            .ok_or(Decline::Layout("no source account"))?;
        let destination = pda::ata(&req.recipient, &dest_program, &dest_mint)
            .ok_or(Decline::Layout("no destination account"))?;
        let (user_asset, user_crncy) = if base_in {
            (source, destination)
        } else {
            (destination, source)
        };
        let (tree, orders) = if base_in {
            (self.instrument.bids_tree, self.instrument.bid_orders)
        } else {
            (self.instrument.asks_tree, self.instrument.ask_orders)
        };
        let swap = trade::swap(
            &SwapAccounts {
                market: self.key,
                trader: req.trader,
                asset_mint: self.instrument.asset_mint,
                crncy_mint: self.instrument.crncy_mint,
                asset_vault: self.asset_vault,
                crncy_vault: self.crncy_vault,
                tree,
                orders,
                lines: self.instrument.lines,
                maps: self.instrument.maps,
                clients: self.instrument.clients,
                user_asset,
                user_crncy,
                asset_program: self.asset_program,
                crncy_program: self.crncy_program,
            },
            self.instrument.instr_id,
            req.amount_in,
            req.min_out(),
            !base_in,
        );
        let needs = |address, owner, mint, program| TokenAccount {
            address,
            owner,
            mint,
            token_program: program,
        };
        Ok(Leg {
            swap,
            amount_in_at: Some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: source_program,
            output_token_program: dest_program,
            before: Vec::new(),
            token_accounts: vec![
                needs(source, req.trader, source_mint, source_program),
                needs(destination, req.recipient, dest_mint, dest_program),
            ],
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: match req.walk_steps {
                Some(steps) => COMPUTE_ONE.saturating_add(
                    if base_in {
                        COMPUTE_PER_SALE_STEP
                    } else {
                        COMPUTE_PER_PURCHASE_STEP
                    }
                    .saturating_mul(u32::from(steps)),
                ),
                None => COMPUTE_NOT_KNOWN,
            },
        })
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn dad_venue::Pool>, Refusal>> {
        let again = Self::opened(self.key, Some(&self.instrument), accounts);
        Some(again.map(|pool| Arc::new(pool) as Arc<dyn dad_venue::Pool>))
    }

    fn work_out(&mut self, accounts: &dyn Accounts) {
        let Ok(books) = (|| {
            Ok::<_, Refusal>(Books {
                instrument: accounts.owned(&self.key, &PROGRAM)?.data,
                lines: accounts.owned(&self.instrument.lines, &PROGRAM)?.data,
                bids: accounts.owned(&self.instrument.bid_orders, &PROGRAM)?.data,
                asks: accounts.owned(&self.instrument.ask_orders, &PROGRAM)?.data,
            })
        })() else {
            return;
        };
        self.books = Some(books);
    }
}
