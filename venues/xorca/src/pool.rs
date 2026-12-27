//! **The staking vault, opened**: what of it is owed to those who
//! unstaked. A quote reads the vault's balance and xORCA's supply, once for
//! a state that stands ([`Pool::work_out`]); a leg reads nothing and
//! derives the trader's two token accounts.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::{account as token_account, mint, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::State;
use crate::price::Rate;
use crate::program::{ORCA, PROGRAM, STATE, VAULT, XORCA};
use crate::{trade, INFO};

/// **What a stake is declared at**: over a fifth above the most the bench
/// measured, 6,349 units.
const COMPUTE_UNITS: u32 = 8_000;

const ONE_WAY: &str = "the program pays ORCA back after a wait, not in the swap";

/// The staking vault, opened.
#[derive(Debug, Clone)]
pub struct StakingVault {
    state: State,
    worked: Worked<Result<Backing, Refusal>>,
}

/// What a stake is priced on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Backing {
    /// The ORCA the vault holds, what is owed included.
    held: u64,
    rate: Rate,
}

impl StakingVault {
    /// **The vault, from what `accounts` hold of its state**, the one
    /// account of the program that is one. What [`dad_venue::Venue::open`]
    /// opens, as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<StakingVault, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = State::decode(&account.data)
            .filter(|_| key == STATE)
            .ok_or(Refusal::Degenerate("the account is not the staking state"))?;
        Ok(StakingVault {
            state,
            worked: Worked::NONE,
        })
    }

    /// The staking state, as it was opened.
    pub fn state(&self) -> &State {
        &self.state
    }

    /// The vault's balance and xORCA's supply, as the program sets them
    /// against each other.
    fn backing(&self, accounts: &dyn Accounts) -> Result<Backing, Refusal> {
        let vault = accounts.owned(&VAULT, &TOKEN_PROGRAM)?;
        let vault = token_account::decode(&vault.data, &TOKEN_PROGRAM)
            .ok_or(Refusal::Degenerate("the vault is not a token account"))?;
        if vault.frozen {
            return Err(Refusal::Inactive("the vault is frozen"));
        }
        let xorca = accounts.owned(&XORCA, &TOKEN_PROGRAM)?;
        let supply =
            mint::supply(&xorca.data).map_err(|_| Refusal::Degenerate("xORCA is not a mint"))?;
        let backing = (vault.amount.checked_sub(self.state.escrowed))
            .ok_or(Refusal::Inactive("the vault holds less than it owes"))?;
        Ok(Backing {
            held: vault.amount,
            rate: Rate::new(supply, backing),
        })
    }

    /// **What a swap of `q` meets**, in the contract's order: zero, the
    /// mint, the way, the vault.
    fn meet(&self, q: &Query<'_>) -> Result<Backing, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        if q.input == XORCA {
            return Err(Refusal::Unsupported(ONE_WAY));
        }
        if q.input != ORCA {
            return Err(Refusal::NotThePool);
        }
        match self.worked.at(q.accounts) {
            Some(backing) => backing.clone(),
            None => self.backing(q.accounts),
        }
    }
}

const fn side(mint: Address) -> Side {
    Side {
        mint,
        token_program: TOKEN_PROGRAM,
        native: false,
    }
}

impl Pool for StakingVault {
    /// A stake carries no least output.
    fn requires_swap_program(&self, _input: &Address, _mode: Mode) -> bool {
        true
    }

    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        STATE
    }

    fn pair(&self) -> Pair {
        Pair {
            base: side(XORCA),
            quote: side(ORCA),
        }
    }

    /// The vault and xORCA's mint, whose supply is half of the rate.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        vec![VAULT, XORCA]
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let backing = self.meet(q)?;
        // The program has no pinned output: nothing to price that way.
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        let amount = (backing.held.checked_add(q.amount))
            .and_then(|_| backing.rate.minted(q.amount))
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

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(StakingVault::at(STATE, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>))
    }

    /// The rate, which is all a quote reads.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out_with_supply(accounts, |accounts| self.backing(accounts));
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        if req.input == XORCA && req.output == ORCA {
            return Err(Decline::Layout(ONE_WAY));
        }
        if req.input != ORCA || req.output != XORCA {
            return Err(Decline::Layout("the mints are not the pool's"));
        }
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        if req.recipient != req.trader {
            return Err(Decline::Recipient(
                "the program pays the trader's own account",
            ));
        }
        let account = |mint: &Address| {
            pda::ata(&req.trader, &TOKEN_PROGRAM, mint)
                .ok_or(Decline::Layout("an address of the swap cannot be derived"))
        };
        let (source, destination) = (account(&ORCA)?, account(&XORCA)?);
        let needs = |address: Address, mint: Address| TokenAccount {
            address,
            owner: req.trader,
            mint,
            token_program: TOKEN_PROGRAM,
        };
        Ok(Leg {
            swap: trade::stake(req.trader, source, destination, req.amount_in),
            amount_in_at: Some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: vec![needs(source, ORCA), needs(destination, XORCA)],
            // A stake creates nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_UNITS,
        })
    }
}
