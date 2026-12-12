//! **A pool, opened**: what its account said when it was written. A quote
//! reads the pool's config, the feed of SOL's price, the coin's mint and
//! the vault the swap pays out of, once for a state that stands
//! ([`Pool::work_out`]); a leg reads the coin's mint and the
//! trader's token account of the coin, for what it declares its swap
//! burns, and derives the wallets' two token accounts.

use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::{account as token_account, mint as token_mint, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Direction, Held, Info, Leg, LegReq, Mode, Pair, Pool, Query,
    Quoted, Refusal, Side, TokenAccount, Walk, Worked,
};

use dad_token::fee::TransferFeeConfig;

use crate::accounts::{FeeGroups, FeeSide, FeedAnswer, PoolKind, PoolState, ProtocolConfig};
use crate::compute::{self, Coin};
use crate::price::{self, MarketCap, Swap, Terms, BPS, MOST_DECIMALS};
use crate::program::{instruction, FEED_PROGRAM, PROGRAM, SOL_USD_FEED};
use crate::trade;
use crate::INFO;

/// The versions of a config the module was proved on, which a pool states:
/// the program signs for a pool's vaults with it.
const VERSIONS: std::ops::RangeInclusive<u8> = 1..=3;

const NOT_A_POOL: Refusal = Refusal::Degenerate("the account is not a pool");
const NO_SUCH_KIND: Refusal =
    Refusal::Degenerate("a pool of a kind the program does not have: it fails every swap");
const SWAPS_DISABLED: &str = "the pool's swaps are disabled";
const NOT_OPEN_YET: &str = "the pool is not open yet";
const ITS_FIRST_SLOT: &str = "the pool trades from the slot after the one it was created in";
const NO_PRICE: &str = "the feed's latest price of SOL is not above zero";
const ALL_IN_FEES: Refusal =
    Refusal::Degenerate("the fees at this market cap are the whole of a swap or more");

/// A pool, opened.
///
/// # What a pool keeps across its states
///
/// Nothing derived: a pool's account names its config, its vaults and its
/// mints, and the feed and the programs are constants. A pool opened
/// again ([`Pool::reopen`]) is the pool opened from what the accounts hold
/// now, and neither derives an address.
#[derive(Debug, Clone)]
pub struct HeavenPool {
    key: Address,
    state: PoolState,
    kind: PoolKind,
    side: FeeSide,
    groups: FeeGroups,
    base: Side,
    quote: Side,
    /// What a buy reads and what a sale does, each as it is refused, where
    /// the caller's accounts stand.
    worked: Worked<Box<[Result<Read, Refusal>; 2]>>,
}

/// What a swap reads besides the pool, as the caller holds it.
#[derive(Debug, Clone)]
struct Read {
    /// What the config's pools have not lent out.
    unstaked_sol: u64,
    /// The terms, but for what the coin withholds.
    terms: Terms,
    /// What the coin withholds of a transfer, by epoch.
    withholds: Option<TransferFeeConfig>,
    /// The balance of the vault the swap pays out of.
    paying: u64,
}

impl Read {
    /// The terms at `epoch`.
    fn at(mut self, epoch: u64) -> Read {
        self.terms.withheld = self.withholds.map(|fee| *fee.active(epoch));
        self
    }
}

/// The type of the mint's extension that withholds a part of a transfer.
const TRANSFER_FEE_CONFIG: u16 = 1;
/// The latest type of extension the program's own reader of a mint knows
/// (`ConfidentialMintBurn`): it stops at a later one, and reads nothing
/// past it.
const KNOWN_TO_THE_PROGRAM: u16 = 24;

