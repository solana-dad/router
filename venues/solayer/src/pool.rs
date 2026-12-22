//! **A vault, opened**: its two mints and the account it holds the asset
//! in. A quote reads that account, once for a state that stands
//! ([`Pool::work_out`]); a leg reads nothing and derives the trader's two
//! token accounts.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::mint::token_program_of;
use dad_token::{account as token_account, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::Vault;
use crate::program::PROGRAM;
use crate::trade::{self, Way};
use crate::INFO;

/// **What a swap is declared at**: a fifth over the most the bench measured
/// either way, 26,436 units, besides the program's search for three token
/// accounts (the vault's, the trader's two): 1,500 for each address it
/// tries beyond the first, as measured on sixty wallets.
const COMPUTE_UNITS: u32 = 32_000;
const COMPUTE_UNITS_A_TRY: u32 = 1_800;

/// How many addresses the program tries beyond the first on its way to one
/// of `bump`.
fn beyond(bump: u8) -> u32 {
    u32::from(u8::MAX - bump)
}

/// A vault, opened.
///
/// # What a vault keeps across its states
///
/// How far the program searches for the account it holds the asset in: a
/// vault opened again ([`Pool::reopen`]) carries it over, its mints being
/// written once.
#[derive(Debug, Clone)]
pub struct SolayerVault {
    key: Address,
    state: Vault,
    tries: u32,
    worked: Worked<Result<u64, Refusal>>,
}

impl SolayerVault {
    /// **The vault at `key`, from what `accounts` hold of it**: its own
    /// account and its two mints. What [`dad_venue::Venue::open`] opens,
    /// as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<SolayerVault, Refusal> {
        SolayerVault::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        before: Option<&SolayerVault>,
    ) -> Result<SolayerVault, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = Vault::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a vault"))?;
        if state.token == state.asset {
            return Err(Refusal::Degenerate("the vault's two mints are one"));
        }
        let tries = match before.filter(|before| before.state == state) {
            Some(before) => before.tries,
            None => {
                for mint in [&state.token, &state.asset] {
                    if token_program_of(accounts, mint)? != TOKEN_PROGRAM {
                        return Err(Refusal::Unsupported("a mint of another token program"));
                    }
                }
                pda::ata_with_bump(&key, &TOKEN_PROGRAM, &state.asset)
                    .filter(|(holding, _)| *holding == state.holding)
                    .map(|(_, bump)| beyond(bump))
                    .ok_or(Refusal::Degenerate(
                        "the vault does not hold its asset where the program looks",
                    ))?
            }
        };
        Ok(SolayerVault {
            key,
            state,
            tries,
            worked: Worked::NONE,
        })
    }

    /// The vault's account, as it was opened.
    pub fn state(&self) -> &Vault {
        &self.state
    }

    /// What the vault holds of the asset: a token account of its mint, not
    /// frozen.
    fn held(&self, accounts: &dyn Accounts) -> Result<u64, Refusal> {
        let account = accounts.owned(&self.state.holding, &TOKEN_PROGRAM)?;
        let account = token_account::decode(&account.data, &TOKEN_PROGRAM)
            .filter(|account| account.mint == self.state.asset)
            .ok_or(Refusal::Degenerate(
                "the vault's account is not one of its asset",
            ))?;
        if account.frozen {
            return Err(Refusal::Inactive("the vault's account is frozen"));
        }
        Ok(account.amount)
    }

    fn way(&self, input: &Address) -> Result<Way, Refusal> {
        if *input == self.state.asset {
            Ok(Way::Delegate)
        } else if *input == self.state.token {
            Ok(Way::Undelegate)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// **What a swap of `q` meets**, in the contract's order: zero, the
    /// mint, what the vault holds.
    fn meet(&self, q: &Query<'_>) -> Result<(Way, u64), Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let way = self.way(&q.input)?;
        let held = match self.worked.at(q.accounts) {
            Some(held) => held.clone()?,
            None => self.held(q.accounts)?,
        };
        Ok((way, held))
    }
}

fn side(mint: Address) -> Side {
    Side {
        mint,
        token_program: TOKEN_PROGRAM,
        native: false,
    }
}

impl Pool for SolayerVault {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        Pair {
            base: side(self.state.token),
            quote: side(self.state.asset),
        }
    }

    /// The account the vault holds the asset in.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        vec![self.state.holding]
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let (way, held) = self.meet(q)?;
        // The program has no pinned output: nothing to price that way.
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        let fits = match way {
            // The vault's balance is a `u64`.
            Way::Delegate => held.checked_add(q.amount).is_some(),
            Way::Undelegate => q.amount <= held,
        };
        if !fits {
            return Err(Refusal::NoDepth);
        }
        Ok(Quoted {
            amount: q.amount,
            fee_amount: 0,
            fee_mint: q.input,
            walk_steps: None,
        })
    }

    /// The amount itself; `no_depth` where the asset is asked of a vault
    /// that holds none.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        match self.meet(q)? {
            (Way::Undelegate, 0) => Err(Refusal::NoDepth),
            _ => Ok(q.amount),
        }
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            SolayerVault::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// What the vault holds, which is all a quote reads.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.held(accounts));
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let state = &self.state;
        let way = if req.input == state.asset && req.output == state.token {
            Way::Delegate
        } else if req.input == state.token && req.output == state.asset {
            Way::Undelegate
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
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
        // No instruction of the program carries a least output: a swap
        // pays its amount, and a leg that asks for more is not built.
        if req.min_out() > req.amount_in {
            return Err(Decline::Layout("a swap pays its amount and no more"));
        }
        let account = |mint: &Address| {
            pda::ata_with_bump(&req.trader, &TOKEN_PROGRAM, mint)
                .ok_or(Decline::Layout("an address of the swap cannot be derived"))
        };
        let (trader_asset, first) = account(&state.asset)?;
        let (trader_token, second) = account(&state.token)?;
        let swap = trade::swap(
            self.key,
            state,
            way,
            req.trader,
            trader_asset,
            trader_token,
            req.amount_in,
        );
        let (source, destination) = match way {
            Way::Delegate => (trader_asset, trader_token),
            Way::Undelegate => (trader_token, trader_asset),
        };
        let needs = |address: Address, mint: Address| TokenAccount {
            address,
            owner: req.trader,
            mint,
            token_program: TOKEN_PROGRAM,
        };
        let tries = self.tries + beyond(first) + beyond(second);
        Ok(Leg {
            swap,
            amount_in_at: Some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: vec![needs(source, req.input), needs(destination, req.output)],
            // The token accounts are there when it runs: it creates none.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_UNITS + COMPUTE_UNITS_A_TRY * tries,
        })
    }
}
