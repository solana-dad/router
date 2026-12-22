//! **A pool, opened**: what its account said when it was written. A quote
//! reads the pool mint and two vaults, once for a state that stands
//! ([`Pool::work_out`]); a leg derives the wallet's two token accounts and
//! nothing else.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::{account as token_account, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::PoolState;
use crate::price::{self, Swapped};
use crate::program::PROGRAM;
use crate::{trade, COMPUTE_UNITS, OWNER_FEE_UNITS};

const WHOLE_FEE: Refusal = Refusal::Degenerate("the pool's swap fee is the whole swap or more");

/// **The reserves a swap is priced on**: the two vaults' balances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reserves {
    pub base: u64,
    pub quote: u64,
}

/// A pool, opened. It keeps nothing derived: the account names every
/// address a swap takes.
#[derive(Debug, Clone)]
pub struct AldrinPool {
    key: Address,
    state: PoolState,
    base: Side,
    quote: Side,
    /// The reserves, or why there are none, where the caller's accounts
    /// stand.
    worked: Worked<Result<Reserves, Refusal>>,
}

impl AldrinPool {
    /// **The pool at `key`, from what `accounts` hold of it**: its own
    /// account. What [`dad_venue::Venue::open`] opens, as its own type.
    pub fn of(key: Address, accounts: &dyn Accounts) -> Result<AldrinPool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        if state.base_mint == state.quote_mint || state.base_vault == state.quote_vault {
            return Err(Refusal::Degenerate("a pool of one mint or one vault"));
        }
        let side = |mint| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            native: false,
        };
        Ok(AldrinPool {
            key,
            base: side(state.base_mint),
            quote: side(state.quote_mint),
            state,
            worked: Worked::NONE,
        })
    }

    /// **The reserves a swap is priced on now**, from the pool's two
    /// vaults as the caller holds them. The pool mint, which the program
    /// unpacks, is one.
    pub fn tracked_reserves(&self, accounts: &dyn Accounts) -> Result<Reserves, Refusal> {
        let mint = accounts.owned(&self.state.pool_mint, &TOKEN_PROGRAM)?;
        if mint.data.len() != dad_token::mint::MINT_LEN
            || dad_token::mint::supply(&mint.data).is_err()
        {
            return Err(Refusal::Degenerate("the pool mint is invalid"));
        }
        Ok(Reserves {
            base: self.vault(accounts, &self.state.base_vault, &self.base)?,
            quote: self.vault(accounts, &self.state.quote_vault, &self.quote)?,
        })
    }

    /// The balance of a vault of the pool: an account of the token
    /// program, of `side`'s mint, held by the pool's signer, not frozen.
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
        if account.owner != self.state.signer {
            return Err(Refusal::Degenerate("a vault of the pool is not its own"));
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

    /// The reserves in and out, and what a quote and a spot answer check
    /// first, in the contract's order: zero, the mint, the fee, the state.
    fn sides(&self, q: &Query<'_>) -> Result<(u64, u64), Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let base_in = self.base_in(&q.input)?;
        if price::left(&self.state.fees).is_none() {
            return Err(WHOLE_FEE);
        }
        let reserves = match self.worked.at(q.accounts) {
            Some(worked) => worked.clone()?,
            None => self.tracked_reserves(q.accounts)?,
        };
        Ok(if base_in {
            (reserves.base, reserves.quote)
        } else {
            (reserves.quote, reserves.base)
        })
    }

    /// The amounts the program takes and pays.
    pub fn priced(&self, q: &Query<'_>) -> Result<Swapped, Refusal> {
        if q.amount != 0 && q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        let (reserve_in, reserve_out) = self.sides(q)?;
        price::swap(q.amount, reserve_in, reserve_out, &self.state.fees)
            .filter(|priced| reserve_in.checked_add(priced.takes).is_some())
            .ok_or(Refusal::NoDepth)
    }
}

impl Pool for AldrinPool {
    fn info(&self) -> &'static Info {
        &crate::INFO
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

    /// The two vault balances and the pool mint the program unpacks.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        vec![
            self.state.base_vault,
            self.state.quote_vault,
            self.state.pool_mint,
        ]
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let priced = self.priced(q)?;
        Ok(Quoted {
            amount: priced.pays,
            fee_amount: priced.trade_fee.saturating_add(priced.owner_fee),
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
        let exact_in = q.mode == Mode::ExactIn;
        price::at_spot(
            q.amount,
            reserve_in,
            reserve_out,
            &self.state.fees,
            exact_in,
        )
        .ok_or(Refusal::NoDepth)
    }

    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        if q.mode != Mode::ExactIn {
            return 0;
        }
        self.sides(q).map_or(0, |(reserve_in, reserve_out)| {
            price::small_trade_bound(q.amount, reserve_in, reserve_out, &self.state.fees)
        })
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(AldrinPool::of(self.key, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>))
    }

    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.tracked_reserves(accounts));
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let base_in = if req.input == self.base.mint && req.output == self.quote.mint {
            true
        } else if req.input == self.quote.mint && req.output == self.base.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        if req.pays_another_wallet() {
            return Err(Decline::Recipient(
                "the program pays only the wallet that signs",
            ));
        }
        let account = |owner: Address, side: &Side| {
            pda::ata(&owner, &side.token_program, &side.mint)
                .map(|address| TokenAccount {
                    address,
                    owner,
                    mint: side.mint,
                    token_program: side.token_program,
                })
                .ok_or(Decline::Layout("an address of the swap cannot be derived"))
        };
        let (gives, receives) = if base_in {
            (&self.base, &self.quote)
        } else {
            (&self.quote, &self.base)
        };
        let source = account(req.trader, gives)?;
        let destination = account(req.trader, receives)?;
        let (base, quote) = if base_in {
            (source.address, destination.address)
        } else {
            (destination.address, source.address)
        };
        let swap = trade::swap(
            &trade::Accounts {
                pool: self.key,
                signer: self.state.signer,
                pool_mint: self.state.pool_mint,
                base_vault: self.state.base_vault,
                quote_vault: self.state.quote_vault,
                fee_account: self.state.fee_account,
                trader: req.trader,
                base,
                quote,
            },
            req.amount_in,
            req.min_out(),
            base_in,
        );
        // The curve can leave dust in the source. Such a leg cannot be
        // used where the route instruction requires spending the whole input.
        let whole = match self.priced(&Query {
            accounts,
            clock,
            input: req.input,
            amount: req.amount_in,
            mode: req.mode,
            walk: req.walk,
        }) {
            Ok(priced) => priced.takes == req.amount_in,
            Err(Refusal::NotHeld(key)) => return Err(Decline::NotHeld(key)),
            Err(Refusal::Absent(key)) => return Err(Decline::Absent(key)),
            Err(_) => true,
        };
        let mint = if self.state.fees.owner_trade.numerator == 0 {
            0
        } else {
            OWNER_FEE_UNITS
        };
        Ok(Leg {
            swap,
            amount_in_at: whole.then_some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            source: source.address,
            destination: destination.address,
            input_token_program: gives.token_program,
            output_token_program: receives.token_program,
            before: Vec::new(),
            token_accounts: vec![source, destination],
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_UNITS + mint,
        })
    }
}