impl HeavenPool {
    /// **The pool at `key`, from what `accounts` hold of it**: its own
    /// account alone. What [`dad_venue::Venue::open`] opens, as its own
    /// type, for a caller that asks it what the contract does not.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<HeavenPool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data).ok_or(NOT_A_POOL)?;
        let kind = PoolKind::of(state.kind).ok_or(NO_SUCH_KIND)?;
        let side = FeeSide::of(state.fee_side).ok_or(Refusal::Unsupported(
            "a pool whose fees are taken on a side the module was not proved on",
        ))?;
        let groups = FeeGroups::of(state.fee_groups).ok_or(Refusal::Unsupported(
            "a pool charged by groups of fees the module was not proved on",
        ))?;
        if !VERSIONS.contains(&state.version) {
            return Err(Refusal::Unsupported(
                "a pool of a config version the module was not proved on",
            ));
        }
        // The program creates a pool of a coin against wrapped SOL only.
        if state.quote_mint != WRAPPED_SOL_MINT || state.quote_token_program != TOKEN_PROGRAM {
            return Err(Refusal::Degenerate("the pool is not quoted in SOL"));
        }
        if state.base_mint == state.quote_mint {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        if state.base_token_program != TOKEN_PROGRAM
            && state.base_token_program != TOKEN_2022_PROGRAM
        {
            return Err(Refusal::Degenerate(
                "the coin's token program is not a token program",
            ));
        }
        // Ten to a power past a u64, or a division by nothing: the program
        // fails every swap of such a pool.
        if state.base_decimals > MOST_DECIMALS || state.quote_decimals > MOST_DECIMALS {
            return Err(Refusal::Degenerate(
                "the pool's decimals are past what the program raises ten to",
            ));
        }
        if state.divisor == 0 {
            return Err(Refusal::Degenerate(
                "the pool holds a zero the program divides by",
            ));
        }
        Ok(HeavenPool {
            key,
            state,
            kind,
            side,
            groups,
            base: Side {
                mint: state.base_mint,
                token_program: state.base_token_program,
                native: false,
            },
            quote: Side {
                mint: state.quote_mint,
                token_program: state.quote_token_program,
                // A token account of wrapped SOL, not the wallet's lamports.
                native: false,
            },
            worked: Worked::NONE,
        })
    }

    /// The pool's kind: standard or Pro.
    pub const fn kind(&self) -> PoolKind {
        self.kind
    }

    /// The side the pool's fees are taken on.
    pub const fn fee_side(&self) -> FeeSide {
        self.side
    }

    /// Whose groups of fees the pool is charged.
    pub const fn fee_groups(&self) -> FeeGroups {
        self.groups
    }

    /// The pool's account as it was decoded.
    pub const fn state(&self) -> &PoolState {
        &self.state
    }

