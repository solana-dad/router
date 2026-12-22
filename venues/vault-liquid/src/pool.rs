//! **A market, opened**: a token's entry in the pool, and the addresses the
//! two make. A quote reads the pool, the stake pool behind the token, the
//! count of the pool's tokens and what it holds of this one, once for a
//! state that stands ([`Pool::work_out`]); a leg reads the pool for the
//! accounts it names.

use std::sync::Arc;

use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::mint::token_program_of;
use dad_token::{account as token_account, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{Entry, Inventory, PoolState, Stake};
use crate::price::{self, Rate, Way};
use crate::program::{inventory, PROGRAM};
use crate::{trade, INFO};

/// **What a swap is declared at**: a fifth over the most the bench measured
/// on every recorded market at every size, 57,887 units for a sale and
/// 84,205 for a purchase, whose program opens an account of wrapped SOL and
/// closes it.
const SALE_COMPUTE_UNITS: u32 = 70_000;
const PURCHASE_COMPUTE_UNITS: u32 = 102_000;

/// The epochs a halt stands for.
const HALT_EPOCHS: u64 = 5;
/// A token's worth may drift by hundred-thousandths of it.
const PARTS: u128 = 100_000;

/// A market, opened.
#[derive(Debug, Clone)]
pub struct Market {
    key: Address,
    entry: Entry,
    /// The pool's accounts of the token and of wrapped SOL, and the count
    /// of its tokens.
    holding: Address,
    buffer: Address,
    inventory: Address,
    worked: Worked<Result<Read, Refusal>>,
}

/// What a quote reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Read {
    pool: PoolState,
    stake: Stake,
    counted: Inventory,
    held: u64,
}

fn owned(accounts: &dyn Accounts, key: &Address) -> Result<Arc<[u8]>, Refusal> {
    Ok(accounts.owned(key, &PROGRAM)?.data)
}

