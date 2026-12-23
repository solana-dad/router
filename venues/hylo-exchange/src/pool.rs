//! **One pair of one of the program's accounts, opened.** What it opens on
//! is that account alone; a quote reads what stops the program, Pyth's price
//! and what the program holds, once for a state that stands
//! ([`Pool::work_out`]); a leg reads nothing and derives the wallets' two
//! token accounts.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::{account as token_account, mint as token_mint, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Named, Pair, Pool, Query, Quoted,
    Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{self, Hylo, Price, Staked, Terms, Usdc};
use crate::price::{self, Books, Filled, Rate, Unit, Way};
use crate::program::{self, usdc, Backing, HYLO, HYUSD, PRICES, PROGRAM, STAKED, USDC_PAIR, XSOL};
use crate::trade::{self, Ends, Swap};
use crate::INFO;

/// **What a swap is declared at**: a fifth over the most the bench measured,
/// 61,000 on every recorded pair at every price and size.
const COMPUTE_UNITS: u32 = 74_000;

const STOPPED: &str = "the program is paused";
const PAUSED: &str = "the pair is paused";
const NOT_HARVESTED: &str = "the pair's yield is not taken yet this epoch";
const OWES: &str = "the pair owes the pool of staked hyUSD";
const NO_PRICE: &str = "Pyth's price is too old or too wide for the program";
/// The program still takes the price, and will not a second from now.
pub const PRICE_ENDS: &str = "Pyth's price is a second from too old for the program";
const OFF_PAR: &str = "USDC is too far from a dollar for the program";
const NOT_THAT_WAY: &str = "what backs hyUSD is worth too much, or too little, for a swap this way";
const NOT_COUNTED: &str = "the program has not read what staked SOL is worth this epoch";
const NOT_ITS_OWN: &str = "an account of the pair is not the one it says";
const UNKNOWN: &str = "an account of the program the module does not know";

/// **What a pair trades.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Trades {
    /// A token that backs hyUSD against it.
    Stable(&'static Backing),
    /// The leveraged token of one against it.
    Lever(&'static Backing),
    /// hyUSD against USDC.
    Usdc,
}

/// The number of pairs of the account at `key`.
pub(crate) fn pairs(key: &Address) -> u16 {
    match *key {
        USDC_PAIR => 1,
        _ => 2,
    }
}

impl Trades {
    /// The pair `at` of the account at `key`. `None` where there is none.
    pub(crate) fn of(key: &Address, at: u16) -> Option<Trades> {
        Some(match (*key, at) {
            (HYLO, 0) => Trades::Stable(&STAKED),
            (HYLO, 1) => Trades::Lever(&STAKED),
            (USDC_PAIR, 0) => Trades::Usdc,
            (key, 0) => Trades::Stable(program::pair_at(&key)?),
            (key, 1) => Trades::Lever(program::pair_at(&key)?),
            _ => return None,
        })
    }

    /// Its two mints and what the program holds of each.
    pub(crate) fn named(&self) -> Named {
        let (mints, vaults) = match self {
            Trades::Stable(of) => ([of.mint, HYUSD], [Some(of.vault), None]),
            Trades::Lever(of) => ([of.lever, of.mint], [None, Some(of.vault)]),
            Trades::Usdc => ([HYUSD, usdc::MINT], [None, Some(usdc::VAULT)]),
        };
        Named { mints, vaults }
    }

    /// The token that backs hyUSD in it.
    fn backing(&self) -> Option<&'static Backing> {
        match self {
            Trades::Stable(of) | Trades::Lever(of) => Some(of),
            Trades::Usdc => None,
        }
    }

    /// The swap that takes `input`.
    fn swap(&self, input: &Address, staked: bool) -> Option<Swap> {
        let [base, quote] = self.named().mints;
        let sells = match *input {
            mint if mint == base => true,
            mint if mint == quote => false,
            _ => return None,
        };
        let (backing, way) = match (*self, sells) {
            (Trades::Usdc, true) => return Some(Swap::RedeemUsdc),
            (Trades::Usdc, false) => return Some(Swap::MintUsdc),
            (Trades::Stable(of), true) => (of, Way::MintStable),
            (Trades::Stable(of), false) => (of, Way::RedeemStable),
            (Trades::Lever(of), true) => (of, Way::RedeemLever),
            (Trades::Lever(of), false) => (of, Way::MintLever),
        };
        Some(match staked {
            true => Swap::Staked(backing, way),
            false => Swap::Pair(backing, way),
        })
    }
}

