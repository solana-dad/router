//! **A wrapper, opened**: what its account said when it was written, which
//! no instruction of the program writes again. A quote reads the account
//! its tokens come out of or go into, and to wrap the supply of the
//! wrapped token, which must fit a `u64`; a leg reads nothing and derives
//! the trader's two token accounts.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::{account as token_account, mint, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::Wrapper;
use crate::price::{self, Traded, Way};
use crate::program::{self, PROGRAM};
use crate::trade;
use crate::INFO;

/// **What a trade is declared at**: a fifth over what the bench measured on
/// every recorded wrapper at every size, 14,054 units to wrap and 14,023
/// to unwrap.
const COMPUTE_UNITS: u32 = 17_000;

/// **What a wrapper's quotes read**, each as it is refused: the
/// underlying tokens it holds, and what is left of a `u64` over the
/// wrapped token's supply.
#[derive(Debug, Clone)]
struct Read {
    held: Result<u64, Refusal>,
    room: Result<u64, Refusal>,
}

/// A wrapper, opened.
#[derive(Debug, Clone)]
pub struct WrapperPool {
    key: Address,
    state: Wrapper,
    worked: Worked<Read>,
}

/// What a trade of a query meets.
struct Met {
    way: Way,
    /// The most the way pays now.
    most: u64,
}

