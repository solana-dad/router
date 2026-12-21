//! **A pool, opened**: what its account said when it was written. A quote
//! reads what the market keeps of its two tokens and of its positions, and
//! prices them at the clock: interest runs by the second.

use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::mint::MintOf;
use dad_token::{mint as token_mint, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{PoolState, Position, Reserve};
use crate::price::{self, Asked, Priced};
use crate::program::{self, MARKET_PROGRAM, PROGRAM};
use crate::trade::{self, Token};
use crate::INFO;

/// What a swap is declared at: the most one burnt in the bench, on every
/// recorded pool and both ways, and a margin.
const SWAP_COMPUTE_UNITS: u32 = 260_000;

const NO_ADDRESS: Refusal = Refusal::Degenerate("an account of the pool has no address");
const NOT_ITS_OWN: Refusal = Refusal::Degenerate("not the pool's account at the market");

/// The addresses a pool has at the market for one of its tokens.
#[derive(Debug, Clone, Copy)]
struct Keys {
    reserve: Address,
    rate_model: Address,
    supplies: Address,
    owes: Address,
}

/// A pool, opened. The addresses it derives are kept across its states.
#[derive(Debug, Clone)]
pub struct JupLendPool {
    key: Address,
    state: PoolState,
    sides: [Side; 2],
    keys: Arc<[Keys; 2]>,
    /// What its quotes read, where the caller's accounts stand.
    worked: Worked<Result<Market, Refusal>>,
}

/// What a quote reads of the market.
#[derive(Debug, Clone)]
struct Market {
    reserves: [Reserve; 2],
    /// Of each token, the pool's position supplied and the one owed.
    positions: [[Option<Position>; 2]; 2],
}

/// The market at a query's second.
struct Now {
    market: Market,
    priced: Priced,
    /// What a unit of each token is worth, supplied and owed.
    units: [[u128; 2]; 2],
    now: u128,
}

impl JupLendPool {
    /// **The pool at `key`, from what `accounts` hold of it**: what
    /// [`dad_venue::Venue::open`] opens, as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<JupLendPool, Refusal> {
        JupLendPool::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        before: Option<&JupLendPool>,
    ) -> Result<JupLendPool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        let [a, b] = state.mints;
        if a == b {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        let keys = match before.filter(|before| before.state.mints == state.mints) {
            Some(before) => Arc::clone(&before.keys),
            None => {
                let of = |mint: &Address| {
                    Some(Keys {
                        reserve: program::reserve(mint)?,
                        rate_model: program::rate_model(mint)?,
                        supplies: program::supply_position(mint, &key)?,
                        owes: program::borrow_position(mint, &key)?,
                    })
                };
                Arc::new([of(&a).ok_or(NO_ADDRESS)?, of(&b).ok_or(NO_ADDRESS)?])
            }
        };
        let side = |mint: Address| -> Result<Side, Refusal> {
            Ok(Side {
                mint,
                token_program: token_mint::token_program_of(accounts, &mint)?,
                // Both sides are token accounts: SOL is traded wrapped.
                native: false,
            })
        };
        Ok(JupLendPool {
            key,
            sides: [side(a)?, side(b)?],
            state,
            keys,
            worked: Worked::NONE,
        })
    }

    /// The pool as its account had it.
    pub fn state(&self) -> &PoolState {
        &self.state
    }

    fn zero_for_one(&self, input: &Address) -> Result<bool, Refusal> {
        let [a, b] = &self.sides;
        if *input == a.mint {
            Ok(true)
        } else if *input == b.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// The side a swap gives, and the one it receives.
    fn ends(&self, zero_for_one: bool) -> (&Side, &Side) {
        let [a, b] = &self.sides;
        if zero_for_one {
            (a, b)
        } else {
            (b, a)
        }
    }

    /// Whether the pool swaps, and is of a kind this module prices.
    fn trades(&self) -> Result<(), Refusal> {
        if self.state.paused {
            return Err(Refusal::Inactive("the pool has its swaps turned off"));
        }
        if self.state.moves {
            return Err(Refusal::Unsupported(
                "the pool's center price is an oracle's, or its range is on its way to another",
            ));
        }
        if self.state.capped {
            return Err(Refusal::Unsupported(
                "the pool stops short of the market's whole use of a token",
            ));
        }
        if !(self.state.supplies || self.state.owes) {
            return Err(Refusal::NoDepth);
        }
        Ok(())
    }

    /// The pool's position at `key`, where it trades on that kind.
    fn position(
        &self,
        key: &Address,
        mint: &Address,
        trades: bool,
        decode: fn(&[u8]) -> Option<Position>,
        accounts: &dyn Accounts,
    ) -> Result<Option<Position>, Refusal> {
        if !trades {
            return Ok(None);
        }
        let account = accounts.owned(key, &MARKET_PROGRAM)?;
        decode(&account.data)
            .filter(|position| position.pool == self.key && position.mint == *mint)
            .map(Some)
            .ok_or(NOT_ITS_OWN)
    }

    /// One token at the market: what it keeps of it, and the pool's
    /// positions.
    fn token(
        &self,
        side: &Side,
        keys: &Keys,
        accounts: &dyn Accounts,
    ) -> Result<(Reserve, [Option<Position>; 2]), Refusal> {
        // The market counts what its vault is given: a mint that withholds a
        // part of a transfer would leave it short.
        if side.token_program != TOKEN_PROGRAM {
            let mint = accounts.owned(&side.mint, &side.token_program)?;
            if let Some(fee) = token_mint::movable_fee(&mint.data, MintOf::Pair)? {
                if fee.charges(None) {
                    return Err(Refusal::Unsupported(
                        "a mint of the pool withholds a transfer fee",
                    ));
                }
            }
        }
        let account = accounts.owned(&keys.reserve, &MARKET_PROGRAM)?;
        let reserve = Reserve::decode(&account.data)
            .filter(|reserve| reserve.mint == side.mint)
            .ok_or(NOT_ITS_OWN)?;
        let state = &self.state;
        let positions = [
            self.position(
                &keys.supplies,
                &side.mint,
                state.supplies,
                Position::supplied,
                accounts,
            )?,
            self.position(&keys.owes, &side.mint, state.owes, Position::owed, accounts)?,
        ];
        Ok((reserve, positions))
    }

    fn market(&self, accounts: &dyn Accounts) -> Result<Market, Refusal> {
        let ([a, b], [of_a, of_b]) = (&self.sides, &*self.keys);
        let (reserve_a, positions_a) = self.token(a, of_a, accounts)?;
        let (reserve_b, positions_b) = self.token(b, of_b, accounts)?;
        Ok(Market {
            reserves: [reserve_a, reserve_b],
            positions: [positions_a, positions_b],
        })
    }

    /// The market as a query finds it, priced at its clock.
    fn priced(&self, q: &Query<'_>) -> Result<Now, Refusal> {
        self.trades()?;
        let market = match self.worked.at(q.accounts) {
            Some(market) => market.clone()?,
            None => self.market(q.accounts)?,
        };
        let [a, b] = &market.reserves;
        // No swap runs before the second its accounts were written at: a
        // caller's clock behind them is theirs.
        let now = u128::try_from(q.clock.unix_timestamp)
            .unwrap_or(0)
            .max(a.updated)
            .max(b.updated);
        let broken = Refusal::Degenerate("the market's interest does not compute");
        let units = [
            price::unit_prices(a, now).ok_or(broken.clone())?,
            price::unit_prices(b, now).ok_or(broken)?,
        ];
        let priced = Priced::of(&self.state, units, &market.positions).ok_or(Refusal::NoDepth)?;
        Ok(Now {
            market,
            priced,
            units,
            now,
        })
    }
}

impl Pool for JupLendPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    /// Token 0 is the base and token 1 the quote: a price is of token 0 in
    /// token 1.
    fn pair(&self) -> Pair {
        let [base, quote] = self.sides;
        Pair { base, quote }
    }

    /// Of each token: the market's reserve, the pool's positions on the
    /// kinds it trades, and the mint where it is under Token-2022. The same
    /// both ways.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let mut keys = Vec::with_capacity(8);
        for (side, of) in self.sides.iter().zip(self.keys.iter()) {
            keys.push(of.reserve);
            if self.state.supplies {
                keys.push(of.supplies);
            }
            if self.state.owes {
                keys.push(of.owes);
            }
            if side.token_program == TOKEN_2022_PROGRAM {
                keys.push(side.mint);
            }
        }
        keys
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let zero_for_one = self.zero_for_one(&q.input)?;
        let Now {
            market,
            priced,
            units,
            now,
        } = self.priced(q)?;
        let exact_in = q.mode == Mode::ExactIn;
        let moved = price::swap(
            &self.state,
            &priced,
            &Asked {
                zero_for_one,
                exact_in,
                amount: q.amount,
            },
        )?;
        let (of_in, of_out) = if zero_for_one { (0, 1) } else { (1, 0) };
        price::lets_in(moved.into, &market.positions[of_in], units[of_in])?;
        price::lets_out(
            moved.out_of,
            &market.positions[of_out],
            units[of_out],
            &market.reserves[of_out],
            now,
        )?;
        Ok(Quoted {
            amount: if exact_in {
                moved.amount_out
            } else {
                moved.amount_in
            },
            fee_amount: moved.fee,
            fee_mint: q.input,
            walk_steps: None,
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let zero_for_one = self.zero_for_one(&q.input)?;
        let priced = self.priced(q)?.priced;
        price::at_spot(
            &self.state,
            &priced,
            &Asked {
                zero_for_one,
                exact_in: q.mode == Mode::ExactIn,
                amount: q.amount,
            },
        )
        .ok_or(Refusal::NoDepth)
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            JupLendPool::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The market's accounts, decoded: what is left of a quote is arithmetic
    /// at its clock.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.market(accounts));
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let [a, b] = &self.sides;
        let zero_for_one = if req.input == a.mint && req.output == b.mint {
            true
        } else if req.input == b.mint && req.output == a.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        if req.recipient != req.trader {
            return Err(Decline::Layout("the module pays the wallet that signs"));
        }
        self.trades()?;
        let market = self.market(accounts)?;
        let (input, output) = self.ends(zero_for_one);
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let own = |side: &Side| pda::ata(&req.trader, &side.token_program, &side.mint);
        let source = own(input).ok_or(no_address.clone())?;
        let destination = own(output).ok_or(no_address)?;
        let [of_a, of_b] = &*self.keys;
        let [vault_a, vault_b] = market.reserves.map(|reserve| reserve.vault);
        let token = |side: &Side, keys: &Keys, vault: Address, user: Address| Token {
            mint: side.mint,
            token_program: side.token_program,
            user,
            reserve: keys.reserve,
            rate_model: keys.rate_model,
            vault,
            supply_position: keys.supplies,
            borrow_position: keys.owes,
        };
        let (user_a, user_b) = if zero_for_one {
            (source, destination)
        } else {
            (destination, source)
        };
        let exact_in = req.mode == Mode::ExactIn;
        let (amount, limit) = if exact_in {
            (req.amount_in, req.min_out())
        } else {
            (req.amount_out, req.max_in())
        };
        let swap = trade::swap(
            &self.key,
            &req.trader,
            &[
                token(a, of_a, vault_a, user_a),
                token(b, of_b, vault_b, user_b),
            ],
            zero_for_one,
            exact_in,
            amount,
            limit,
        );
        let needs = |address: Address, side: &Side| TokenAccount {
            address,
            owner: req.trader,
            mint: side.mint,
            token_program: side.token_program,
        };
        Ok(Leg {
            swap,
            amount_in_at: exact_in.then_some(trade::AMOUNT_AT),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: input.token_program,
            output_token_program: output.token_program,
            before: Vec::new(),
            token_accounts: vec![needs(source, input), needs(destination, output)],
            // A swap creates nothing and extends nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: SWAP_COMPUTE_UNITS,
        })
    }
}
