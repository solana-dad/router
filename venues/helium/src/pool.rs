//! **A treasury, opened**: the token it redeems, the one it pays, and where
//! its breaker is. A quote reads what it holds, the supply and the breaker,
//! once for a state that stands ([`Pool::work_out`]); a leg reads nothing
//! and derives two token accounts.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::mint::token_program_of;
use dad_token::{account as token_account, mint, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{Breaker, Treasury};
use crate::price::{Rate, MOST_DECIMALS};
use crate::program::{BREAKER_PROGRAM, BREAKER_SEED, PROGRAM};
use crate::trade::{self, Fixed};
use crate::INFO;

/// **What a redemption is declared at**: a fifth over the most the program
/// burnt in 2,232 of them, 137,824 units. Its logarithm and exponential
/// burn from 37,000 up with the numbers they meet.
const COMPUTE_UNITS: u32 = 166_000;

const ONE_WAY: &str = "the treasury redeems its token and sells none";

/// A treasury, opened.
///
/// # What a treasury keeps across its states
///
/// Its breaker's address and the decimals of its two mints: a treasury
/// opened again ([`Pool::reopen`]) carries them over while it names the
/// same accounts.
#[derive(Debug, Clone)]
pub struct HeliumTreasury {
    state: Treasury,
    at: Fixed,
    /// Of the token paid, then of the one redeemed.
    decimals: [u8; 2],
    worked: Worked<Result<Standing, Refusal>>,
}

/// What a redemption is priced on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Standing {
    rate: Rate,
    breaker: Breaker,
}

impl HeliumTreasury {
    /// **The treasury at `key`, from what `accounts` hold of it**: its own
    /// account and its two mints. What [`dad_venue::Venue::open`] opens,
    /// as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<HeliumTreasury, Refusal> {
        HeliumTreasury::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        before: Option<&HeliumTreasury>,
    ) -> Result<HeliumTreasury, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = Treasury::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a treasury"))?;
        if state.mint == state.supply_mint {
            return Err(Refusal::Degenerate("the treasury's two mints are one"));
        }
        if state.exponent != 0 {
            return Err(Refusal::Unsupported("a treasury whose curve is not linear"));
        }
        let named = |state: &Treasury| (state.mint, state.supply_mint, state.holding);
        let (breaker, decimals) = match before
            .filter(|before| named(&before.state) == named(&state))
        {
            Some(before) => (before.at.breaker, before.decimals),
            None => {
                let breaker = pda::find(&[BREAKER_SEED, state.holding.as_ref()], &BREAKER_PROGRAM)
                    .ok_or(Refusal::Degenerate("the breaker cannot be derived"))?;
                let decimals = |mint: &Address| decimals_of(accounts, mint);
                (
                    breaker.0,
                    [decimals(&state.mint)?, decimals(&state.supply_mint)?],
                )
            }
        };
        Ok(HeliumTreasury {
            state,
            at: Fixed {
                treasury: key,
                mint: state.mint,
                supply_mint: state.supply_mint,
                holding: state.holding,
                breaker,
            },
            decimals,
            worked: Worked::NONE,
        })
    }

    /// The treasury's management, as it was opened.
    pub fn state(&self) -> &Treasury {
        &self.state
    }

    /// The accounts of its redemptions, its breaker among them.
    pub fn accounts(&self) -> &Fixed {
        &self.at
    }

    /// What the treasury holds, the supply it is held for, and its
    /// breaker.
    fn standing(&self, accounts: &dyn Accounts) -> Result<Standing, Refusal> {
        let holding = accounts.owned(&self.at.holding, &TOKEN_PROGRAM)?;
        let holding = token_account::decode(&holding.data, &TOKEN_PROGRAM)
            .filter(|account| account.mint == self.at.mint)
            .ok_or(Refusal::Degenerate(
                "the treasury's account is not one of what it pays",
            ))?;
        if holding.frozen {
            return Err(Refusal::Inactive("the treasury's account is frozen"));
        }
        let redeemed = accounts.owned(&self.at.supply_mint, &TOKEN_PROGRAM)?;
        let supply = mint::supply(&redeemed.data)
            .map_err(|_| Refusal::Degenerate("the token redeemed is not a mint"))?;
        let breaker = accounts.owned(&self.at.breaker, &BREAKER_PROGRAM)?;
        let breaker = Breaker::decode(&breaker.data)
            .ok_or(Refusal::Degenerate("the treasury has no breaker"))?;
        Ok(Standing {
            rate: Rate {
                held: holding.amount,
                supply,
                decimals: self.decimals,
            },
            breaker,
        })
    }

    /// **What a swap of `q` meets**, in the contract's order: zero, the
    /// mint, the way, the treasury.
    fn meet(&self, q: &Query<'_>) -> Result<Standing, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        if q.input == self.at.mint {
            return Err(Refusal::Unsupported(ONE_WAY));
        }
        if q.input != self.at.supply_mint {
            return Err(Refusal::NotThePool);
        }
        if self.state.freeze <= q.clock.unix_timestamp {
            return Err(Refusal::Inactive("the treasury is frozen"));
        }
        match self.worked.at(q.accounts) {
            Some(standing) => standing.clone(),
            None => self.standing(q.accounts),
        }
    }
}