    fn direction(&self, input: &Address) -> Result<Direction, Refusal> {
        if *input == self.quote.mint {
            Ok(Direction::Buy)
        } else if *input == self.base.mint {
            Ok(Direction::Sell)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// Whether the pool swaps at `clock`: its swaps are enabled, it is
    /// open, and, for a standard pool, the slot is not the one it was
    /// created in. The program reads the clock's seconds unsigned.
    fn trades_at(&self, clock: &Clock) -> Result<(), Refusal> {
        if self.state.swaps_enabled == 0 {
            return Err(Refusal::Inactive(SWAPS_DISABLED));
        }
        if clock.unix_timestamp.cast_unsigned() < self.state.open_time {
            return Err(Refusal::Inactive(NOT_OPEN_YET));
        }
        // A standard pool alone: the program trades a Pro pool in the
        // slot it was created in.
        if self.kind == PoolKind::Standard && clock.slot == self.state.created_slot {
            return Err(Refusal::Inactive(ITS_FIRST_SLOT));
        }
        Ok(())
    }

    /// The vault the swap pays out of: the coin's on a buy, SOL's on a
    /// sale.
    fn paying_vault(&self, buy: bool) -> (Address, &Side) {
        if buy {
            (self.state.base_vault, &self.base)
        } else {
            (self.state.quote_vault, &self.quote)
        }
    }

    /// **What a swap of this pool reads besides it, and the terms it is
    /// charged on**, for a swap that buys (`buy`) or sells at `epoch`, as
    /// it was worked out or as it reads.
    fn read(&self, accounts: &dyn Accounts, buy: bool, epoch: u64) -> Result<Read, Refusal> {
        let read = match self.worked.at(accounts) {
            Some(ways) => ways[usize::from(!buy)].clone()?,
            None => self.reading(accounts, buy)?,
        };
        Ok(read.at(epoch))
    }

    /// The same at no epoch, in a quote's order: the config, the coin's
    /// mint, the feed, the vault the swap pays out of.
    fn reading(&self, accounts: &dyn Accounts, buy: bool) -> Result<Read, Refusal> {
        let config = accounts.owned(&self.state.config, &PROGRAM)?;
        let config = ProtocolConfig::decode(&config.data)
            .ok_or(Refusal::Degenerate("the pool's config does not read"))?;
        // A config that caps what a wallet holds limits a buy by what the
        // wallet that receives holds already, which no quote reads.
        if buy && self.kind == PoolKind::Standard && config.wallet_cap != u64::MAX {
            return Err(Refusal::Unsupported(
                "a config that caps what a wallet holds of a coin",
            ));
        }
        let (supply, withholds) = self.coin_moves(accounts)?;
        let feed = accounts.owned(&SOL_USD_FEED, &FEED_PROGRAM)?;
        let feed = FeedAnswer::decode(&feed.data).ok_or(Refusal::Degenerate(
            "the feed of SOL's price does not answer",
        ))?;
        if feed.answer <= 0 {
            return Err(Refusal::Inactive(NO_PRICE));
        }
        let dollars = MarketCap {
            quote_reserve: self.state.quote_reserve,
            base_reserve: self.state.base_reserve,
            supply,
            answer: feed.answer,
            quote_decimals: self.state.quote_decimals,
            base_decimals: self.state.base_decimals,
            feed_decimals: feed.decimals,
        }
        .dollars()
        .ok_or(Refusal::Degenerate(
            "the feed's decimals are past what the program raises ten to",
        ))?;
        let groups = match self.groups {
            FeeGroups::Config => &config.fees,
            FeeGroups::Own => &self.state.own_fees,
        };
        // In the coin, the program counts the market cap as nothing: each
        // group charges its first counted tier.
        let in_coin = self.side == FeeSide::Coin;
        let rates = price::rates(groups, if in_coin { 0 } else { dollars }, buy)?;
        if rates.total() >= BPS {
            return Err(ALL_IN_FEES);
        }
        let terms = Terms {
            rates,
            in_coin,
            withheld: None,
        };
        let (vault, side) = self.paying_vault(buy);
        let account = accounts.owned(&vault, &side.token_program)?;
        let account = token_account::decode(&account.data, &side.token_program).ok_or(
            Refusal::Degenerate("a vault of the pool is not a token account"),
        )?;
        if account.mint != side.mint {
            return Err(Refusal::Degenerate(
                "a vault of the pool is of another mint",
            ));
        }
        if account.frozen {
            return Err(Refusal::Inactive("a vault of the pool is frozen"));
        }
        Ok(Read {
            unstaked_sol: config.unstaked_sol,
            terms,
            withholds,
            paying: account.amount,
        })
    }

    /// **The coin's supply, where its transfers move as the program moves
    /// them, and what a transfer of it withholds from the trader**, by
    /// epoch. A coin under Token-2022 that its issuer has paused does
    /// not trade; one that calls a program on transfer, or does not
    /// transfer, is not priced. One that withholds a part of a transfer:
    ///
    /// - on a standard pool, is priced only where the pool's config may
    ///   take the withheld part back, which the program does on every
    ///   swap: the trader gives and receives the whole of it;
    /// - on a Pro pool, whoever may take it back, is priced through what
    ///   it withholds: the program takes back nothing;
    /// - on either, is not priced where an extension the program's own
    ///   reader of the mint does not know comes before the fee: the
    ///   program then reads no fee, and swaps as if nothing were withheld
    ///   while the token program withholds.
    fn coin_moves(
        &self,
        accounts: &dyn Accounts,
    ) -> Result<(u64, Option<TransferFeeConfig>), Refusal> {
        let mint = accounts.owned(&self.base.mint, &self.base.token_program)?;
        let supply = token_mint::supply(&mint.data)?;
        if self.base.token_program != TOKEN_2022_PROGRAM {
            return Ok((supply, None));
        }
        let guards = token_mint::transfer_guards(&mint.data)?;
        if guards.paused {
            return Err(Refusal::Inactive("the coin is paused"));
        }
        if guards.blocks_transfer() {
            return Err(Refusal::Unsupported(
                "the coin calls a program on transfer, or does not transfer",
            ));
        }
        let Some(fee) = token_mint::transfer_fee_config(&mint.data)? else {
            return Ok((supply, None));
        };
        let authority = fee_authority(&mint.data)?;
        match self.kind {
            PoolKind::Standard if authority != Some(self.state.config) => Err(Refusal::Unsupported(
                "the coin withholds a part of a transfer that the pool's config cannot take back",
            )),
            PoolKind::Standard => Ok((supply, None)),
            PoolKind::Pro => Ok((supply, Some(fee))),
        }
    }

    /// **The swap of a query, priced whole**: what the trader receives,
    /// the fee, and what the curve moves.
    fn priced(&self, q: &Query<'_>) -> Result<Swap, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let buy = self.direction(&q.input)? == Direction::Buy;
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported(
                "Heaven has no instruction that pins a swap's output",
            ));
        }
        self.trades_at(q.clock)?;
        let read = self.read(q.accounts, buy, q.clock.epoch)?;
        let (base, quote) = (self.state.base_reserve, self.state.quote_reserve);
        // A reserve of nothing has no price: the program would pay the
        // whole of the other for a buy into it, on a pool no chain has.
        if base == 0 || quote == 0 {
            return Err(Refusal::NoDepth);
        }
        let swap = if buy {
            price::buy(q.amount, base, quote, &read.terms)
        } else {
            price::sell(q.amount, base, quote, &read.terms)
        }
        .ok_or(Refusal::NoDepth)?;
        // What pays out must be there: the coin in its vault, and SOL both
        // in its vault and in what the config's pools have not lent out.
        let covered = if buy {
            read.unstaked_sol.checked_add(swap.sol_on_curve).is_some()
        } else {
            swap.sol_on_curve <= read.unstaked_sol
        };
        if swap.output == 0 || swap.from_vault > read.paying || !covered {
            return Err(Refusal::NoDepth);
        }
        Ok(swap)
    }