/// **The account it opens on.**
#[derive(Debug, Clone, Copy)]
enum Own {
    Pair(accounts::Pair),
    Hylo(Hylo),
    Usdc(Usdc),
}

/// **What a quote reads.**
#[derive(Debug, Clone, Copy)]
struct Read {
    stopped: bool,
    /// Pyth's price; `None` where the program takes none so written.
    price: Option<Price>,
    /// What the leveraged token's mint counts.
    lever: u64,
    /// What the staked SOL is worth, and the epoch it was read in.
    worth: (u64, u64),
    /// What the program holds of the token it does not mint.
    holds: u64,
}

/// One pair of the program.
#[derive(Debug, Clone)]
pub struct HyloPool {
    key: Address,
    at: u16,
    trades: Trades,
    own: Own,
    worked: Worked<Result<Read, Refusal>>,
}

/// A swap of a query, ready to price.
enum Met {
    Books {
        way: Way,
        books: Books,
        unit: Unit,
        /// The most hyUSD the epoch still mints or redeems.
        left: u64,
    },
    /// One for one, less a fee in ten-thousandths, and the most that is
    /// paid.
    Straight { fee: u64, pays: u64 },
}

impl Met {
    fn filled(&self, amount: u64) -> Option<Filled> {
        match self {
            Met::Books {
                way,
                books,
                unit,
                left,
            } => books
                .filled(*way, unit, amount)
                .filter(|filled| filled.volume <= *left),
            Met::Straight { fee, pays } => {
                price::straight(amount, *fee).filter(|filled| filled.out <= *pays)
            }
        }
        .filter(|filled| filled.out != 0)
    }

    fn rate(&self) -> Option<Rate> {
        match self {
            Met::Books {
                way, books, unit, ..
            } => books.rate(*way, unit),
            Met::Straight { fee, pays } => {
                Rate::new(1, 1, *fee, price::COARSE).filter(|_| *pays != 0)
            }
        }
    }
}