/// The decimals of a mint of the token program that the program can count.
fn decimals_of(accounts: &dyn Accounts, at: &Address) -> Result<u8, Refusal> {
    if token_program_of(accounts, at)? != TOKEN_PROGRAM {
        return Err(Refusal::Unsupported("a mint of another token program"));
    }
    let account = accounts.owned(at, &TOKEN_PROGRAM)?;
    let decimals = mint::decimals(&account.data)
        .map_err(|_| Refusal::Degenerate("a mint of the treasury is none"))?;
    if decimals > MOST_DECIMALS {
        return Err(Refusal::Unsupported("a mint of over twelve decimals"));
    }
    Ok(decimals)
}

const fn side(mint: Address) -> Side {
    Side {
        mint,
        token_program: TOKEN_PROGRAM,
        native: false,
    }
}

impl Pool for HeliumTreasury {
    /// The program ignores the least output it is given.
    fn requires_swap_program(&self, _input: &Address, _mode: Mode) -> bool {
        true
    }

    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.at.treasury
    }

    fn pair(&self) -> Pair {
        Pair {
            base: side(self.at.supply_mint),
            quote: side(self.at.mint),
        }
    }

    /// What the treasury holds, the mint whose supply is half of the rate,
    /// and the breaker.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        vec![self.at.holding, self.at.supply_mint, self.at.breaker]
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let standing = self.meet(q)?;
        // The program has no pinned output: nothing to price that way.
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        let now = q.clock.unix_timestamp;
        let held = standing.rate.held;
        let amount = (standing.rate.paid(q.amount))
            .filter(|paid| *paid <= held && standing.breaker.lets(*paid, held, now))
            .ok_or(Refusal::NoDepth)?;
        Ok(Quoted {
            amount,
            fee_amount: 0,
            fee_mint: q.input,
            walk_steps: None,
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        (self.meet(q)?.rate)
            .at_spot(q.amount, q.mode == Mode::ExactIn)
            .ok_or(Refusal::NoDepth)
    }

    /// The error of the program's logarithm and exponential.
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        if q.mode == Mode::ExactOut || self.at_spot(q).is_err() {
            return 0;
        }
        self.meet(q)
            .map_or(0, |standing| standing.rate.beats_spot_by())
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            HeliumTreasury::open(self.at.treasury, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The rate and the breaker; the window is the clock's, at the quote.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out_with_supply(accounts, |accounts| self.standing(accounts));
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let (mint, supply_mint) = (self.at.mint, self.at.supply_mint);
        if req.input == mint && req.output == supply_mint {
            return Err(Decline::Layout(ONE_WAY));
        }
        if req.input != supply_mint || req.output != mint {
            return Err(Decline::Layout("the mints are not the pool's"));
        }
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        let account = |owner: Address, mint: Address| {
            pda::ata(&owner, &TOKEN_PROGRAM, &mint)
                .map(|address| TokenAccount {
                    address,
                    owner,
                    mint,
                    token_program: TOKEN_PROGRAM,
                })
                .ok_or(Decline::Layout("an address of the swap cannot be derived"))
        };
        let from = account(req.trader, supply_mint)?;
        let to = account(req.recipient, mint)?;
        let amounts = (req.amount_in, req.min_out());
        Ok(Leg {
            swap: trade::redeem(&self.at, req.trader, from.address, to.address, amounts),
            amount_in_at: Some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            source: from.address,
            destination: to.address,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: vec![from, to],
            // A redemption creates nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_UNITS,
        })
    }
}