    /// **The swap a quote prices, whole**: what the trader receives, what
    /// the venue charged, and the SOL that enters or leaves the curve.
    pub fn swap(&self, q: &Query<'_>) -> Result<Swap, Refusal> {
        self.priced(q)
    }

    /// The spot answer of a query ([`Pool::at_spot`]), and what it read.
    fn spot(&self, q: &Query<'_>) -> Result<(u64, Read), Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let buy = self.direction(&q.input)? == Direction::Buy;
        self.trades_at(q.clock)?;
        let read = self.read(q.accounts, buy, q.clock.epoch)?;
        let terms = &read.terms;
        let at_rate = |amount: u64, exact_in: bool| {
            price::at_spot(
                amount,
                self.state.base_reserve,
                self.state.quote_reserve,
                &terms.rates,
                buy,
                exact_in,
            )
            .ok_or(Refusal::NoDepth)
        };
        // What a Pro pool's coin withholds, at the amount each side really
        // moves: a buy's coin on its way out, a sale's on its way in. A
        // coin of which no transfer leaves anything trades nothing.
        let left = |amount: u64| terms.left(amount).unwrap_or(0);
        let sent_for = |left: u64| match &terms.withheld {
            Some(fee) => fee.pre_fee_amount(left),
            None => Some(left),
        };
        if left(u64::MAX) == 0 {
            return Err(Refusal::NoDepth);
        }
        let answer = match (q.mode, buy) {
            (Mode::ExactIn, true) => {
                let sent = at_rate(q.amount, true)?;
                if sent == u64::MAX {
                    sent
                } else {
                    left(sent)
                }
            }
            (Mode::ExactIn, false) => at_rate(left(q.amount), true)?,
            (Mode::ExactOut, true) => match sent_for(q.amount) {
                Some(sent) => at_rate(sent, false)?,
                None => at_rate(q.amount, false).map(|_| u64::MAX)?,
            },
            (Mode::ExactOut, false) => {
                let takes = at_rate(q.amount, false)?;
                sent_for(takes).unwrap_or(u64::MAX)
            }
        };
        Ok((answer, read))
    }
}

