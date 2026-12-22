//! **One pair of the pool, opened**: a token of the list, or INF, against
//! wrapped SOL. What it opens on is the list alone; a quote reads the
//! pool's state, the slab of its fees, what values the token and what the
//! pool holds, once for a state that stands ([`Pool::work_out`]); a leg
//! reads nothing and derives the wallets' two token accounts.

use std::sync::Arc;

use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::{account as token_account, mint as token_mint, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};
use dad_venue_stake_pool::accounts::StakePool;

use crate::accounts::{fees_of, Fees, List, State, Token};
use crate::price::{self, Swapped, Worth};
use crate::program::{Calculator, INF, LIST, PRICING, PROGRAM, SLAB, SOL_RESERVE, STATE};
use crate::trade::{self, Valued};
use crate::INFO;

/// **What a swap is declared at**: a fifth over the most the bench measured
/// on every recorded pair at every size, either amount pinned.
const STAKED_COMPUTE_UNITS: u32 = 63_000;
const SHARE_COMPUTE_UNITS: u32 = 26_000;

const DISABLED: &str = "the pool is disabled";
const REBALANCING: &str = "the pool is rebalancing";
const CLOSED: &str = "the pool takes no more of the token";
const STALE: &str = "the token's stake pool has not counted its stake this epoch";
const NO_FEES: &str = "a token the pool's pricing program does not price";
const NOT_VALUED: &str = "a token whose worth the module does not know";
const NOT_ITS_OWN: &str = "an account of the pool is not the one it says";

/// **The token traded against wrapped SOL.**
#[derive(Debug, Clone, Copy)]
enum Base {
    /// One the pool holds, a stake pool's.
    Staked {
        token: Token,
        calculator: &'static Calculator,
        pool: Address,
    },
    /// INF, which the pool mints and burns.
    Inf,
}

/// What values the token, as a quote reads it.
#[derive(Debug, Clone, Copy)]
enum Rate {
    /// A stake pool's numbers, and the epoch they were counted in.
    Staked { worth: Worth, epoch: u64 },
    /// INF's supply: its worth moves with the slot.
    Inf { supply: u64 },
}

/// **What a quote reads.**
#[derive(Debug, Clone, Copy)]
struct Read {
    state: State,
    base: Fees,
    sol: Fees,
    rate: Rate,
    /// What the pool holds of the token (nothing bounds INF, which it
    /// mints) and of wrapped SOL.
    holds: [u64; 2],
}

/// One pair of the pool.
#[derive(Debug, Clone)]
pub struct InfinityPool {
    /// Which of the pool's pairs it is.
    at: u16,
    base: Base,
    sol: Token,
    /// Where the pool holds the token; for INF, its mint.
    reserve: Address,
    worked: Worked<Result<Read, Refusal>>,
}

/// The stake pool a token of the list is of, and who values it. `None` for
/// one the module does not know.
pub(crate) fn staked(token: &Token) -> Option<(&'static Calculator, Address)> {
    Some((token.staked()?, *crate::pools::stake_pool_of(&token.mint)?))
}

/// A swap of a query, ready to price.
struct Met {
    from: Worth,
    to: Worth,
    kept: u32,
    /// The most the pool can pay.
    pays: u64,
    /// What it holds of a stake pool's token, where that is what trades.
    holds: Option<u64>,
}

impl Met {
    /// Whether the pool can pay the swap, and keeps its worth.
    fn runs(&self, swapped: &Swapped) -> bool {
        let sol_in = self.from == Worth::Sol;
        let (worth, token, sol) = match sol_in {
            true => (&self.to, swapped.out, swapped.input),
            false => (&self.from, swapped.input, swapped.out),
        };
        swapped.out <= self.pays
            && self
                .holds
                .is_none_or(|holds| price::keeps(worth, holds, token, sol, sol_in) == Some(true))
    }
}

impl InfinityPool {
    /// **The pair `pair` of the pool**: INF the first, then the tokens of the
    /// list in its order.
    pub fn at(key: Address, pair: u16, accounts: &dyn Accounts) -> Result<InfinityPool, Refusal> {
        InfinityPool::open(key, pair, accounts, None)
    }