impl WrapperPool {
    /// **The wrapper at `key`, from what `accounts` hold of it**: its own
    /// account. What [`dad_venue::Venue::open`] opens, as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<WrapperPool, Refusal> {
        WrapperPool::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        kept: Option<&WrapperPool>,
    ) -> Result<WrapperPool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = Wrapper::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a wrapper"))?;
        if state.underlying == state.wrapped {
            return Err(Refusal::Degenerate("the wrapper's two mints are one"));
        }
        // The program signs for the vault and the wrapped mint as the
        // address these three make, whatever address the account is at. An
        // account that says what it said is there still: nothing is derived.
        if kept.is_none_or(|kept| kept.state != state)
            && program::wrapper(&state.underlying, state.decimals, state.nonce) != Some(key)
        {
            return Err(Refusal::Degenerate(
                "the wrapper is not at the address of its token",
            ));
        }
        Ok(WrapperPool {
            key,
            state,
            worked: Worked::NONE,
        })
    }

    /// The wrapper's account, as it was opened.
    pub fn state(&self) -> &Wrapper {
        &self.state
    }

    /// The underlying tokens the wrapper holds: the balance of a token
    /// account of its own, not frozen.
    fn held(&self, accounts: &dyn Accounts) -> Result<u64, Refusal> {
        let account = accounts.owned(&self.state.vault, &TOKEN_PROGRAM)?;
        let account = token_account::decode(&account.data, &TOKEN_PROGRAM).ok_or(
            Refusal::Degenerate("the wrapper's vault is not a token account"),
        )?;
        if account.mint != self.state.underlying || account.owner != self.key {
            return Err(Refusal::Degenerate(
                "the wrapper's vault is not its own, of its token",
            ));
        }
        if account.frozen {
            return Err(Refusal::Inactive("the wrapper's vault is frozen"));
        }
        Ok(account.amount)
    }

    /// The wrapped atoms that can still be minted.
    fn room(&self, accounts: &dyn Accounts) -> Result<u64, Refusal> {
        let account = accounts.owned(&self.state.wrapped, &TOKEN_PROGRAM)?;
        let supply = mint::supply(&account.data)
            .map_err(|_| Refusal::Degenerate("the wrapped token is not a mint"))?;
        // The mint's authority, set: the only one its tokens come from.
        let minted_by = account.data.get(..36).unwrap_or_default();
        if minted_by.get(..4) != Some(&[1, 0, 0, 0])
            || minted_by.get(4..) != Some(self.key.as_ref())
        {
            return Err(Refusal::Degenerate(
                "the wrapper does not mint the wrapped token",
            ));
        }
        Ok(u64::MAX - supply)
    }

    fn read(&self, accounts: &dyn Accounts) -> Read {
        Read {
            held: self.held(accounts),
            room: self.room(accounts),
        }
    }

    fn way(&self, input: &Address) -> Result<Way, Refusal> {
        if *input == self.state.underlying {
            Ok(Way::Wrap)
        } else if *input == self.state.wrapped {
            Ok(Way::Unwrap)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// **What a trade of `q` meets**, in the contract's order: zero, the
    /// mint, the vault, and to wrap the supply of the wrapped token.
    fn met(&self, q: &Query<'_>) -> Result<Met, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let way = self.way(&q.input)?;
        let most = match (self.worked.at(q.accounts), way) {
            (Some(read), Way::Unwrap) => read.held.clone()?,
            (Some(read), Way::Wrap) => {
                read.held.clone()?;
                read.room.clone()?
            }
            (None, Way::Unwrap) => self.held(q.accounts)?,
            (None, Way::Wrap) => {
                self.held(q.accounts)?;
                self.room(q.accounts)?
            }
        };
        Ok(Met { way, most })
    }

    fn side(mint: Address) -> Side {
        // The program is the token program's alone: SOL is traded wrapped.
        Side {
            mint,
            token_program: TOKEN_PROGRAM,
            native: false,
        }
    }
}

impl Pool for WrapperPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    /// The wrapped token, priced in the one it wraps.
    fn pair(&self) -> Pair {
        Pair {
            base: Self::side(self.state.wrapped),
            quote: Self::side(self.state.underlying),
        }
    }

    fn reads(&self, input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        if *input == self.state.underlying {
            vec![self.state.vault, self.state.wrapped]
        } else {
            vec![self.state.vault]
        }
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let met = self.met(q)?;
        // The program has no pinned output: nothing to price that way.
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        let Traded { out, .. } = price::traded(met.way, self.state.multiplier, q.amount)
            .filter(|traded| traded.out != 0 && traded.out <= met.most)
            .ok_or(Refusal::NoDepth)?;
        Ok(Quoted {
            amount: out,
            fee_amount: 0,
            fee_mint: match met.way {
                Way::Wrap => self.state.wrapped,
                Way::Unwrap => self.state.underlying,
            },
            walk_steps: None,
        })
    }

    /// Refused as a quote is for the wrapper's state, never for the amount
    /// or the mode: `no_depth` where it cannot pay an atom's worth.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let met = self.met(q)?;
        let least = match met.way {
            Way::Wrap => self.state.multiplier,
            Way::Unwrap => 1,
        };
        if met.most < least {
            return Err(Refusal::NoDepth);
        }
        Ok(price::at_spot(
            met.way,
            self.state.multiplier,
            q.amount,
            q.mode == Mode::ExactIn,
        ))
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            WrapperPool::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The vault's balance and the wrapped token's supply, which are all a
    /// quote reads.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out_with_supply(accounts, |accounts| self.read(accounts));
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let way = if req.input == self.state.underlying && req.output == self.state.wrapped {
            Way::Wrap
        } else if req.input == self.state.wrapped && req.output == self.state.underlying {
            Way::Unwrap
        } else {
            return Err(Decline::Layout("the mints are not the wrapper's"));
        };
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        if req.recipient != req.trader {
            return Err(Decline::Recipient("the program pays the wallet that signs"));
        }
        let traded = price::traded(way, self.state.multiplier, req.amount_in);
        // The instruction carries no minimum, and needs none: the rate is
        // the account's, which nothing writes. A request for more than it
        // pays has no leg.
        if traded.is_some_and(|traded| traded.out < req.min_out()) {
            return Err(Decline::Layout(
                "the wrapper pays less than the least the request accepts",
            ));
        }
        let no_address = Decline::Layout("an address of the trade cannot be derived");
        let ata = |mint: &Address| pda::ata(&req.trader, &TOKEN_PROGRAM, mint);
        let underlying = ata(&self.state.underlying).ok_or(no_address.clone())?;
        let wrapped = ata(&self.state.wrapped).ok_or(no_address)?;
        let swap = trade::trade(
            &trade::Accounts {
                wrapper: self.key,
                wrapped: self.state.wrapped,
                vault: self.state.vault,
                trader: req.trader,
                trader_underlying: underlying,
                trader_wrapped: wrapped,
            },
            way,
            req.amount_in,
        );
        let (source, destination) = match way {
            Way::Wrap => (underlying, wrapped),
            Way::Unwrap => (wrapped, underlying),
        };
        let needs = |address: Address, mint: Address| TokenAccount {
            address,
            owner: req.trader,
            mint,
            token_program: TOKEN_PROGRAM,
        };
        // What is no whole atom of the underlying token stays with the
        // trader. A route holds its source to the whole input
        // (`ClaimAboveCap`): such a leg names no place for its input and
        // goes alone, as its own instruction.
        let whole = traded.is_none_or(|traded| traded.takes == req.amount_in);
        Ok(Leg {
            swap,
            amount_in_at: whole.then_some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: vec![needs(source, req.input), needs(destination, req.output)],
            // A trade creates nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_UNITS,
        })
    }
}