impl HyloPool {
    /// **The pair `at` of the account at `key`.**
    pub fn at(key: Address, at: u16, accounts: &dyn Accounts) -> Result<HyloPool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let data = &account.data;
        let trades = Trades::of(&key, at).ok_or(Refusal::Unsupported(UNKNOWN))?;
        let own = match key {
            HYLO => Hylo::decode(data).map(Own::Hylo),
            USDC_PAIR => Usdc::decode(data).map(Own::Usdc),
            _ => accounts::Pair::decode(data)
                .filter(|pair| trades.backing().is_some_and(|of| of.mint == pair.mint))
                .map(Own::Pair),
        }
        .ok_or(Refusal::Degenerate(UNKNOWN))?;
        Ok(HyloPool {
            key,
            at,
            trades,
            own,
            worked: Worked::NONE,
        })
    }

    fn terms(&self) -> Option<&Terms> {
        match &self.own {
            Own::Pair(pair) => Some(&pair.terms),
            Own::Hylo(hylo) => Some(&hylo.terms),
            Own::Usdc(_) => None,
        }
    }

    /// The account of Pyth's price.
    fn oracle(&self) -> Address {
        self.terms().map_or(usdc::ORACLE, |terms| terms.oracle)
    }

    /// The staked SOL whose worth a quote reads.
    fn valued(&self) -> Option<&'static Backing> {
        let staked = matches!(self.own, Own::Hylo(_));
        self.trades.backing().filter(|_| staked)
    }

    /// Where the program holds the token it does not mint.
    fn vault(&self) -> Address {
        self.trades.backing().map_or(usdc::VAULT, |of| of.vault)
    }

    fn read(&self, accounts: &dyn Accounts) -> Result<Read, Refusal> {
        let stopped = match &self.own {
            Own::Hylo(hylo) => hylo.stopped,
            _ => {
                let hylo = accounts.owned(&HYLO, &PROGRAM)?;
                Hylo::decode(&hylo.data)
                    .ok_or(Refusal::Degenerate(UNKNOWN))?
                    .stopped
            }
        };
        let price = accounts.owned(&self.oracle(), &PRICES)?;
        let lever = match self.trades.backing() {
            None => 0,
            Some(of) => {
                let mint = accounts.owned(&of.lever, &TOKEN_PROGRAM)?;
                token_mint::supply(&mint.data).map_err(|_| Refusal::Degenerate(NOT_ITS_OWN))?
            }
        };
        let worth = match self.valued() {
            None => (price::ONE, 0),
            Some(of) => {
                let account = accounts.owned(&of.account, &PROGRAM)?;
                let staked = Staked::decode(&account.data)
                    .filter(|staked| staked.mint == of.mint)
                    .ok_or(Refusal::Degenerate(NOT_ITS_OWN))?;
                (staked.worth, staked.epoch)
            }
        };
        Ok(Read {
            stopped,
            price: Price::decode(&price.data),
            lever,
            worth,
            holds: token_account::balance(accounts, &self.vault())?,
        })
    }

    fn swap(&self, input: &Address) -> Option<Swap> {
        self.trades.swap(input, matches!(self.own, Own::Hylo(_)))
    }

    /// **What a swap of `q` is priced on**, in the contract's order: zero,
    /// the mint, what stops the program, what the accounts say.
    fn meet(&self, q: &Query<'_>) -> Result<Met, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let swap = self.swap(&q.input).ok_or(Refusal::NotThePool)?;
        let read = match self.worked.at(q.accounts) {
            Some(read) => read.clone()?,
            None => self.read(q.accounts)?,
        };
        if read.stopped {
            return Err(Refusal::Inactive(STOPPED));
        }
        let paused = match &self.own {
            Own::Usdc(usdc) => usdc.paused,
            _ => self.terms().is_some_and(|terms| terms.paused),
        };
        if paused {
            return Err(Refusal::Inactive(PAUSED));
        }
        match (swap, &self.own) {
            (Swap::MintUsdc | Swap::RedeemUsdc, Own::Usdc(usdc)) => {
                let price = lasting(read.price, q.clock, usdc.stands, usdc.widest)?;
                if price.price.abs_diff(price::ONE) > usdc.off {
                    return Err(Refusal::Inactive(OFF_PAR));
                }
                let left = read.holds.saturating_sub(usdc.reserve);
                Ok(match swap {
                    Swap::MintUsdc => Met::Straight {
                        fee: usdc.fee.mint,
                        pays: u64::MAX - usdc.stable,
                    },
                    _ => Met::Straight {
                        fee: usdc.fee.redeem,
                        pays: left.min(usdc.stable),
                    },
                })
            }
            (Swap::Pair(of, way), Own::Pair(pair)) => {
                let price = read.price.filter(|price| price.feed == pair.feed);
                self.books(way, of, &pair.terms, &read, price, q.clock)
            }
            (Swap::Staked(of, way), Own::Hylo(hylo)) => {
                if [hylo.counted, read.worth.1] != [q.clock.epoch; 2] {
                    return Err(Refusal::Inactive(NOT_COUNTED));
                }
                self.books(way, of, &hylo.terms, &read, read.price, q.clock)
            }
            _ => Err(Refusal::NotThePool),
        }
    }

    /// A swap that is priced on what backs hyUSD.
    fn books(
        &self,
        way: Way,
        of: &Backing,
        terms: &Terms,
        read: &Read,
        price: Option<Price>,
        clock: &Clock,
    ) -> Result<Met, Refusal> {
        if terms.harvested != clock.epoch {
            return Err(Refusal::Inactive(NOT_HARVESTED));
        }
        if way != Way::RedeemStable && terms.owed != 0 {
            return Err(Refusal::Inactive(OWES));
        }
        // hyUSD against what backs it takes a price of a fourth of the time.
        let stands = match way {
            Way::MintStable | Way::RedeemStable => terms.stands.div_ceil(4),
            Way::MintLever | Way::RedeemLever => terms.stands,
        };
        let price = lasting(price, clock, stands, terms.widest)?;
        const PAST: Refusal = Refusal::Degenerate("the pair's numbers do not add up");
        let scale = 10u64.pow(u32::from(9u8.saturating_sub(of.decimals)));
        // A pair of its own counts all that is held by it.
        let backs = match &self.own {
            Own::Hylo(hylo) => hylo.sol,
            _ => read.holds.checked_mul(scale).ok_or(PAST)?,
        };
        let books = Books {
            backs,
            low: price.price.checked_sub(price.either_side).ok_or(PAST)?,
            high: price.price.checked_add(price.either_side).ok_or(PAST)?,
            stable: terms.stable,
            lever: read.lever,
            threshold: terms.threshold,
            fees: terms.fees,
            floor: terms.floor,
            cap: terms.cap,
        };
        if !books.runs(way).ok_or(PAST)? {
            return Err(Refusal::Inactive(NOT_THAT_WAY));
        }
        let volume = match way {
            Way::MintStable | Way::MintLever => terms.minted,
            Way::RedeemStable | Way::RedeemLever => terms.redeemed,
        };
        let traded = match terms.epoch < clock.epoch {
            true => 0,
            false => volume.traded,
        };
        Ok(Met::Books {
            way,
            books,
            unit: Unit {
                scale,
                worth: read.worth.0,
                holds: read.holds,
            },
            left: volume.limit.saturating_sub(traded),
        })
    }
}