/// **The authority that may take back what a mint withholds**, from its
/// `TransferFeeConfig`, the second of its two keys, as the program reads
/// it: `unsupported` where an extension the program's reader does not
/// know comes first, and hides the fee from the program.
fn fee_authority(mint: &[u8]) -> Result<Option<Address>, Refusal> {
    let mut known = true;
    for extension in token_mint::extensions(mint)? {
        let (kind, value) = extension?;
        if kind == TRANSFER_FEE_CONFIG {
            if !known {
                return Err(Refusal::Unsupported(
                    "the coin's extensions hide its transfer fee from the program's reading",
                ));
            }
            return Ok(value
                .get(32..64)
                .and_then(|key| Address::try_from(key).ok()));
        }
        known &= kind <= KNOWN_TO_THE_PROGRAM;
    }
    Ok(None)
}

impl Pool for HeavenPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    /// The coin is the base, SOL the quote.
    fn pair(&self) -> Pair {
        Pair {
            base: self.base,
            quote: self.quote,
        }
    }

    /// The pool's config, the coin's mint, the feed, and the vault the
    /// swap pays out of: the coin's on a buy, SOL's on a sale.
    fn reads(&self, input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let buy = *input == self.quote.mint;
        vec![
            self.state.config,
            self.base.mint,
            SOL_USD_FEED,
            self.paying_vault(buy).0,
        ]
    }

    /// The fee stated is what the venue charged, on the side the pool
    /// takes it on: in SOL, of a buy's input before its curve and of a
    /// sale's curve after it; in the coin, of what a buy's curve gives and
    /// of what reaches the vault of a sale.
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        self.priced(q).map(|swap| Quoted {
            amount: swap.output,
            fee_amount: swap.fee,
            fee_mint: match self.side {
                FeeSide::Sol => WRAPPED_SOL_MINT,
                FeeSide::Coin => self.base.mint,
            },
            walk_steps: None,
        })
    }

    /// **What `q.amount` is worth at the pool's price before a swap moves
    /// it**: the ratio of the two reserves and the rates the swap is
    /// charged at this market cap, as a share of it ([`price::at_spot`]).
    ///
    /// The program rounds each group's fee down: a swap whose fee rounds
    /// to less than its rate is paid more than its share would give, and a
    /// small swap can be paid over the answer by what that rounding is
    /// worth, which the pool declares (`small_trade_bound`, below, and the
    /// crate's page). It reads what a quote of
    /// the same direction reads and is refused as a quote is for the
    /// pool's state; never for the amount but zero, nor for the mode.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.spot(q).map(|(answer, _)| answer)
    }

    /// **The small-trade bound** of the crate's page, at `q.amount` on the
    /// state held ([`price::small_trade_bound`]), read with the answer
    /// once: where the fees come off the side that enters, what their
    /// floors leave of what enters at this amount, at the rate; where
    /// they come off the side that leaves, under an atom of it for each
    /// group that charges. Nothing for an amount of the output: the
    /// program pins none. Nothing where there is no answer.
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        if q.mode == Mode::ExactOut {
            return 0;
        }
        let Ok((answer, read)) = self.spot(q) else {
            return 0;
        };
        let terms = &read.terms;
        let buy = q.input == self.quote.mint;
        let entering = if buy {
            q.amount
        } else {
            terms.left(q.amount).unwrap_or(0)
        };
        price::small_trade_bound(
            entering,
            answer,
            self.state.base_reserve,
            self.state.quote_reserve,
            terms,
            buy,
        )
    }

    /// The pool as its account is now ([`HeavenPool`]).
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(HeavenPool::at(self.key, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>))
    }

    /// What a buy reads and what a sale does: the rates of each are picked
    /// on the coin's supply.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out_with_supply(accounts, |accounts| {
            Box::new([true, false].map(|buy| self.reading(accounts, buy)))
        });
    }

    /// What it worked out of the two ways.
    fn prepared_bytes(&self) -> u64 {
        let ways = self
            .worked
            .value()
            .map(|ways| std::mem::size_of_val(&**ways));
        ways.unwrap_or(0) as u64
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let buy = if req.input == self.quote.mint && req.output == self.base.mint {
            true
        } else if req.input == self.base.mint && req.output == self.quote.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape(
                "Heaven has no instruction that pins a swap's output",
            ));
        }
        // A swap with no quote has no leg: on a pool whose swaps are
        // disabled, that is not open yet, or in its first slot.
        self.trades_at(clock)?;
        // The only addresses a leg derives: the wallets' two token
        // accounts. The program takes them whoever owns them.
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let (gives, receives) = if buy {
            (&self.quote, &self.base)
        } else {
            (&self.base, &self.quote)
        };
        let source =
            pda::ata(&req.trader, &gives.token_program, &gives.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &receives.token_program, &receives.mint).ok_or(no_address)?;
        let (base_account, quote_account) = if buy {
            (destination, source)
        } else {
            (source, destination)
        };
        let discriminator = match (self.kind, buy) {
            (PoolKind::Standard, true) => instruction::BUY,
            (PoolKind::Standard, false) => instruction::SELL,
            (PoolKind::Pro, true) => instruction::PRO_BUY,
            (PoolKind::Pro, false) => instruction::PRO_SELL,
        };
        // The limit is the request's own, zero included: the program takes
        // a minimum of zero.
        let swap = trade::swap(
            discriminator,
            &trade::Accounts {
                trader: req.trader,
                pool: self.key,
                config: self.state.config,
                base_mint: self.base.mint,
                quote_mint: self.quote.mint,
                base_token_program: self.base.token_program,
                quote_token_program: self.quote.token_program,
                base_vault: self.state.base_vault,
                quote_vault: self.state.quote_vault,
                base_account,
                quote_account,
            },
            req.amount_in,
            req.min_out(),
        );
        // What the leg declares: the swap of the pool's kind, the way it
        // goes, the coin's mint, and the trader's token account of the coin
        // as the caller holds it.
        let mint = accounts.owned(&self.base.mint, &self.base.token_program)?;
        let coin = Coin::of(&mint.data, self.base.token_program == TOKEN_2022_PROGRAM)
            .map_err(Refusal::from)?;
        let held = accounts.get(if buy { &destination } else { &source });
        let account_more = coin.account_extensions_more(match &held {
            Held::Present(account) => Some(Some(&account.data[..])),
            Held::Absent => Some(None),
            Held::NotHeld => None,
        });
        let needs = |address: Address, owner: Address, side: &Side| TokenAccount {
            address,
            owner,
            mint: side.mint,
            token_program: side.token_program,
        };
        Ok(Leg {
            swap,
            amount_in_at: Some(trade::AMOUNT_AT),
            source,
            destination,
            input_token_program: gives.token_program,
            output_token_program: receives.token_program,
            before: Vec::new(),
            token_accounts: vec![
                needs(source, req.trader, gives),
                needs(destination, req.recipient, receives),
            ],
            // The swap creates nothing: the program refuses a token
            // account that is not there, and the assembler creates both
            // before it.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: compute::units(self.kind, buy, &coin, account_more),
        })
    }
}
