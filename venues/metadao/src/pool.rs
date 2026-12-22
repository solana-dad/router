//! **A DAO's pool, opened**: quotes on the reserves in the DAO's account and
//! builds its swap. Beside that account it reads nothing.

use std::sync::Arc;

use dad_token::address::{TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::pda;
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk,
};

use crate::accounts::Dao;
use crate::price::TRIES;
use crate::program::PROGRAM;
use crate::trade;
use crate::INFO;

/// **What a swap is declared at**, before [`BUMP_UNITS`]: what its
/// instruction burnt at most on the program, over the amounts and the
/// reserves a pool can stand at. With no proposal decided, and with one,
/// before its tries.
pub const COMPUTE_UNITS: u32 = 40_700;
pub const PROPOSAL_COMPUTE_UNITS: u32 = 49_300;

/// What a try for the gain of a proposal's markets burns at most
/// ([`crate::price::Markets::swap`]), and one the program logs: the fail
/// market pays more than the pass one.
pub const TRY_UNITS: u32 = 2_900;
pub const LOGGED_TRY_UNITS: u32 = 4_400;

/// What the program burns for each bump under 255 that it tries before the
/// one of a vault: it derives both in every swap.
pub const BUMP_UNITS: u32 = 1_500;

/// A DAO's pool, opened.
#[derive(Debug, Clone)]
pub struct MetaDaoPool {
    key: Address,
    dao: Dao,
    /// What the program burns to find the two vaults ([`BUMP_UNITS`]).
    search_units: u32,
}

impl MetaDaoPool {
    /// **The pool of the DAO at `key`, from what `accounts` hold of it**:
    /// its account alone. What [`dad_venue::Venue::open`] opens, as its own
    /// type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<MetaDaoPool, Refusal> {
        MetaDaoPool::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        kept: Option<&MetaDaoPool>,
    ) -> Result<MetaDaoPool, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let dao =
            Dao::decode(&account.data).ok_or(Refusal::Degenerate("the account is not a DAO's"))?;
        if dao.base_mint == dao.quote_mint {
            return Err(Refusal::Degenerate("the pool's mints are one"));
        }
        let sides = |dao: &Dao| (dao.base_mint, dao.quote_mint);
        if let Some(kept) = kept.filter(|kept| sides(&kept.dao) == sides(&dao)) {
            return Ok(MetaDaoPool { dao, ..*kept });
        }
        // The program takes the DAO's associated accounts alone, of the
        // legacy token program.
        let mut tried = 0;
        for (mint, vault) in [
            (&dao.base_mint, &dao.base_vault),
            (&dao.quote_mint, &dao.quote_vault),
        ] {
            let (address, bump) = pda::find(
                &[key.as_ref(), TOKEN_PROGRAM.as_ref(), mint.as_ref()],
                &dad_token::address::ASSOCIATED_TOKEN_PROGRAM,
            )
            .ok_or(Refusal::Degenerate("the DAO has no vault"))?;
            if address != *vault {
                return Err(Refusal::Degenerate("a vault is not the DAO's own"));
            }
            tried += u32::from(u8::MAX - bump);
        }
        Ok(MetaDaoPool {
            key,
            dao,
            search_units: tried * BUMP_UNITS,
        })
    }

    /// The DAO's account, as it was opened.
    pub const fn dao(&self) -> &Dao {
        &self.dao
    }

    /// What refuses every swap whatever its amount: zero, the mint, a pool
    /// that holds nothing. `true` for a buy of the base: the quote goes in.
    fn way(&self, q: &Query<'_>) -> Result<bool, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let buy = if q.input == self.dao.quote_mint {
            true
        } else if q.input == self.dao.base_mint {
            false
        } else {
            return Err(Refusal::NotThePool);
        };
        if !self.dao.markets.stand() {
            return Err(Refusal::NoDepth);
        }
        Ok(buy)
    }

    /// What a swap of `amount` burns at most. A proposal's markets move
    /// before the swap lands, and with them the tries it makes: a quarter
    /// more and five are declared, as dear as they come.
    fn units(&self, amount: u64, buy: bool) -> u32 {
        if self.dao.markets.conditional.is_none() {
            return COMPUTE_UNITS;
        }
        let (tries, each) =
            self.dao
                .markets
                .swap(amount, buy)
                .map_or((TRIES, LOGGED_TRY_UNITS), |swap| {
                    let each = if swap.logs {
                        LOGGED_TRY_UNITS
                    } else {
                        TRY_UNITS
                    };
                    (swap.tries, each)
                });
        let more = (tries / 4 + 5).min(TRIES.saturating_sub(tries));
        PROPOSAL_COMPUTE_UNITS + tries * each + more * LOGGED_TRY_UNITS
    }
}

const PINS_NO_OUTPUT: &str = "the program has no swap that pins its output";

impl Pool for MetaDaoPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    /// The DAO's token is the base and what it is priced in the quote.
    fn pair(&self) -> Pair {
        let side = |mint: Address| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            native: mint == WRAPPED_SOL_MINT,
        };
        Pair {
            base: side(self.dao.base_mint),
            quote: side(self.dao.quote_mint),
        }
    }

    /// Nothing: the reserves are in the DAO's own account.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        Vec::new()
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let buy = self.way(q)?;
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported(PINS_NO_OUTPUT));
        }
        // A swap that pays nothing is one the program fills for nothing.
        let swap = self
            .dao
            .markets
            .swap(q.amount, buy)
            .filter(|swap| swap.pays > 0)
            .ok_or(Refusal::NoDepth)?;
        Ok(Quoted {
            amount: swap.pays,
            fee_amount: swap.fee,
            fee_mint: q.input,
            walk_steps: None,
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let buy = self.way(q)?;
        self.dao
            .markets
            .at_spot(q.amount, buy, q.mode == Mode::ExactIn)
            .ok_or(Refusal::NoDepth)
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let (base, quote) = (self.dao.base_mint, self.dao.quote_mint);
        let buy = if req.input == quote && req.output == base {
            true
        } else if req.input == base && req.output == quote {
            false
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        // What the program cannot do, before anything is read.
        if req.pays_another_wallet() {
            return Err(Decline::Recipient(
                "the program pays only the wallet that signs",
            ));
        }
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape(PINS_NO_OUTPUT));
        }
        let own = |mint: &Address| {
            pda::ata(&req.trader, &TOKEN_PROGRAM, mint)
                .ok_or(Decline::Layout("an address of the swap cannot be derived"))
        };
        let (own_base, own_quote) = (own(&base)?, own(&quote)?);
        let swap = trade::swap(
            &trade::Accounts {
                dao: self.key,
                own_base,
                own_quote,
                base_vault: self.dao.base_vault,
                quote_vault: self.dao.quote_vault,
                trader: req.trader,
            },
            buy,
            req.amount_in,
            req.min_out(),
        );
        let (source, destination) = if buy {
            (own_quote, own_base)
        } else {
            (own_base, own_quote)
        };
        let needs = |address: Address, mint: Address| TokenAccount {
            address,
            owner: req.trader,
            mint,
            token_program: TOKEN_PROGRAM,
        };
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
            // The swap creates nothing: the assembler creates both token
            // accounts before it.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: self.units(req.amount_in, buy) + self.search_units,
        })
    }

    /// The pool as the DAO's account is now: its vaults are the ones it was
    /// opened with while it names the same mints.
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            MetaDaoPool::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }
}
