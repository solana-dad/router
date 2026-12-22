//! **A pool, opened**: what its account said when it was written. A quote
//! reads the pool's two vaults and nothing else, once for a state that
//! stands ([`Pool::work_out`]); a leg reads nothing and derives the
//! wallet's two token accounts.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::{account as token_account, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{PoolState, Status};
use crate::price::{self, Fee};
use crate::program::{self, PROGRAM};
use crate::trade;
use crate::INFO;

/// What a swap is declared at. Template: the most a swap of the venue
/// burns in the conformance bench, on every recorded case, and a margin;
/// write down what was measured (`conformance/tests/compute.rs` holds it).
const SWAP_COMPUTE_UNITS: u32 = 20_000;

const PAUSED: &str = "the pool is paused";
const WHOLE_FEE: Refusal = Refusal::Degenerate("the pool's swap fee is the whole swap or more");

/// **The reserves a swap is priced on**: the two vaults' balances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reserves {
    pub base: u64,
    pub quote: u64,
}

/// A pool, opened.
///
/// # What a pool keeps across its states
///
/// The authority of its vaults, derived once from the pool's address and
/// bump: a pool opened again ([`Pool::reopen`]) carries it over while the
/// account states the same bump. Template: every address a module derives
/// for a pool is kept that way, so that a pool that is followed derives
/// none at a quote.
#[derive(Debug, Clone)]
pub struct TemplatePool {
    key: Address,
    state: PoolState,
    status: Status,
    authority: Address,
    base: Side,
    quote: Side,
    /// The reserves, or why there are none, where the caller's accounts
    /// stand.
    worked: Worked<Result<Reserves, Refusal>>,
}

impl TemplatePool {
    /// **The pool at `key`, from what `accounts` hold of it**: its own
    /// account. What [`dad_venue::Venue::open`] opens, as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<TemplatePool, Refusal> {
        TemplatePool::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        kept: Option<&TemplatePool>,
    ) -> Result<TemplatePool, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        let status = Status::of(state.status).ok_or(Refusal::Unsupported(
            "a status of the pool this module does not know",
        ))?;
        if state.base_mint == state.quote_mint {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        let authority = match kept.filter(|kept| kept.state.bump == state.bump) {
            Some(kept) => kept.authority,
            None => program::authority(&key, state.bump).ok_or(Refusal::Degenerate(
                "the pool's bump gives its vaults no authority",
            ))?,
        };
        // Template: a venue that trades Token-2022 mints reads each mint's
        // owner here, and prices what a transfer withholds.
        let side = |mint: Address| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            native: false,
        };
        Ok(TemplatePool {
            key,
            status,
            authority,
            base: side(state.base_mint),
            quote: side(state.quote_mint),
            state,
            worked: Worked::NONE,
        })
    }

    /// The fee a swap is charged on its input, as the pool states it.
    pub const fn fee(&self) -> Fee {
        Fee {
            numerator: self.state.fee_numerator,
            denominator: self.state.fee_denominator,
        }
    }

    /// **The reserves a swap is priced on now**, from the pool's two
    /// vaults as the caller holds them.
    pub fn tracked_reserves(&self, accounts: &dyn Accounts) -> Result<Reserves, Refusal> {
        Ok(Reserves {
            base: self.vault(accounts, &self.state.base_vault, &self.base)?,
            quote: self.vault(accounts, &self.state.quote_vault, &self.quote)?,
        })
    }

    /// The same, as they were worked out or as they read.
    fn reserves(&self, accounts: &dyn Accounts) -> Result<Reserves, Refusal> {
        match self.worked.at(accounts) {
            Some(reserves) => reserves.clone(),
            None => self.tracked_reserves(accounts),
        }
    }

    /// The balance of a vault of the pool: an account of the token
    /// program, of `side`'s mint, held by the pool's authority, not frozen.
    fn vault(&self, accounts: &dyn Accounts, vault: &Address, side: &Side) -> Result<u64, Refusal> {
        let account = accounts.owned(vault, &TOKEN_PROGRAM)?;
        let account = token_account::decode(&account.data, &TOKEN_PROGRAM).ok_or(
            Refusal::Degenerate("a vault of the pool is not a token account"),
        )?;
        if account.mint != side.mint {
            return Err(Refusal::Degenerate(
                "a vault of the pool is of another mint",
            ));
        }
        if account.owner != self.authority {
            return Err(Refusal::Degenerate(
                "a vault of the pool is not its authority's",
            ));
        }
        if account.frozen {
            return Err(Refusal::Inactive("a vault of the pool is frozen"));
        }
        Ok(account.amount)
    }

    /// `true` for a swap that gives the base.
    fn base_in(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.base.mint {
            Ok(true)
        } else if *input == self.quote.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// Whether the pool swaps now. Template: a venue whose pools open at a
    /// time reads `clock` here.
    fn swaps(&self, _clock: &Clock) -> Result<(), Refusal> {
        match self.status {
            Status::Trading => Ok(()),
            Status::Paused => Err(Refusal::Inactive(PAUSED)),
        }
    }

    /// What a quote and a spot answer read first, in the contract's
    /// order: zero, the mint, the state, the fee, the reserves in and out.
    fn sides(&self, q: &Query<'_>) -> Result<(u64, u64), Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let base_in = self.base_in(&q.input)?;
        self.swaps(q.clock)?;
        if !self.fee().charges_less_than_all() {
            return Err(WHOLE_FEE);
        }
        let reserves = self.reserves(q.accounts)?;
        Ok(if base_in {
            (reserves.base, reserves.quote)
        } else {
            (reserves.quote, reserves.base)
        })
    }
}

