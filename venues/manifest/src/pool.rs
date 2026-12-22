//! An opened market: it quotes from the resting orders and builds the swap.

use std::sync::Arc;

use dad_token::address::{is_token_program, TOKEN_2022_PROGRAM};
use dad_token::pda;
use dad_venue::{
    Accounts, Address, Clock, Decline, Leg, LegReq, Mode, Pair, Query, Quoted, Refusal, Side,
    TokenAccount, Walk,
};

use crate::accounts::Market;
use crate::price::{self, Fill};
use crate::program::PROGRAM;
use crate::trade::{self, Accounts as SwapAccounts};
use crate::INFO;

/// One book is this much; each further order the quote filled is a little more.
const COMPUTE_ONE: u32 = 16_000;
const COMPUTE_PER_STEP: u32 = 4_000;
/// Each block the swap grows the market by: a transfer of its rent and
/// the account's new length.
const COMPUTE_PER_BLOCK_GROWN: u32 = 3_000;

pub struct ManifestPool {
    key: Address,
    market: Market,
    base_program: Address,
    quote_program: Address,
    /// Why the market is not quoted: a mint of Token-2022 whose transfers
    /// withhold a fee (not priced) or cannot be built.
    unsupported: Option<&'static str>,
    /// The market's bytes, once worked out. A quote that has them reads nothing.
    book: Option<Arc<[u8]>>,
}

impl ManifestPool {
    pub fn open(key: Address, accounts: &dyn Accounts) -> Result<Self, Refusal> {
        let held = accounts.owned(&key, &PROGRAM)?;
        let market = Market::decode(&held.data).ok_or(Refusal::Degenerate("not a market"))?;
        let base_program = token_program(accounts, &market.base_mint)?;
        let quote_program = token_program(accounts, &market.quote_mint)?;
        let unsupported = match unsupported(accounts, &market.base_mint, &base_program)? {
            None => unsupported(accounts, &market.quote_mint, &quote_program)?,
            why => why,
        };
        Ok(Self {
            key,
            market,
            base_program,
            quote_program,
            unsupported,
            book: None,
        })
    }

    /// `mint`, where the swap names it: a mint of Token-2022.
    fn named(mint: Address, program: &Address) -> Option<Address> {
        (*program == TOKEN_2022_PROGRAM).then_some(mint)
    }

    fn book(&self, accounts: &dyn Accounts) -> Result<Arc<[u8]>, Refusal> {
        if let Some(book) = &self.book {
            return Ok(Arc::clone(book));
        }
        Ok(accounts.owned(&self.key, &PROGRAM)?.data)
    }

    fn fill(&self, data: &[u8], base_in: bool, amount: u64, slot: u64) -> Result<Fill, Refusal> {
        let market = Market::decode(data).ok_or(Refusal::Degenerate("not a market"))?;
        let fill = if base_in {
            price::sell(data, &market, amount, slot)
        } else {
            price::buy(data, &market, amount, slot)
        };
        fill.ok_or(Refusal::Degenerate("the book does not read"))
    }

    fn side(&self, mint: &Address) -> Result<bool, Refusal> {
        if *mint == self.market.base_mint {
            Ok(true)
        } else if *mint == self.market.quote_mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }
}

/// Why a market with this mint is not quoted, if it is not: a transfer
/// fee (the program takes it from what moves, which this module does not
/// price), or a mint whose transfers cannot be built now (paused, hooked,
/// not transferable).
fn unsupported(
    accounts: &dyn Accounts,
    mint: &Address,
    program: &Address,
) -> Result<Option<&'static str>, Refusal> {
    if dad_token::mint::transfer_fee(accounts, mint, program)?.is_some() {
        return Ok(Some("a mint with a transfer fee is not priced"));
    }
    if dad_token::mint::guards(accounts, mint, program)?.blocks_transfer() {
        return Ok(Some("a mint whose transfers cannot be built"));
    }
    Ok(None)
}

fn token_program(accounts: &dyn Accounts, mint: &Address) -> Result<Address, Refusal> {
    let account = accounts.account(mint)?;
    if is_token_program(&account.owner) {
        Ok(account.owner)
    } else {
        Err(Refusal::Degenerate("a mint of neither token program"))
    }
}

