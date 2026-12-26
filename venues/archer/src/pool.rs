//! An opened market: its header, the registry's books, and the token
//! program of each mint. A quote reads the two vaults, the books and the
//! last-restart sysvar, once for a state that stands ([`Pool::work_out`]).

use std::sync::Arc;

use dad_token::account as token_account;
use dad_token::address::is_token_program;
use dad_token::pda;
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{self, Market, BOOK_ACTIVE, MAX_BOOKS};
use crate::price::{self, Book, Level};
use crate::program::{LAST_RESTART, PROGRAM, REGISTRY_SEED};
use crate::trade;
use crate::INFO;

/// One book, measured once. A swap of it burnt about 17,000 units; the
/// declaration sits under three times that, which is as far as a proof
/// allows a model to sit over the program.
const COMPUTE_ONE_BOOK: u32 = 40_000;
/// Each further book the instruction names.
const COMPUTE_PER_BOOK: u32 = 5_000;

const PAUSED: &str = "the market is not active";
const BELOW_A_LOT: &str = "the amount is below one lot";

/// A maker book as a quote left it, with what says whether it trades.
#[derive(Clone, Copy)]
struct KeptBook {
    key: Address,
    status: u8,
    updated: u64,
    expiry: u64,
    mid: u64,
    anchor: u64,
    locked: u64,
    free: u64,
    tick_num: u64,
    tick_den: u64,
    bids: [Level; price::LEVELS],
    n_bids: usize,
    asks: [Level; price::LEVELS],
    n_asks: usize,
    of_market: bool,
}

impl KeptBook {
    const EMPTY: KeptBook = KeptBook {
        key: Address::new_from_array([0; 32]),
        status: 0,
        updated: 0,
        expiry: 0,
        mid: 0,
        anchor: 0,
        locked: 0,
        free: 0,
        tick_num: 0,
        tick_den: 1,
        bids: [Level { size: 0, price: 0 }; price::LEVELS],
        n_bids: 0,
        asks: [Level { size: 0, price: 0 }; price::LEVELS],
        n_asks: 0,
        of_market: false,
    };
}

/// What a quote prices from. The books sit in the value, so a quote
/// allocates nothing to hold them.
#[derive(Clone, Copy)]
struct Ready {
    market: Market,
    restart: u64,
    base_vault: u64,
    quote_vault: u64,
    books: [KeptBook; MAX_BOOKS],
    n_books: usize,
}

/// An opened Archer market.
pub struct ArcherPool {
    key: Address,
    market: Market,
    registry: Address,
    books: [Address; MAX_BOOKS],
    n_books: usize,
    base_program: Address,
    quote_program: Address,
    worked: Worked<Result<Ready, Refusal>>,
}

impl ArcherPool {
    /// The market at `key`, from what `accounts` holds of it.
    pub fn open(key: Address, accounts: &dyn Accounts) -> Result<ArcherPool, Refusal> {
        ArcherPool::opened(key, None, accounts)
    }

    /// The same, its maker registry's address derived before where it is
    /// given: of the market's address alone.
    fn opened(
        key: Address,
        registry: Option<Address>,
        accounts: &dyn Accounts,
    ) -> Result<ArcherPool, Refusal> {
        let header = accounts.owned(&key, &PROGRAM)?;
        let market = Market::decode(&header.data)
            .ok_or(Refusal::Degenerate("the account is not an Archer market"))?;
        let derived = || pda::find(&[REGISTRY_SEED, key.as_array()], &PROGRAM).map(|(at, _)| at);
        let registry = (registry.or_else(derived))
            .ok_or(Refusal::Degenerate("the maker registry cannot be derived"))?;
        let reg = accounts.owned(&registry, &PROGRAM)?;
        let (books, n_books) = accounts::registry_books(&reg.data).ok_or(Refusal::Degenerate(
            "the account is not the market's maker registry",
        ))?;
        let base_program = token_program(accounts, &market.base_mint)?;
        let quote_program = token_program(accounts, &market.quote_mint)?;
        Ok(ArcherPool {
            key,
            market,
            registry,
            books,
            n_books,
            base_program,
            quote_program,
            worked: Worked::NONE,
        })
    }