impl Pool for TemplatePool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        Pair {
            base: self.base,
            quote: self.quote,
        }
    }

    /// The pool's two vaults: the reserves are their balances.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        vec![self.state.base_vault, self.state.quote_vault]
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let (reserve_in, reserve_out) = self.sides(q)?;
        // The program has no pinned output: nothing to price that way.
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        if reserve_in == 0 {
            return Err(Refusal::NoDepth);
        }
        // The vault takes the whole input: past the most a balance can be
        // there is no swap.
        if reserve_in.checked_add(q.amount).is_none() {
            return Err(Refusal::NoDepth);
        }
        let priced = price::exact_in(q.amount, reserve_in, reserve_out, self.fee())
            .ok_or(Refusal::NoDepth)?;
        if priced.amount == 0 {
            return Err(Refusal::NoDepth);
        }
        Ok(Quoted {
            amount: priced.amount,
            fee_amount: priced.fee,
            fee_mint: q.input,
            walk_steps: None,
        })
    }

    /// Refused as a quote is for the pool's state, never for the amount or
    /// the mode.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let (reserve_in, reserve_out) = self.sides(q)?;
        if reserve_in == u64::MAX {
            return Err(Refusal::NoDepth);
        }
        price::at_spot(
            q.amount,
            reserve_in,
            reserve_out,
            self.fee(),
            q.mode == Mode::ExactIn,
        )
        .ok_or(Refusal::NoDepth)
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            TemplatePool::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The reserves, which are all a quote reads.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.tracked_reserves(accounts));
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let (gives, receives) = if req.input == self.base.mint && req.output == self.quote.mint {
            (&self.base, &self.quote)
        } else if req.input == self.quote.mint && req.output == self.base.mint {
            (&self.quote, &self.base)
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        self.swaps(clock)?;
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source =
            pda::ata(&req.trader, &gives.token_program, &gives.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &receives.token_program, &receives.mint).ok_or(no_address)?;
        let swap = trade::swap(
            &trade::Accounts {
                pool: self.key,
                authority: self.authority,
                base_vault: self.state.base_vault,
                quote_vault: self.state.quote_vault,
                source,
                destination,
                trader: req.trader,
            },
            req.amount_in,
            // The limit is the request's own.
            req.min_out(),
        );
        let needs = |address: Address, owner: Address, side: &Side| TokenAccount {
            address,
            owner,
            mint: side.mint,
            token_program: side.token_program,
        };
        Ok(Leg {
            swap,
            amount_in_at: Some(trade::AMOUNT_IN_AT),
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
            // A swap creates nothing and extends nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: SWAP_COMPUTE_UNITS,
        })
    }
}