impl Market {
    /// **The market at `key`, from what `accounts` hold of it**: its own
    /// account and the token's mint. What [`dad_venue::Venue::open`]
    /// opens, as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<Market, Refusal> {
        Market::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        before: Option<&Market>,
    ) -> Result<Market, Refusal> {
        // Only an account the venue's program owns is opened.
        let entry = Entry::decode(&owned(accounts, &key)?)
            .ok_or(Refusal::Degenerate("the account is not a token's entry"))?;
        if entry.mint == WRAPPED_SOL_MINT {
            return Err(Refusal::Degenerate("the market's two mints are one"));
        }
        // Its pool and its mint are written once.
        if let Some(before) = before
            .filter(|before| (before.entry.pool, before.entry.mint) == (entry.pool, entry.mint))
        {
            return Ok(Market {
                entry,
                worked: Worked::NONE,
                ..before.clone()
            });
        }
        if token_program_of(accounts, &entry.mint)? != TOKEN_PROGRAM {
            return Err(Refusal::Unsupported("a mint of another token program"));
        }
        let of_pool = |mint| pda::ata(&entry.pool, &TOKEN_PROGRAM, mint);
        let addresses = of_pool(&entry.mint)
            .zip(of_pool(&WRAPPED_SOL_MINT))
            .zip(inventory(&entry.pool));
        let ((holding, buffer), inventory) = addresses.ok_or(Refusal::Degenerate(
            "an address of the pool cannot be derived",
        ))?;
        Ok(Market {
            key,
            entry,
            holding,
            buffer,
            inventory,
            worked: Worked::NONE,
        })
    }

    /// The market's account, as it was opened.
    pub fn entry(&self) -> &Entry {
        &self.entry
    }

    fn pool(&self, accounts: &dyn Accounts) -> Result<PoolState, Refusal> {
        PoolState::decode(&owned(accounts, &self.entry.pool)?)
            .ok_or(Refusal::Degenerate("the entry's pool is not one"))
    }

    fn read(&self, accounts: &dyn Accounts) -> Result<Read, Refusal> {
        let entry = &self.entry;
        let pool = self.pool(accounts)?;
        let stake = accounts.owned(&entry.stake_pool, &entry.stake_program)?;
        let stake = Stake::decode(&stake.data)
            .filter(|stake| stake.mint == entry.mint)
            .ok_or(Refusal::Degenerate("the token's stake pool is not one"))?;
        let counted = Inventory::decode(&owned(accounts, &self.inventory)?)
            .ok_or(Refusal::Degenerate("the count of the tokens is not one"))?;
        let holding = accounts.owned(&self.holding, &TOKEN_PROGRAM)?;
        let holding = token_account::decode(&holding.data, &TOKEN_PROGRAM)
            .filter(|holding| holding.mint == entry.mint)
            .ok_or(Refusal::Degenerate("the pool's account is not the token's"))?;
        if holding.frozen {
            return Err(Refusal::Inactive("the pool's account is frozen"));
        }
        Ok(Read {
            pool,
            stake,
            counted,
            held: holding.amount,
        })
    }

    fn way(&self, input: &Address) -> Result<Way, Refusal> {
        if *input == self.entry.mint {
            Ok(Way::Sale)
        } else if *input == WRAPPED_SOL_MINT {
            Ok(Way::Purchase)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// **The rate of the market at `clock`**, or what stops it.
    fn rate(&self, read: &Read, clock: &Clock) -> Result<Rate, Refusal> {
        let Read {
            pool,
            stake,
            counted,
            ..
        } = read;
        if pool
            .halted
            .is_some_and(|epoch| clock.epoch.saturating_sub(epoch) < HALT_EPOCHS)
        {
            return Err(Refusal::Inactive("the pool is halted"));
        }
        let gone = price::gone(clock.slot, clock.epoch);
        let until = u128::from(u64::MAX) * u128::from(pool.trades_until) / 100;
        if pool.trades_until > 100 || u128::from(gone) >= until {
            return Err(Refusal::Inactive("the pool trades no more this epoch"));
        }
        if counted.counting || counted.epoch != clock.epoch {
            return Err(Refusal::Inactive("the pool's tokens are not counted"));
        }
        if stake.epoch < clock.epoch {
            return Err(Refusal::Inactive("the stake is not counted this epoch"));
        }
        let drift = self.entry.recorded.is_some_and(|last| {
            let far = u128::from(stake.rate().abs_diff(last)) * PARTS;
            last != 0 && far > u128::from(last) * u128::from(pool.drift_max)
        });
        if drift {
            return Err(Refusal::Inactive("the token's worth moved too far"));
        }
        if stake.lamports == 0 {
            return Err(Refusal::Inactive("the stake is worth nothing"));
        }
        Ok(Rate::new(pool, stake, gone))
    }

    /// **What a swap of `q` meets**, in the contract's order: zero, the
    /// mint, the market's state, its accounts, its rate.
    fn meet(&self, q: &Query<'_>) -> Result<(Way, Read, Rate), Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let way = self.way(&q.input)?;
        if !self.entry.enabled {
            return Err(Refusal::Inactive("the pool does not trade the token"));
        }
        let read = match self.worked.at(q.accounts) {
            Some(read) => read.clone()?,
            None => self.read(q.accounts)?,
        };
        let rate = self.rate(&read, q.clock)?;
        Ok((way, read, rate))
    }
}

const fn side(mint: Address) -> Side {
    Side {
        mint,
        token_program: TOKEN_PROGRAM,
        native: false,
    }
}

impl Pool for Market {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    /// The program syncs the account it pays SOL into.
    fn syncs_output(&self, output: &Address) -> bool {
        *output == WRAPPED_SOL_MINT
    }

    fn pair(&self) -> Pair {
        Pair {
            base: side(self.entry.mint),
            quote: side(WRAPPED_SOL_MINT),
        }
    }

    /// The pool, the stake pool behind the token, the count of the pool's
    /// tokens and what it holds of this one.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        vec![
            self.entry.pool,
            self.entry.stake_pool,
            self.inventory,
            self.holding,
        ]
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let (way, read, rate) = self.meet(q)?;
        let filled = match (way, q.mode) {
            // Within the pool's SOL; a sale that pays nothing runs.
            (Way::Sale, Mode::ExactIn) => rate.sold(q.amount).filter(|sold| sold.lamports != 0),
            (Way::Purchase, Mode::ExactOut) => rate.bought(q.amount).filter(|taken| {
                q.amount <= read.held && taken.lamports >= read.pool.least_purchase
            }),
            (Way::Sale, Mode::ExactOut) => {
                return Err(Refusal::Unsupported("the venue pins no SOL paid"));
            }
            (Way::Purchase, Mode::ExactIn) => {
                return Err(Refusal::Unsupported("the venue pins what a purchase pays"));
            }
        };
        let filled = filled.ok_or(Refusal::NoDepth)?;
        Ok(Quoted {
            amount: filled.lamports,
            fee_amount: filled.fee,
            fee_mint: WRAPPED_SOL_MINT,
            walk_steps: None,
        })
    }

    /// Refused as a quote is for the market's state, never for the amount
    /// or the mode: `no_depth` where the pool has nothing to give that way.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let (way, read, rate) = self.meet(q)?;
        let gives = match way {
            Way::Sale => read.pool.sol,
            Way::Purchase => read.held,
        };
        if gives == 0 {
            return Err(Refusal::NoDepth);
        }
        rate.at_spot(way, q.amount, q.mode == Mode::ExactIn)
            .ok_or(Refusal::NoDepth)
    }

    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        self.meet(q).map_or(0, |(way, _, rate)| {
            rate.beats_spot_by(way, q.mode == Mode::ExactIn)
        })
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            Market::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The four accounts a quote reads, decoded; the rate is the clock's.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.read(accounts));
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let entry = &self.entry;
        let way = if req.input == entry.mint && req.output == WRAPPED_SOL_MINT {
            Way::Sale
        } else if req.input == WRAPPED_SOL_MINT && req.output == entry.mint {
            Way::Purchase
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        let (tokens, limit, units) = match (way, req.mode) {
            (Way::Sale, Mode::ExactIn) => (req.amount_in, req.min_out(), SALE_COMPUTE_UNITS),
            (Way::Purchase, Mode::ExactOut) => {
                (req.amount_out, req.max_in(), PURCHASE_COMPUTE_UNITS)
            }
            (Way::Sale, Mode::ExactOut) => {
                return Err(Decline::ExactOutShape("the venue pins no SOL paid"));
            }
            (Way::Purchase, Mode::ExactIn) => {
                return Err(Decline::Layout("the venue pins what a purchase pays"));
            }
        };
        let pool = self.pool(accounts)?;
        let account = |owner: &Address, mint: &Address| {
            pda::ata(owner, &TOKEN_PROGRAM, mint)
                .ok_or(Decline::Layout("an address of the swap cannot be derived"))
        };
        let source = account(&req.trader, &req.input)?;
        let destination = account(&req.recipient, &req.output)?;
        let swap = trade::swap(
            &trade::Accounts {
                entry: self.key,
                pool: entry.pool,
                mint: entry.mint,
                stake_pool: entry.stake_pool,
                holding: self.holding,
                sol_vault: pool.sol_vault,
                inventory: self.inventory,
                buffer: self.buffer,
                fee_account: pool.fee_account,
                trader: req.trader,
                source,
                destination,
            },
            way,
            tokens,
            limit,
        );
        let needed = [
            (source, req.trader, req.input),
            (destination, req.recipient, req.output),
        ]
        .map(|(address, owner, mint)| TokenAccount {
            address,
            owner,
            mint,
            token_program: TOKEN_PROGRAM,
        });
        Ok(Leg {
            swap,
            amount_in_at: (way == Way::Sale).then_some(trade::TOKENS_AT),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: needed.to_vec(),
            // What a purchase opens it closes, its rent back where it came
            // from.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: units,
        })
    }
}