    fn read(&self, accounts: &dyn Accounts) -> Result<Ready, Refusal> {
        let header = accounts.owned(&self.key, &PROGRAM)?;
        let market = Market::decode(&header.data)
            .ok_or(Refusal::Degenerate("the account is not an Archer market"))?;
        let restart = restart(accounts)?;
        let base_vault = token_account::balance(accounts, &market.base_vault)?;
        let quote_vault = token_account::balance(accounts, &market.quote_vault)?;
        let mut books = [KeptBook::EMPTY; MAX_BOOKS];
        let mut n_books = 0;
        for key in self.books.iter().take(self.n_books) {
            let data = accounts.owned(key, &PROGRAM)?;
            if let Some(book) = kept_book(*key, &data.data, &self.key) {
                books[n_books] = book;
                n_books += 1;
            }
        }
        Ok(Ready {
            market,
            restart,
            base_vault,
            quote_vault,
            books,
            n_books,
        })
    }

    fn ready<'a>(
        &'a self,
        accounts: &'a dyn Accounts,
    ) -> Result<std::borrow::Cow<'a, Ready>, Refusal> {
        if let Some(kept) = self.worked.at(accounts) {
            return match kept {
                Ok(ready) => Ok(std::borrow::Cow::Borrowed(ready)),
                Err(refusal) => Err(refusal.clone()),
            };
        }
        Ok(std::borrow::Cow::Owned(self.read(accounts)?))
    }
}

fn token_program(accounts: &dyn Accounts, mint: &Address) -> Result<Address, Refusal> {
    let account = accounts.account(mint)?;
    if is_token_program(&account.owner) {
        Ok(account.owner)
    } else {
        Err(Refusal::Degenerate("a mint is not under a token program"))
    }
}

fn restart(accounts: &dyn Accounts) -> Result<u64, Refusal> {
    let data = accounts.data(&LAST_RESTART)?;
    let b = data
        .get(..8)
        .ok_or(Refusal::Degenerate("the last-restart sysvar is short"))?;
    Ok(u64::from_le_bytes(b.try_into().unwrap_or([0; 8])))
}

fn kept_book(key: Address, data: &[u8], market_key: &Address) -> Option<KeptBook> {
    if data.len() < accounts::BOOK_LEN || &data[..8] != accounts::BOOK_DISC {
        return None;
    }
    let mid = accounts::book_u64(data, accounts::BOOK_MID_AT)?;
    let (bids, n_bids) = side(data, true, mid)?;
    let (asks, n_asks) = side(data, false, mid)?;
    Some(KeptBook {
        key,
        status: *data.get(accounts::BOOK_STATUS_AT)?,
        updated: accounts::book_u64(data, accounts::BOOK_UPDATED_AT)?,
        expiry: accounts::book_u64(data, accounts::BOOK_EXPIRY_AT)?,
        mid,
        anchor: accounts::book_u64(data, accounts::BOOK_SYNC_AT)?,
        locked: accounts::book_u64(data, accounts::BOOK_QUOTE_LOCKED_AT)?,
        free: accounts::book_u64(data, accounts::BOOK_QUOTE_FREE_AT)?,
        tick_num: accounts::book_u64(data, accounts::BOOK_TICK_NUM_AT)?,
        tick_den: accounts::book_u64(data, accounts::BOOK_TICK_DEN_AT)?,
        bids,
        n_bids,
        asks,
        n_asks,
        of_market: accounts::book_of(data, market_key),
    })
}

fn side(data: &[u8], bids: bool, mid: u64) -> Option<([Level; price::LEVELS], usize)> {
    let mut out = [Level { size: 0, price: 0 }; price::LEVELS];
    let mut n = 0;
    let mut from = 0;
    while n < price::LEVELS {
        let Some((idx, price, size)) = accounts::next_level(data, bids, from, mid) else {
            break;
        };
        out[n] = Level { size, price };
        n += 1;
        from = idx + 1;
    }
    Some((out, n))
}

fn trades(book: &KeptBook, maker_fee_ppm: i32, slot: u64, restart: u64) -> bool {
    if !book.of_market || book.status != BOOK_ACTIVE {
        return false;
    }
    if restart > 0 && book.updated <= restart {
        return false;
    }
    if book.expiry > 0 && slot.saturating_sub(book.updated) >= book.expiry {
        return false;
    }
    fundable(book, maker_fee_ppm)
}

fn fundable(book: &KeptBook, maker_fee_ppm: i32) -> bool {
    if book.anchor == 0 || book.anchor == book.mid {
        return true;
    }
    let Some(total) = book.locked.checked_add(book.free) else {
        return false;
    };
    match bid_reserve(book, maker_fee_ppm) {
        Some(need) => total >= need,
        None => false,
    }
}

fn bid_reserve(book: &KeptBook, maker_fee_ppm: i32) -> Option<u64> {
    let notional = bid_notional(book)?;
    let buffer = if maker_fee_ppm > 0 {
        let b = u128::from(notional) * u128::from(maker_fee_ppm as u32) + 999_999;
        u64::try_from(b / 1_000_000).ok()?
    } else {
        0
    };
    notional.checked_add(buffer)
}