/// **The seconds a price must still stand** for a quote on it: about what a
/// swap takes to land. Pyth's prices here are posted every five seconds and
/// hyUSD takes one for three, so more would refuse swaps that land.
const LANDS: i64 = 1;

/// The price, where the program takes it now and still will when the swap
/// lands ([`LANDS`]).
fn lasting(
    price: Option<Price>,
    clock: &Clock,
    stands: u64,
    widest: u64,
) -> Result<Price, Refusal> {
    let at = |price: &Price, now| price.taken(now, clock.slot, stands, widest);
    let price = price
        .filter(|price| at(price, clock.unix_timestamp))
        .ok_or(Refusal::Inactive(NO_PRICE))?;
    match at(&price, clock.unix_timestamp.saturating_add(LANDS)) {
        true => Ok(price),
        false => Err(Refusal::Inactive(PRICE_ENDS)),
    }
}

impl Pool for HyloPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        let [base, quote] = self.trades.named().mints.map(|mint| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            native: false,
        });
        Pair { base, quote }
    }

    /// What stops the program, Pyth's price, the leveraged token's mint, what
    /// a staked SOL is worth, and what the program holds.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let mut reads = Vec::with_capacity(6);
        reads.extend((self.key != HYLO).then_some(HYLO));
        reads.push(self.oracle());
        reads.extend(self.trades.backing().map(|of| of.lever));
        reads.extend(self.valued().map(|of| of.account));
        reads.push(self.vault());
        reads
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let met = self.meet(q)?;
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        let filled = met.filled(q.amount).ok_or(Refusal::NoDepth)?;
        Ok(Quoted {
            amount: filled.out,
            fee_amount: filled.fee,
            fee_mint: self.fee_mint(&q.input),
            walk_steps: None,
        })
    }

    /// Refused as a quote is for what stops the pair, never for the amount or
    /// the mode.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let rate = self.meet(q)?.rate();
        rate.and_then(|rate| rate.at_spot(q.amount, q.mode == Mode::ExactIn))
            .ok_or(Refusal::NoDepth)
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(HyloPool::at(self.key, self.at, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>))
    }

    /// All a quote reads: a mint's supply is of it.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out_with_supply(accounts, |accounts| self.read(accounts));
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        const NOT_THE_PAIR: Decline = Decline::Layout("the mints are not the pool's");
        let swap = self.swap(&req.input).ok_or(NOT_THE_PAIR)?;
        if req.input == req.output || !self.trades.named().mints.contains(&req.output) {
            return Err(NOT_THE_PAIR);
        }
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        if req.recipient != req.trader {
            return Err(Decline::Recipient(
                "the program pays the trader's own account",
            ));
        }
        let account = |owner: &Address, mint: &Address| {
            pda::ata(owner, &TOKEN_PROGRAM, mint)
                .ok_or(Decline::Layout("an address of the swap cannot be derived"))
        };
        let source = account(&req.trader, &req.input)?;
        let destination = account(&req.recipient, &req.output)?;
        let ends = Ends {
            trader: req.trader,
            source,
            destination,
            oracle: self.oracle(),
        };
        let needs = |address, owner, mint| TokenAccount {
            address,
            owner,
            mint,
            token_program: TOKEN_PROGRAM,
        };
        let pays = needs(source, req.trader, req.input);
        let paid = needs(destination, req.recipient, req.output);
        Ok(Leg {
            swap: trade::swap(
                &swap,
                &ends,
                req.amount_in,
                req.min_out(),
                decimals(&req.output),
            ),
            amount_in_at: Some(trade::AMOUNT_AT),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: vec![pays, paid],
            // A swap creates nothing and extends nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_UNITS,
        })
    }
}

impl HyloPool {
    /// The token a fee is taken in: what backs hyUSD, or hyUSD.
    fn fee_mint(&self, input: &Address) -> Address {
        match self.trades {
            Trades::Stable(of) | Trades::Lever(of) => of.mint,
            Trades::Usdc => *input,
        }
    }
}

/// The decimals of a token the program pays: six for those it mints and
/// USDC.
fn decimals(mint: &Address) -> u8 {
    let mut backings = std::iter::once(&STAKED).chain(&program::PAIRS);
    match *mint {
        HYUSD | XSOL | usdc::MINT => 6,
        _ => backings
            .find(|backing| backing.mint == *mint)
            .map_or(6, |backing| backing.decimals),
    }
}
