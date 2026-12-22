//! **A pair, opened**: what its account said when it was written. A quote
//! reads the pair's rate model and the program's shares, once for a state
//! that stands ([`Pool::work_out`]), and adds the interest to the clock's
//! slot. A leg derives the trader's two token accounts and nothing else.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::pda;
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{PairState, RateModel, Shares, Token};
use crate::price::{self, Elapsed, Swapped};
use crate::program::{self, AUTHORITY, PROGRAM};
use crate::{trade, COMPUTE_UNITS, INFO};

/// A pair, opened.
///
/// It keeps the addresses of its two vaults, which its key, its mints and
/// the bumps it states give: a pair opened again ([`Pool::reopen`]) derives
/// them no more.
#[derive(Debug, Clone)]
pub struct OmnipairPool {
    key: Address,
    state: PairState,
    /// The vaults of token 0 and of token 1.
    vaults: [Address; 2],
    /// What its quotes read, where the caller's accounts stand.
    worked: Worked<Result<Terms, Refusal>>,
}

/// What a quote reads besides the pair.
#[derive(Debug, Clone, Copy)]
struct Terms {
    model: RateModel,
    shares: Shares,
}

/// The two sides of a pair as a swap finds them, the input's first.
type Sides = [price::Side; 2];

impl OmnipairPool {
    /// **The pair at `key`, from what `accounts` hold of it**: its own
    /// account. What [`dad_venue::Venue::open`] opens, as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<OmnipairPool, Refusal> {
        OmnipairPool::opened(key, accounts, None)
    }

    /// The same, with the vaults of an earlier state of it.
    fn opened(
        key: Address,
        accounts: &dyn Accounts,
        earlier: Option<&OmnipairPool>,
    ) -> Result<OmnipairPool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PairState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pair"))?;
        let (zero, one) = (&state.token_0, &state.token_1);
        if zero.mint == one.mint {
            return Err(Refusal::Degenerate("a pair of one mint"));
        }
        let named = |state: &PairState| {
            [&state.token_0, &state.token_1].map(|token| (token.mint, token.vault_bump))
        };
        let vaults = match earlier.filter(|pool| named(&pool.state) == named(&state)) {
            Some(pool) => pool.vaults,
            None => {
                let vault = |token: &Token| {
                    program::vault(&key, &token.mint, token.vault_bump)
                        .ok_or(Refusal::Degenerate("a bump the pair states gives no vault"))
                };
                [vault(zero)?, vault(one)?]
            }
        };
        Ok(OmnipairPool {
            key,
            state,
            vaults,
            worked: Worked::NONE,
        })
    }

    fn side(token: &Token) -> Side {
        Side {
            mint: token.mint,
            // The program reads no other: a mint under Token-2022 has no
            // pair.
            token_program: TOKEN_PROGRAM,
            native: false,
        }
    }

    /// Whether a swap that gives `input` gives token 0.
    fn zero_in(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.state.token_0.mint {
            Ok(true)
        } else if *input == self.state.token_1.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// The rate model and the shares, as the caller holds them.
    fn terms(&self, accounts: &dyn Accounts) -> Result<Terms, Refusal> {
        let model = accounts.owned(&self.state.rate_model, &PROGRAM)?;
        let model = RateModel::decode(&model.data)
            .ok_or(Refusal::Degenerate("the pair's rate model does not read"))?;
        if model.speed == 0 {
            return Err(Refusal::Unsupported(
                "a rate model of no speed: the program divides by it",
            ));
        }
        let shares = accounts.owned(&AUTHORITY, &PROGRAM)?;
        let shares = Shares::decode(&shares.data)
            .ok_or(Refusal::Degenerate("the program's shares do not read"))?;
        Ok(Terms { model, shares })
    }

    /// The checks of a quote and of a spot answer, in the contract's
    /// order, and the two sides at the clock's slot, the input's first.
    fn asked(&self, q: &Query<'_>) -> Result<Sides, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let zero_in = self.zero_in(&q.input)?;
        let terms = match self.worked.at(q.accounts) {
            Some(terms) => terms.clone()?,
            None => self.terms(q.accounts)?,
        };
        let s = &self.state;
        if s.token_0.reserve == 0 || s.token_1.reserve == 0 {
            return Err(Refusal::NoDepth);
        }
        let elapsed = if s.token_0.debt == 0 && s.token_1.debt == 0 {
            None
        } else {
            Elapsed::between(s.last_update, q.clock.slot, &terms.model)
        };
        let side = |token| {
            price::accrued(
                token,
                &terms.model,
                terms.shares.interest_bps,
                elapsed.as_ref(),
            )
            .ok_or(Refusal::Degenerate("the interest owed is past an amount"))
        };
        let (zero, one) = (side(&s.token_0)?, side(&s.token_1)?);
        Ok(if zero_in { [zero, one] } else { [one, zero] })
    }

    /// **What a swap pays**, with the fee it is charged.
    pub fn priced(&self, q: &Query<'_>) -> Result<Swapped, Refusal> {
        let [side_in, side_out] = self.asked(q)?;
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        price::swap(q.amount, &side_in, &side_out, self.state.swap_fee_bps)
            .filter(|swapped| swapped.pays != 0)
            .ok_or(Refusal::NoDepth)
    }
}

impl Pool for OmnipairPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        Pair {
            base: Self::side(&self.state.token_0),
            quote: Self::side(&self.state.token_1),
        }
    }

    /// The pair's rate model and the program's shares.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        vec![self.state.rate_model, AUTHORITY]
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        self.priced(q).map(|swapped| Quoted {
            amount: swapped.pays,
            fee_amount: swapped.fee,
            fee_mint: q.input,
            walk_steps: None,
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let [side_in, side_out] = self.asked(q)?;
        price::at_spot(
            q.amount,
            &side_in,
            &side_out,
            self.state.swap_fee_bps,
            q.mode == Mode::ExactIn,
        )
        .ok_or(Refusal::NoDepth)
    }

    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.terms(accounts));
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            OmnipairPool::opened(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let s = &self.state;
        let (zero, one) = (
            (&s.token_0.mint, self.vaults[0]),
            (&s.token_1.mint, self.vaults[1]),
        );
        let ((mint_in, vault_in), (mint_out, vault_out)) = match self.zero_in(&req.input) {
            Ok(true) if req.output == *one.0 => (zero, one),
            Ok(false) if req.output == *zero.0 => (one, zero),
            _ => return Err(Decline::Layout("the mints are not the pair's")),
        };
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        if req.pays_another_wallet() {
            return Err(Decline::Recipient(
                "the program pays only the wallet that signs",
            ));
        }
        let account = |mint: &Address| -> Result<TokenAccount, Decline> {
            Ok(TokenAccount {
                address: pda::ata(&req.trader, &TOKEN_PROGRAM, mint)
                    .ok_or(Decline::Layout("an address of the swap cannot be derived"))?,
                owner: req.trader,
                mint: *mint,
                token_program: TOKEN_PROGRAM,
            })
        };
        let (gives, receives) = (account(mint_in)?, account(mint_out)?);
        let swap = trade::swap(
            &trade::Accounts {
                pair: self.key,
                rate_model: s.rate_model,
                vault_in,
                vault_out,
                source: gives.address,
                destination: receives.address,
                mint_in: *mint_in,
                mint_out: *mint_out,
                trader: req.trader,
            },
            req.amount_in,
            req.min_out(),
        );
        Ok(Leg {
            swap,
            amount_in_at: Some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            source: gives.address,
            destination: receives.address,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: vec![gives, receives],
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_UNITS,
        })
    }
}