impl dad_venue::Pool for ManifestPool {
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
            base: side(self.market.base_mint, self.base_program),
            quote: side(self.market.quote_mint, self.quote_program),
        }
    }

    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        Vec::new()
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let base_in = self.side(&q.input)?;
        if q.amount == 0 {
            return Err(Refusal::Degenerate("an amount of zero"));
        }
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("no exact output"));
        }
        if let Some(why) = self.unsupported {
            return Err(Refusal::Unsupported(why));
        }
        let book = self.book(q.accounts)?;
        let fill = self.fill(&book, base_in, q.amount, q.clock.slot)?;
        // An exact-in leg spends its input to the atom (the `swap`
        // program holds the source to it): a walk that leaves some of it
        // with the trader does not fill the amount.
        if fill.out == 0 || fill.spent != q.amount {
            return Err(Refusal::NoDepth);
        }
        Ok(Quoted {
            amount: fill.out,
            fee_amount: 0,
            fee_mint: self.market.quote_mint,
            walk_steps: Some(fill.steps),
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let base_in = self.side(&q.input)?;
        if q.amount == 0 {
            return Err(Refusal::Degenerate("an amount of zero"));
        }
        let book = self.book(q.accounts)?;
        let market = Market::decode(&book).ok_or(Refusal::Degenerate("not a market"))?;
        let index = if base_in {
            market.bids_best
        } else {
            market.asks_best
        };
        let price = price::best(&book, index, q.clock.slot).ok_or(Refusal::NoDepth)?;
        // Exact in rounds up, at the best price. Exact out floors the other way.
        let (of_base, up) = match q.mode {
            Mode::ExactIn => (base_in, true),
            Mode::ExactOut => (!base_in, false),
        };
        // Past a u64, the most there is: never a refusal for the amount.
        Ok(price::at_rate(price, q.amount, of_base, up).unwrap_or(u64::MAX))
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("no exact output"));
        }
        let base_in = req.input == self.market.base_mint && req.output == self.market.quote_mint;
        let quote_in = req.input == self.market.quote_mint && req.output == self.market.base_mint;
        if !base_in && !quote_in {
            return Err(Decline::Layout("the mints are not the market's"));
        }
        let book = self.book(accounts).map_err(held)?;
        if Market::decode(&book).is_none() {
            return Err(Decline::Layout("not a market"));
        }
        let (source_mint, dest_mint) = if base_in {
            (self.market.base_mint, self.market.quote_mint)
        } else {
            (self.market.quote_mint, self.market.base_mint)
        };
        let (source_program, dest_program) = if base_in {
            (self.base_program, self.quote_program)
        } else {
            (self.quote_program, self.base_program)
        };
        let source = pda::ata(&req.trader, &source_program, &source_mint)
            .ok_or(Decline::Layout("no source account"))?;
        let destination = pda::ata(&req.recipient, &dest_program, &dest_mint)
            .ok_or(Decline::Layout("no destination account"))?;
        // The base account is the trader's when the trader spends base and
        // the recipient's when the trader buys it. The quote account is the
        // other one.
        let (trader_base, trader_quote) = if base_in {
            (source, destination)
        } else {
            (destination, source)
        };
        let swap = trade::swap(
            &SwapAccounts {
                market: self.key,
                trader: req.trader,
                trader_base,
                trader_quote,
                base_vault: self.market.base_vault,
                quote_vault: self.market.quote_vault,
                base_program: self.base_program,
                quote_program: self.quote_program,
                base_mint: Self::named(self.market.base_mint, &self.base_program),
                quote_mint: Self::named(self.market.quote_mint, &self.quote_program),
            },
            req.amount_in,
            req.min_out(),
            base_in,
        );
        // The blocks the swap grows the market by, each at the payer's
        // rent: what the market lacks of the two free blocks it needs.
        let grown = crate::accounts::BLOCKS_A_SWAP_NEEDS.saturating_sub(
            crate::accounts::free_blocks(&book, crate::accounts::BLOCKS_A_SWAP_NEEDS)
                .ok_or(Decline::Layout("the free blocks do not read"))?,
        );
        let payer_rent = if grown == 0 {
            0
        } else {
            let rate = dad_token::rent::rate_or_ceiling(accounts)
                .map_err(|why| Decline::Config(why.reason()))?;
            u64::from(grown) * crate::accounts::BLOCK as u64 * rate
        };
        let steps = req.walk_steps.unwrap_or(1);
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
            payer_rent,
            rent_ahead: 0,
            compute_units: COMPUTE_ONE
                .saturating_add(COMPUTE_PER_STEP.saturating_mul(u32::from(steps.saturating_sub(1))))
                .saturating_add(COMPUTE_PER_BLOCK_GROWN.saturating_mul(grown)),
        })
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn dad_venue::Pool>, Refusal>> {
        Some(Self::open(self.key, accounts).map(|pool| Arc::new(pool) as Arc<dyn dad_venue::Pool>))
    }

    fn work_out(&mut self, accounts: &dyn Accounts) {
        if let Ok(held) = accounts.owned(&self.key, &PROGRAM) {
            self.book = Some(held.data);
        }
    }
}

fn held(why: Refusal) -> Decline {
    match why {
        Refusal::NotHeld(k) => Decline::NotHeld(k),
        Refusal::Absent(k) => Decline::Absent(k),
        Refusal::Degenerate(s) | Refusal::Unsupported(s) | Refusal::Inactive(s) => {
            Decline::Layout(s)
        }
        Refusal::NotThePool => Decline::Layout("not the pool"),
        Refusal::NoDepth => Decline::Layout("no depth"),
    }
}