    fn open(
        key: Address,
        pair: u16,
        accounts: &dyn Accounts,
        kept: Option<&InfinityPool>,
    ) -> Result<InfinityPool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let list = List::decode(&account.data)
            .filter(|_| key == LIST)
            .ok_or(Refusal::Degenerate("the account is not the pool's list"))?;
        let sol = list.sol;
        let Some(place) = pair.checked_sub(1) else {
            return Ok(InfinityPool {
                at: pair,
                base: Base::Inf,
                sol,
                reserve: INF,
                worked: Worked::NONE,
            });
        };
        let token = list.token(usize::from(place)).ok_or(Refusal::NotThePool)?;
        let (calculator, pool) = staked(&token).ok_or(Refusal::Unsupported(NOT_VALUED))?;
        // Where the list has the same token there, what holds it is known.
        let reserve = match kept.filter(|kept| kept.mint() == token.mint) {
            Some(kept) => kept.reserve,
            None => token.reserve().ok_or(Refusal::Degenerate(NOT_ITS_OWN))?,
        };
        Ok(InfinityPool {
            at: pair,
            base: Base::Staked {
                token,
                calculator,
                pool,
            },
            sol,
            reserve,
            worked: Worked::NONE,
        })
    }

    /// The mint of the token traded against wrapped SOL.
    fn mint(&self) -> Address {
        match &self.base {
            Base::Inf => INF,
            Base::Staked { token, .. } => token.mint,
        }
    }

    /// The account a quote reads the token's worth of: INF's mint, or a
    /// stake pool.
    fn valued_by(&self) -> Address {
        match &self.base {
            Base::Inf => INF,
            Base::Staked { pool, .. } => *pool,
        }
    }

    /// What the pool holds at `reserve`.
    fn held(accounts: &dyn Accounts, reserve: &Address, mint: &Address) -> Result<u64, Refusal> {
        let held = token_account::read(accounts, reserve)?;
        match held.mint == *mint && held.owner == STATE {
            true => Ok(held.amount),
            false => Err(Refusal::Degenerate(NOT_ITS_OWN)),
        }
    }

    fn read(&self, accounts: &dyn Accounts) -> Result<Read, Refusal> {
        let state = accounts.owned(&STATE, &PROGRAM)?;
        let state = State::decode(&state.data).ok_or(Refusal::Unsupported(
            "a pool whose state, price or token is not the one the module knows",
        ))?;
        let slab = accounts.owned(&SLAB, &PRICING)?;
        let fees = |mint: &Address| fees_of(&slab.data, mint).ok_or(Refusal::Unsupported(NO_FEES));
        let (rate, holds) = match &self.base {
            Base::Inf => {
                let mint = accounts.owned(&INF, &TOKEN_PROGRAM)?;
                let supply =
                    token_mint::supply(&mint.data).map_err(|_| Refusal::Degenerate(NOT_ITS_OWN))?;
                (Rate::Inf { supply }, u64::MAX)
            }
            Base::Staked {
                token,
                calculator,
                pool,
            } => {
                let account = accounts.owned(pool, &calculator.pools)?;
                let pool = StakePool::decode(&account.data)
                    .filter(|pool| pool.mint == token.mint)
                    .ok_or(Refusal::Degenerate(NOT_ITS_OWN))?;
                let worth = Worth::Staked {
                    lamports: pool.lamports,
                    supply: pool.supply,
                    fee: pool.stake_withdraw_fee,
                };
                let epoch = pool.epoch;
                let holds = InfinityPool::held(accounts, &self.reserve, &token.mint)?;
                (Rate::Staked { worth, epoch }, holds)
            }
        };
        Ok(Read {
            state,
            base: fees(&self.mint())?,
            sol: fees(&WRAPPED_SOL_MINT)?,
            rate,
            holds: [
                holds,
                InfinityPool::held(accounts, &SOL_RESERVE, &WRAPPED_SOL_MINT)?,
            ],
        })
    }

    /// Whether wrapped SOL is what goes in.
    fn sells_sol(&self, input: &Address) -> Result<bool, Refusal> {
        match *input {
            WRAPPED_SOL_MINT => Ok(true),
            mint if mint == self.mint() => Ok(false),
            _ => Err(Refusal::NotThePool),
        }
    }

    /// **What a swap of `q` is priced on**, in the contract's order: zero,
    /// the mint, whether the pool takes it, what the accounts say.
    fn meet(&self, q: &Query<'_>) -> Result<Met, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let sol_in = self.sells_sol(&q.input)?;
        let closed = match (&self.base, sol_in) {
            (_, true) => self.sol.closed,
            (Base::Staked { token, .. }, false) => token.closed,
            (Base::Inf, false) => false,
        };
        if closed {
            return Err(Refusal::Inactive(CLOSED));
        }
        let read = match self.worked.at(q.accounts) {
            Some(read) => read.clone()?,
            None => self.read(q.accounts)?,
        };
        if read.state.disabled {
            return Err(Refusal::Inactive(DISABLED));
        }
        if read.state.rebalancing {
            return Err(Refusal::Inactive(REBALANCING));
        }
        let worth = match read.rate {
            Rate::Staked { epoch, .. } if epoch < q.clock.epoch => {
                return Err(Refusal::Inactive(STALE))
            }
            Rate::Staked { worth, .. } => worth,
            Rate::Inf { supply } => Worth::share(
                &read.state,
                self.sol.counted,
                read.holds[1],
                supply,
                q.clock.slot,
            )
            .ok_or(Refusal::Degenerate("the pool's numbers do not add up"))?,
        };
        let (from, to, kept, pays) = match sol_in {
            true => (
                Worth::Sol,
                worth,
                price::kept(read.sol, read.base),
                read.holds[0],
            ),
            false => (
                worth,
                Worth::Sol,
                price::kept(read.base, read.sol),
                read.holds[1],
            ),
        };
        Ok(Met {
            from,
            to,
            kept: kept.ok_or(Refusal::Unsupported("a fee under nothing"))?,
            pays,
            holds: match self.base {
                Base::Staked { .. } => Some(read.holds[0]),
                Base::Inf => None,
            },
        })
    }
}

