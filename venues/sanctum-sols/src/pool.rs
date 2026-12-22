//! **A pool, opened**: its token, and the lamports its account held when it
//! was written, which are what a withdrawal is paid from. A quote and a leg
//! read nothing; a leg derives the wallets' two token accounts.

use std::sync::Arc;

use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::mint::token_program_of;
use dad_token::pda;
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk,
};

use crate::accounts::PoolState;
use crate::program::{self, PROGRAM};
use crate::trade::{self, Way};
use crate::INFO;

/// **What a swap is declared at**: a fifth over what the bench measured on
/// both pools at every size, 8,911 units to deposit and 3,174 to withdraw.
const DEPOSIT_COMPUTE_UNITS: u32 = 10_700;
const WITHDRAW_COMPUTE_UNITS: u32 = 3_900;

/// A pool, opened.
#[derive(Debug, Clone)]
pub struct SolsPool {
    key: Address,
    state: PoolState,
    /// What a withdrawal can be paid: the account's lamports over its rent.
    liquid: u64,
    /// What a deposit can bring before the program's count of its lamports
    /// is past a `u64`.
    room: u64,
    bridge: Address,
}

impl SolsPool {
    /// **The pool at `key`, from what `accounts` hold of it**: its own
    /// account and its mint. What [`dad_venue::Venue::open`] opens, as its
    /// own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<SolsPool, Refusal> {
        SolsPool::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        kept: Option<&SolsPool>,
    ) -> Result<SolsPool, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        if state.mint == WRAPPED_SOL_MINT {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        let bridge = match kept.filter(|kept| kept.state.mint == state.mint) {
            Some(kept) => kept.bridge,
            None => {
                // The program calls the token program alone.
                if token_program_of(accounts, &state.mint)? != TOKEN_PROGRAM {
                    return Err(Refusal::Unsupported("a token of Token-2022"));
                }
                program::bridge(&state.mint).ok_or(Refusal::Degenerate(
                    "an address of the pool cannot be derived",
                ))?
            }
        };
        let counted = account.lamports.saturating_add(state.outstanding);
        Ok(SolsPool {
            key,
            state,
            liquid: account.lamports.saturating_sub(state.rent_exempt),
            room: u64::MAX - counted,
            bridge,
        })
    }

    /// The pool's account, as it was opened.
    pub fn state(&self) -> &PoolState {
        &self.state
    }

    fn way(&self, input: &Address) -> Option<Way> {
        if *input == WRAPPED_SOL_MINT {
            Some(Way::Deposit)
        } else if *input == self.state.mint {
            Some(Way::Withdraw)
        } else {
            None
        }
    }

    /// The most a swap of `q` moves, in the contract's order: zero, the
    /// mint, what the pool has.
    fn most(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let most = match self.way(&q.input).ok_or(Refusal::NotThePool)? {
            Way::Deposit => self.room,
            Way::Withdraw => self.liquid,
        };
        if most == 0 {
            return Err(Refusal::NoDepth);
        }
        Ok(most)
    }
}

const fn side(mint: Address) -> Side {
    Side {
        mint,
        token_program: TOKEN_PROGRAM,
        native: false,
    }
}

impl Pool for SolsPool {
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
            base: side(self.state.mint),
            quote: side(WRAPPED_SOL_MINT),
        }
    }

    /// Nothing besides the pool.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        Vec::new()
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let most = self.most(q)?;
        // The program has no pinned output: nothing to price that way.
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        if q.amount > most {
            return Err(Refusal::NoDepth);
        }
        Ok(Quoted {
            amount: q.amount,
            fee_amount: 0,
            fee_mint: q.input,
            walk_steps: None,
        })
    }

    /// The amount itself, each way.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.most(q).map(|_| q.amount)
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            SolsPool::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let way = self
            .way(&req.input)
            .filter(|way| {
                let output = match way {
                    Way::Deposit => self.state.mint,
                    Way::Withdraw => WRAPPED_SOL_MINT,
                };
                req.output == output
            })
            .ok_or(Decline::Layout("the mints are not the pool's"))?;
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        // The instruction carries no minimum, and needs none: the rate is
        // one for one. A request for more has no leg.
        if req.amount_in < req.min_out() {
            return Err(Decline::Layout(
                "the pool pays less than the least the request accepts",
            ));
        }
        let account = |owner: Address, mint: Address| -> Result<TokenAccount, Decline> {
            Ok(TokenAccount {
                address: pda::ata(&owner, &TOKEN_PROGRAM, &mint)
                    .ok_or(Decline::Layout("an address of the swap cannot be derived"))?,
                owner,
                mint,
                token_program: TOKEN_PROGRAM,
            })
        };
        let source = account(req.trader, req.input)?;
        let destination = account(req.recipient, req.output)?;
        let swap = trade::swap(
            &trade::Accounts {
                pool: self.key,
                mint: self.state.mint,
                bridge: self.bridge,
                trader: req.trader,
                source: source.address,
                destination: destination.address,
            },
            way,
            req.amount_in,
        );
        Ok(Leg {
            swap,
            amount_in_at: Some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            source: source.address,
            destination: destination.address,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: vec![source, destination],
            // The account a deposit passes through is paid for by the pool
            // and closed in the swap.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: match way {
                Way::Deposit => DEPOSIT_COMPUTE_UNITS,
                Way::Withdraw => WITHDRAW_COMPUTE_UNITS,
            },
        })
    }
}
