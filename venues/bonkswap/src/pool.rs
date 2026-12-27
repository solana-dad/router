//! **A pool, opened**: the numbers of its own account, which are all a
//! quote reads. A leg derives the trader's two token accounts and nothing
//! else.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::pda;
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk,
};

use crate::accounts::PoolState;
use crate::price::{self, Sides, Swapped};
use crate::{trade, Deploy, COMPUTE_UNITS_A_TRY};

const WHOLE_FEE: Refusal = Refusal::Degenerate("the pool's fees are the whole of a swap or more");

/// A pool, opened. It keeps nothing derived.
#[derive(Debug, Clone)]
pub struct BonkswapPool {
    deploy: Deploy,
    key: Address,
    state: PoolState,
    /// What the fees leave of a swap ([`price::kept`]): `None` where they
    /// leave nothing.
    kept: Option<u128>,
    x: Side,
    y: Side,
}

impl BonkswapPool {
    /// **The pool of `deploy` at `key`, from what `accounts` hold of it**:
    /// its own account. What [`dad_venue::Venue::open`] opens, as its own
    /// type.
    pub fn of(
        deploy: Deploy,
        key: Address,
        accounts: &dyn Accounts,
    ) -> Result<BonkswapPool, Refusal> {
        let account = accounts.owned(&key, &deploy.info.program)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        if state.mint_x == state.mint_y {
            return Err(Refusal::Degenerate("a pool of one mint"));
        }
        if state.k != u128::from(state.reserve_x) * u128::from(state.reserve_y) {
            return Err(Refusal::Degenerate(
                "the pool's product is not its reserves'",
            ));
        }
        let side = |mint| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            native: false,
        };
        Ok(BonkswapPool {
            deploy,
            key,
            kept: price::kept(&state.fees),
            x: side(state.mint_x),
            y: side(state.mint_y),
            state,
        })
    }

    /// The pool as a swap of `input` finds it.
    fn sides(&self, input: &Address) -> Result<Sides, Refusal> {
        let s = &self.state;
        let (x_in, reserve_in, reserve_out) = if *input == s.mint_x {
            (true, s.reserve_x, s.reserve_y)
        } else if *input == s.mint_y {
            (false, s.reserve_y, s.reserve_x)
        } else {
            return Err(Refusal::NotThePool);
        };
        Ok(Sides {
            reserve_in,
            reserve_out,
            k: s.k,
            x_in,
        })
    }

    /// The checks of a quote and of a spot answer, in the contract's
    /// order: zero, the mint, the fees, the reserves.
    fn asked(&self, q: &Query<'_>) -> Result<(Sides, u128), Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let sides = self.sides(&q.input)?;
        let kept = self.kept.ok_or(WHOLE_FEE)?;
        if sides.reserve_in == 0 || sides.reserve_out == 0 {
            return Err(Refusal::NoDepth);
        }
        Ok((sides, kept))
    }

    /// **What a swap pays**, with what it releases and is charged.
    pub fn priced(&self, q: &Query<'_>) -> Result<Swapped, Refusal> {
        let (sides, _) = self.asked(q)?;
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        price::swap(q.amount, &sides, &self.state.fees)
            .filter(|swapped| swapped.pays != 0)
            .ok_or(Refusal::NoDepth)
    }
}

impl Pool for BonkswapPool {
    fn info(&self) -> &'static Info {
        self.deploy.info
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        Pair {
            base: self.x,
            quote: self.y,
        }
    }

    /// None: the reserves are the pool's own numbers.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        Vec::new()
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let swapped = self.priced(q)?;
        let output = if q.input == self.x.mint {
            self.y.mint
        } else {
            self.x.mint
        };
        Ok(Quoted {
            amount: swapped.pays,
            fee_amount: swapped.fee,
            fee_mint: output,
            walk_steps: None,
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let (sides, kept) = self.asked(q)?;
        price::at_spot(q.amount, &sides, kept, q.mode == Mode::ExactIn).ok_or(Refusal::NoDepth)
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            BonkswapPool::of(self.deploy, self.key, accounts)
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The instruction limits the pool's price and not what it pays, and
    /// liquidity put in or taken out before it lands parts the two.
    fn requires_swap_program(&self, _input: &Address, _mode: Mode) -> bool {
        true
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let sides = self
            .sides(&req.input)
            .ok()
            .filter(|sides| {
                let out = if sides.x_in { &self.y } else { &self.x };
                req.output == out.mint
            })
            .ok_or(Decline::Layout("the mints are not the pool's"))?;
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        if req.pays_another_wallet() {
            return Err(Decline::Recipient(
                "the program pays only the wallet that signs",
            ));
        }
        let account = |side: &Side| {
            pda::ata_with_bump(&req.trader, &side.token_program, &side.mint)
                .ok_or(Decline::Layout("an address of the swap cannot be derived"))
        };
        let ((trader_x, bump_x), (trader_y, bump_y)) = (account(&self.x)?, account(&self.y)?);
        let tries = u32::from(u8::MAX - bump_x) + u32::from(u8::MAX - bump_y);
        let s = &self.state;
        let swap = trade::swap(
            self.deploy.info.program,
            &trade::Accounts {
                state: self.deploy.state,
                pool: self.key,
                mint_x: s.mint_x,
                mint_y: s.mint_y,
                vault_x: s.vault_x,
                vault_y: s.vault_y,
                trader_x,
                trader_y,
                trader: req.trader,
                authority: self.deploy.authority,
            },
            req.amount_in,
            price::limit(req.min_out(), req.amount_in, &sides, &s.fees),
            sides.x_in,
        );
        let needs = |address: Address, side: &Side| TokenAccount {
            address,
            owner: req.trader,
            mint: side.mint,
            token_program: side.token_program,
        };
        let (x, y) = (needs(trader_x, &self.x), needs(trader_y, &self.y));
        let (gives, receives) = if sides.x_in { (x, y) } else { (y, x) };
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
            compute_units: self
                .deploy
                .compute_units
                .saturating_add(COMPUTE_UNITS_A_TRY.saturating_mul(tries)),
        })
    }
}