fn bid_notional(book: &KeptBook) -> Option<u64> {
    if book.tick_den == 0 {
        return None;
    }
    if book.tick_num.is_multiple_of(book.tick_den) {
        let k = u128::from(book.tick_num / book.tick_den);
        let mut weighted = 0u128;
        for level in book.bids.iter().take(book.n_bids) {
            weighted = weighted.checked_add(u128::from(level.size) * u128::from(level.price))?;
        }
        return u64::try_from(weighted.checked_mul(k)?).ok();
    }
    let mut total = 0u64;
    for level in book.bids.iter().take(book.n_bids) {
        let num = u128::from(level.size) * u128::from(level.price) * u128::from(book.tick_num);
        let quote = u64::try_from(num.div_ceil(u128::from(book.tick_den))).ok()?;
        total = total.checked_add(quote)?;
    }
    Some(total)
}

fn views(ready: &Ready, slot: u64) -> ([Book; MAX_BOOKS], usize, [Address; MAX_BOOKS], usize) {
    let mut books = [Book::EMPTY; MAX_BOOKS];
    let mut keys = [Address::new_from_array([0; 32]); MAX_BOOKS];
    let mut n = 0;
    for book in ready.books.iter().take(ready.n_books) {
        if n >= MAX_BOOKS || !trades(book, ready.market.maker_fee_ppm, slot, ready.restart) {
            continue;
        }
        let mut view = Book::EMPTY;
        view.bids = book.bids;
        view.n_bids = book.n_bids;
        view.asks = book.asks;
        view.n_asks = book.n_asks;
        books[n] = view;
        keys[n] = book.key;
        n += 1;
    }
    (books, n, keys, n)
}

fn state(market: &Market) -> Result<(), Refusal> {
    if market.base_atoms_per_base_lot == 0
        || market.quote_atoms_per_quote_lot == 0
        || market.tick_size == 0
        || market.base_atoms_per_unit().unwrap_or(0) == 0
    {
        return Err(Refusal::Degenerate("the market has no lot size"));
    }
    if market.status != accounts::MARKET_ACTIVE {
        return Err(Refusal::Inactive(PAUSED));
    }
    Ok(())
}

fn side_of(pool: &ArcherPool, input: &Address) -> Result<bool, Refusal> {
    if *input == pool.market.base_mint {
        Ok(true)
    } else if *input == pool.market.quote_mint {
        Ok(false)
    } else {
        Err(Refusal::NotThePool)
    }
}