impl Pool for InfinityPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        LIST
    }

    fn pair(&self) -> Pair {
        let side = |mint| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            native: false,
        };
        Pair {
            base: side(self.mint()),
            quote: side(WRAPPED_SOL_MINT),
        }
    }

    /// The state, the slab, what values the token, and what the pool holds.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let mut reads = vec![STATE, SLAB, self.valued_by(), SOL_RESERVE];
        if let Base::Staked { .. } = self.base {
            reads.push(self.reserve);
        }
        reads
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let met = self.meet(q)?;
        let swapped = match q.mode {
            Mode::ExactIn => price::exact_in(&met.from, &met.to, met.kept, q.amount),
            Mode::ExactOut => price::exact_out(&met.from, &met.to, met.kept, q.amount),
        }
        .filter(|swapped| met.runs(swapped))
        .ok_or(Refusal::NoDepth)?;
        Ok(Quoted {
            amount: match q.mode {
                Mode::ExactIn => swapped.out,
                Mode::ExactOut => swapped.input,
            },
            fee_amount: swapped.fee,
            fee_mint: WRAPPED_SOL_MINT,
            walk_steps: None,
        })
    }

    /// Refused as a quote is for the pool's state, never for the amount or
    /// the mode: `no_depth` where the pool holds none of the output.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let met = self.meet(q)?;
        let given = q.mode == Mode::ExactIn;
        price::at_spot(&met.from, &met.to, met.kept, q.amount, given)
            .filter(|_| met.pays != 0)
            .ok_or(Refusal::NoDepth)
    }

    /// **The small-trade bound**: an output pinned can cost less than the
    /// rate says by the atom a stake pool's fee is rounded up to
    /// ([`price::beats_spot_by`]). Nothing the other way.
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        match q.mode {
            Mode::ExactIn => 0,
            Mode::ExactOut => self
                .meet(q)
                .map_or(0, |met| price::beats_spot_by(&met.from, &met.to, met.kept)),
        }
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            InfinityPool::open(LIST, self.at, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// All a quote reads: a mint's supply is of it.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out_with_supply(accounts, |accounts| self.read(accounts));
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        const NOT_THE_PAIR: Decline = Decline::Layout("the mints are not the pool's");
        let sol_in = self.sells_sol(&req.input).map_err(|_| NOT_THE_PAIR)?;
        if self.sells_sol(&req.output).map_err(|_| NOT_THE_PAIR)? == sol_in {
            return Err(NOT_THE_PAIR);
        }
        let account = |owner: &Address, mint: &Address| {
            pda::ata(owner, &TOKEN_PROGRAM, mint)
                .ok_or(Decline::Layout("an address of the swap cannot be derived"))
        };
        let source = account(&req.trader, &req.input)?;
        let destination = account(&req.recipient, &req.output)?;
        let base = match &self.base {
            Base::Inf => Valued::Share,
            Base::Staked {
                token,
                calculator,
                pool,
            } => Valued::Staked {
                place: token.place,
                calculator,
                pool: *pool,
            },
        };
        let sol = Valued::Sol {
            place: self.sol.place,
        };
        let (base, sol) = ((self.reserve, base), (SOL_RESERVE, sol));
        let (gives, takes) = match sol_in {
            true => (sol, base),
            false => (base, sol),
        };
        let end = |mint, account, (reserve, valued)| trade::End {
            mint,
            token_program: TOKEN_PROGRAM,
            account,
            reserve,
            valued,
        };
        // The limit is the request's own.
        let (amount, limit) = match req.mode {
            Mode::ExactIn => (req.amount_in, req.min_out()),
            Mode::ExactOut => (req.amount_out, req.max_in()),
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
                &req.trader,
                &end(req.input, source, gives),
                &end(req.output, destination, takes),
                req.mode,
                amount,
                limit,
            ),
            amount_in_at: (req.mode == Mode::ExactIn).then_some(trade::AMOUNT_AT),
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
            compute_units: match &self.base {
                Base::Inf => SHARE_COMPUTE_UNITS,
                Base::Staked { .. } => STAKED_COMPUTE_UNITS,
            },
        })
    }
}