impl Pool for ArcherPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        Pair {
            base: Side {
                mint: self.market.base_mint,
                token_program: self.base_program,
                native: false,
            },
            quote: Side {
                mint: self.market.quote_mint,
                token_program: self.quote_program,
                native: false,
            },
        }
    }

    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let mut keys = Vec::with_capacity(4 + self.n_books);
        keys.extend([
            self.market.base_vault,
            self.market.quote_vault,
            self.registry,
            LAST_RESTART,
        ]);
        keys.extend(self.books.iter().take(self.n_books).copied());
        keys
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let base_in = side_of(self, &q.input)?;
        if q.amount == 0 {
            return Err(Refusal::Degenerate("an amount of zero"));
        }
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        let ready = self.ready(q.accounts)?;
        state(&ready.market)?;
        let (books, n, _, _) = views(&ready, q.clock.slot);
        let fill = if base_in {
            price::sell(&ready.market, &books[..n], q.amount, ready.quote_vault)
        } else {
            price::buy(&ready.market, &books[..n], q.amount, ready.base_vault)
        };
        let Some(fill) = fill else {
            return Err(Refusal::NoDepth);
        };
        Ok(Quoted {
            amount: fill.out_atoms,
            fee_amount: fill.fee_atoms,
            fee_mint: self.market.quote_mint,
            walk_steps: Some(u16::try_from(fill.steps).unwrap_or(u16::MAX)),
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let base_in = side_of(self, &q.input)?;
        if q.amount == 0 {
            return Err(Refusal::Degenerate("an amount of zero"));
        }
        let ready = self.ready(q.accounts)?;
        state(&ready.market)?;
        let (books, n, _, _) = views(&ready, q.clock.slot);
        let Some(best) = price::best(&books[..n], base_in) else {
            return Err(Refusal::NoDepth);
        };
        let exact_in = q.mode == Mode::ExactIn;
        let (of_base, up) = if exact_in {
            (base_in, true)
        } else {
            (!base_in, false)
        };
        price::at_rate(&ready.market, best, q.amount, of_base, up).ok_or(Refusal::NoDepth)
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        let again = ArcherPool::opened(self.key, Some(self.registry), accounts);
        Some(again.map(|pool| Arc::new(pool) as Arc<dyn Pool>))
    }

    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.read(accounts));
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        let base_in = if req.input == self.market.base_mint && req.output == self.market.quote_mint
        {
            true
        } else if req.input == self.market.quote_mint && req.output == self.market.base_mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the market's"));
        };
        let (market, books) = self.leg_books(accounts, clock, req.walk)?;
        let (in_per, out_per, side) = if base_in {
            (
                market.base_atoms_per_base_lot,
                market.quote_atoms_per_quote_lot,
                trade::SIDE_ASK,
            )
        } else {
            (
                market.quote_atoms_per_quote_lot,
                market.base_atoms_per_base_lot,
                trade::SIDE_BID,
            )
        };
        let amount_lots = trade::lots_down(req.amount_in, in_per).unwrap_or(0);
        if amount_lots == 0 {
            return Err(Decline::Layout(BELOW_A_LOT));
        }
        let min_lots = trade::lots_up(req.min_out(), out_per).unwrap_or(0);
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let gives = if base_in {
            &self.pair().base
        } else {
            &self.pair().quote
        };
        let receives = if base_in {
            &self.pair().quote
        } else {
            &self.pair().base
        };
        let source =
            pda::ata(&req.trader, &gives.token_program, &gives.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &receives.token_program, &receives.mint).ok_or(no_address)?;
        let (taker_base, taker_quote, fee_wallet) = if base_in {
            (source, destination, destination)
        } else {
            (destination, source, source)
        };
        let swap = trade::swap(
            &trade::Accounts {
                market: self.key,
                taker: req.trader,
                fee_wallet,
                base_mint: market.base_mint,
                quote_mint: market.quote_mint,
                base_vault: market.base_vault,
                quote_vault: market.quote_vault,
                taker_base,
                taker_quote,
                base_token_program: self.base_program,
                quote_token_program: self.quote_program,
                books,
            },
            amount_lots,
            min_lots,
            side,
        );
        let needs = |address, owner: Address, side: &Side| TokenAccount {
            address,
            owner,
            mint: side.mint,
            token_program: side.token_program,
        };
        // No place for the input: the leg goes alone, as this instruction
        // with its lots, and in no route of the `swap` program. A route
        // writes atoms where a leg names its input and floor, and the
        // program reads lots there (no market has a base lot of one atom:
        // written over a lot of 1,000,000 lamports, the atoms asked for a
        // million times the input). And a swap spends whole lots at whole
        // prices, leaving atoms of its input with the trader, where a
        // route holds its source to all of it.
        let amount_in_at = None;
        let n = u32::try_from(swap.accounts.len()).unwrap_or(1);
        let books_named = n.saturating_sub(11).max(1);
        Ok(Leg {
            swap,
            amount_in_at,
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
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_ONE_BOOK + COMPUTE_PER_BOOK * books_named.saturating_sub(1),
        })
    }
}

impl ArcherPool {
    fn leg_books(
        &self,
        accounts: &dyn Accounts,
        clock: &Clock,
        walk: Walk,
    ) -> Result<(Market, Vec<Address>), Decline> {
        let header = accounts.owned(&self.key, &PROGRAM).map_err(held)?;
        let market = Market::decode(&header.data)
            .ok_or(Decline::Layout("the account is not an Archer market"))?;
        if market.status != accounts::MARKET_ACTIVE {
            return Err(Decline::Layout(PAUSED));
        }
        let restart = restart(accounts).map_err(held)?;
        let mut keys = Vec::new();
        let most = usize::from(walk.0).max(1);
        for key in self.books.iter().take(self.n_books) {
            if keys.len() >= most.min(MAX_BOOKS) {
                break;
            }
            let data = accounts.owned(key, &PROGRAM).map_err(held)?;
            let Some(book) = kept_book(*key, &data.data, &self.key) else {
                continue;
            };
            if trades(&book, market.maker_fee_ppm, clock.slot, restart) {
                keys.push(*key);
            }
        }
        Ok((market, keys))
    }
}

fn held(refusal: Refusal) -> Decline {
    match refusal {
        Refusal::NotHeld(key) => Decline::NotHeld(key),
        Refusal::Absent(key) => Decline::Absent(key),
        Refusal::Inactive(why) | Refusal::Degenerate(why) | Refusal::Unsupported(why) => {
            Decline::Layout(why)
        }
        Refusal::NoDepth | Refusal::NotThePool => Decline::Layout("the market cannot be read"),
    }
}
