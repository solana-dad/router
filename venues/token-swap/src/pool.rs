//! **A pool, opened**: what its account said when it was written. A quote
//! reads the pool mint and two vaults, once for a state that
//! stands ([`Pool::work_out`]); a leg reads nothing and derives the
//! wallet's two token accounts.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::{account as token_account, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Kept, Leg, LegReq, Mode, Pair, Pool, Query, Quoted,
    Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{self, Fees, PoolState};
use crate::price::{self, Swapped};
use crate::program;
use crate::stable::{self, Invariant};
use crate::trade;
use crate::{Curve, Deploy};

const UNPROVED_SHAPE: &str = "not a curve this deploy is quoted on";
const WHOLE_FEE: Refusal = Refusal::Degenerate("the pool's swap fee is the whole swap or more");

/// **The reserves a swap is priced on**: the two vaults' balances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reserves {
    pub base: u64,
    pub quote: u64,
}

/// **The reserves, and what a stable pool's curve makes of them**: its
/// invariant for a swap of the base and for one of the quote, which the
/// program rounds each its own way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Standing {
    reserves: Reserves,
    invariants: [Option<Invariant>; 2],
}

/// **A swap's side of a pool as it stands**: the reserves in and out, and
/// the curve, a stable one with its invariant.
#[derive(Debug, Clone, Copy)]
struct Sides {
    reserve_in: u64,
    reserve_out: u64,
    stable: Option<(u64, Invariant)>,
}

/// The turns of a stable swap's loops, for what it burns.
#[derive(Debug, Clone, Copy)]
struct Turns {
    /// Of its three invariants.
    invariants: u32,
    /// Of the output's new reserve.
    reserve: u32,
}

/// A pool, opened.
///
/// # What a pool keeps across its states
///
/// The authority of its vaults, derived once from the pool's address and
/// bump: a pool opened again ([`Pool::reopen`]) carries it over while the
/// account states the same bump. Every address the module derives
/// for a pool is kept that way, so that a pool that is followed derives
/// none at a quote.
#[derive(Debug, Clone)]
pub struct SwapPool {
    deploy: Deploy,
    key: Address,
    state: PoolState,
    authority: Address,
    base: Side,
    quote: Side,
    /// The reserves, or why there are none, where the caller's accounts
    /// stand.
    worked: Worked<Result<Standing, Refusal>>,
}

impl SwapPool {
    /// **The pool at `key`, from what `accounts` hold of it**: its own
    /// account. What [`dad_venue::Venue::open`] opens, as its own type.
    pub fn at(deploy: Deploy, key: Address, accounts: &dyn Accounts) -> Result<SwapPool, Refusal> {
        SwapPool::open(deploy, key, accounts, None)
    }

    fn open(
        deploy: Deploy,
        key: Address,
        accounts: &dyn Accounts,
        kept: Option<&SwapPool>,
    ) -> Result<SwapPool, Refusal> {
        // Only an account the venue's program owns is opened.
        let program = deploy.info.program;
        let account = accounts.owned(&key, &program)?;
        let state = accounts::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        let authority = match kept.filter(|kept| kept.state.bump == state.bump) {
            Some(kept) => kept.authority,
            None => program::authority(&key, state.bump, &program).ok_or(Refusal::Degenerate(
                "the pool's bump gives its vaults no authority",
            ))?,
        };
        let side = |mint: Address| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            native: false,
        };
        Ok(SwapPool {
            deploy,
            key,
            authority,
            base: side(state.mint_a),
            quote: side(state.mint_b),
            state,
            worked: Worked::NONE,
        })
    }

    /// **The reserves a swap is priced on now**, from the pool's two
    /// vaults as the caller holds them.
    pub fn tracked_reserves(&self, accounts: &dyn Accounts) -> Result<Reserves, Refusal> {
        let mint = accounts.owned(&self.state.pool_mint, &TOKEN_PROGRAM)?;
        if mint.data.len() != dad_token::mint::MINT_LEN {
            return Err(Refusal::Degenerate(
                "the pool mint is not a classic SPL mint",
            ));
        }
        let _ = dad_token::mint::supply(&mint.data)
            .map_err(|_| Refusal::Degenerate("the pool mint is invalid"))?;
        Ok(Reserves {
            base: self.vault(accounts, &self.state.vault_a, &self.base)?,
            quote: self.vault(accounts, &self.state.vault_b, &self.quote)?,
        })
    }

    /// The invariant a swap of the base, or of the quote, is priced on:
    /// none but on a stable pool, and none for one of no reserves.
    fn invariant(&self, reserves: &Reserves, base_in: bool) -> Option<Invariant> {
        let Some(Curve::Stable { amp }) = self.deploy.curve(&self.state) else {
            return None;
        };
        if base_in {
            stable::invariant(amp, reserves.base, reserves.quote)
        } else {
            stable::invariant(amp, reserves.quote, reserves.base)
        }
    }

    /// The reserves and the invariant of a swap that gives the base or the
    /// quote, as they were worked out or as they read.
    fn standing(
        &self,
        accounts: &dyn Accounts,
        base_in: bool,
    ) -> Result<(Reserves, Option<Invariant>), Refusal> {
        match self.worked.at(accounts) {
            Some(Ok(standing)) => Ok((
                standing.reserves,
                standing.invariants[usize::from(!base_in)],
            )),
            Some(Err(refusal)) => Err(refusal.clone()),
            None => {
                let reserves = self.tracked_reserves(accounts)?;
                Ok((reserves, self.invariant(&reserves, base_in)))
            }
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

    /// What a quote and a spot answer read first, in the contract's
    /// order: zero, the mint, the state, the fee, the reserves in and out.
    fn sides(&self, q: &Query<'_>) -> Result<Sides, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let base_in = self.base_in(&q.input)?;
        let curve = self
            .deploy
            .curve(&self.state)
            .ok_or(Refusal::Unsupported(UNPROVED_SHAPE))?;
        if price::left(self.fees()).is_none() {
            return Err(WHOLE_FEE);
        }
        let (reserves, invariant) = self.standing(q.accounts, base_in)?;
        let (reserve_in, reserve_out) = if base_in {
            (reserves.base, reserves.quote)
        } else {
            (reserves.quote, reserves.base)
        };
        let stable = match curve {
            Curve::ConstantProduct => None,
            Curve::Stable { amp } => Some((amp, invariant.ok_or(Refusal::NoDepth)?)),
        };
        Ok(Sides {
            reserve_in,
            reserve_out,
            stable,
        })
    }

    /// The fees a swap pays: the pool's, or the deploy's where its build
    /// charges its own whatever the pool says.
    fn fees(&self) -> &Fees {
        self.deploy.fees.as_ref().unwrap_or(&self.state.fees)
    }

    /// What a swap of the pool is declared at: the owner's fee is a mint of
    /// pool tokens more; on a stable curve, by the turns of its loops.
    fn compute_units(&self, turns: Option<Turns>) -> u32 {
        if let (Some(units), Some(turns)) = (&self.deploy.stable, turns) {
            return units
                .invariant_turn
                .saturating_mul(turns.invariants)
                .saturating_add(units.reserve_turn.saturating_mul(turns.reserve))
                .saturating_add(units.swap);
        }
        let mint = if self.fees().owner_trade.numerator == 0 {
            0
        } else {
            self.deploy.owner_fee_units
        };
        self.deploy.compute_units.saturating_add(mint)
    }

    /// The turns of a stable swap's loops: those of its price, and of the
    /// owner's fee on the pool it leaves. The most they take where the
    /// swap is not one the module prices.
    fn turns(&self, sides: &Sides, priced: Option<(&Swapped, u8)>, base_in: bool) -> Option<Turns> {
        let (amp, invariant) = sides.stable?;
        let most = u32::from(stable::TURNS);
        let Some((priced, reserve)) = priced else {
            return Some(Turns {
                invariants: most * 3,
                reserve: most,
            });
        };
        let minted = if priced.owner_fee == 0 {
            0
        } else {
            sides
                .reserve_in
                .checked_add(priced.takes)
                .zip(sides.reserve_out.checked_sub(priced.pays))
                .and_then(|(new_in, new_out)| {
                    let fee = priced.owner_fee;
                    stable::owner_fee_turns(amp, base_in, new_in, new_out, fee, self.fees())
                })
                .unwrap_or(most * 2)
        };
        Some(Turns {
            invariants: u32::from(invariant.turns) + minted,
            reserve: u32::from(reserve),
        })
    }

    /// The amounts the program takes and pays for the input limit.
    pub fn priced(&self, q: &Query<'_>) -> Result<Swapped, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        self.swapped(&self.sides(q)?, q.amount)
            .map(|(priced, _)| priced)
            .ok_or(Refusal::NoDepth)
    }

    /// What `amount` moves on `sides`, and the turns a stable curve takes
    /// to find its new reserve.
    fn swapped(&self, sides: &Sides, amount: u64) -> Option<(Swapped, u8)> {
        let (reserve_in, reserve_out, fees) = (sides.reserve_in, sides.reserve_out, self.fees());
        let (priced, turns) = match &sides.stable {
            None => (price::swap(amount, reserve_in, reserve_out, fees)?, 0),
            Some((amp, invariant)) => {
                stable::swap(*amp, amount, reserve_in, reserve_out, invariant, fees)?
            }
        };
        reserve_in.checked_add(priced.takes)?;
        Some((priced, turns))
    }
}

impl Pool for SwapPool {
    fn info(&self) -> &'static Info {
        self.deploy.info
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
        vec![self.state.vault_a, self.state.vault_b, self.state.pool_mint]
    }

    /// The program takes back the least input that keeps its product
    /// ([`price::may_leave`]). A stable curve takes its input whole. Of a
    /// pool whose vaults are not held, nothing is ruled out.
    fn keeps_input(&self, q: &Query<'_>) -> Kept {
        match self.sides(q) {
            Ok(Sides {
                reserve_in,
                reserve_out,
                stable,
            }) if stable.is_some()
                || !price::may_leave(q.amount, reserve_in, reserve_out, self.fees()) =>
            {
                Kept::Nothing
            }
            _ => Kept::Dust,
        }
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
        let sides = self.sides(q)?;
        let (reserve_in, reserve_out, fees) = (sides.reserve_in, sides.reserve_out, self.fees());
        if reserve_in == u64::MAX {
            return Err(Refusal::NoDepth);
        }
        let exact_in = q.mode == Mode::ExactIn;
        match &sides.stable {
            None => price::at_spot(q.amount, reserve_in, reserve_out, fees, exact_in),
            Some((amp, invariant)) => {
                stable::Rate::of(*amp, reserve_in, reserve_out, invariant.d, fees)
                    .and_then(|rate| rate.at(q.amount, exact_in))
            }
        }
        .ok_or(Refusal::NoDepth)
    }

    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        if q.mode != Mode::ExactIn {
            return 0;
        }
        self.sides(q).map_or(0, |sides| {
            let (reserve_in, reserve_out, fees) =
                (sides.reserve_in, sides.reserve_out, self.fees());
            match &sides.stable {
                None => price::small_trade_bound(q.amount, reserve_in, reserve_out, fees),
                Some((amp, invariant)) => stable::small_trade_bound(
                    *amp,
                    q.amount,
                    reserve_in,
                    reserve_out,
                    invariant.d,
                    fees,
                ),
            }
        })
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            SwapPool::open(self.deploy, self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The reserves, the validated pool mint, and a stable pool's invariant
    /// each way.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| {
            let reserves = self.tracked_reserves(accounts)?;
            Ok(Standing {
                reserves,
                invariants: [true, false].map(|base_in| self.invariant(&reserves, base_in)),
            })
        });
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let (gives, receives, vault_in, vault_out) =
            if req.input == self.base.mint && req.output == self.quote.mint {
                (
                    &self.base,
                    &self.quote,
                    self.state.vault_a,
                    self.state.vault_b,
                )
            } else if req.input == self.quote.mint && req.output == self.base.mint {
                (
                    &self.quote,
                    &self.base,
                    self.state.vault_b,
                    self.state.vault_a,
                )
            } else {
                return Err(Decline::Layout("the mints are not the pool's"));
            };
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        if self.deploy.curve(&self.state).is_none() {
            return Err(Decline::Layout(UNPROVED_SHAPE));
        }
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source =
            pda::ata(&req.trader, &gives.token_program, &gives.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &receives.token_program, &receives.mint).ok_or(no_address)?;
        let swap = trade::swap(
            self.deploy.info.program,
            &trade::Accounts {
                pool: self.key,
                authority: self.authority,
                vault_in,
                vault_out,
                pool_mint: self.state.pool_mint,
                fee_account: self.state.fee_account,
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
        // A stable curve's compute goes by the turns its price takes.
        let turns = match self.sides(&Query {
            accounts,
            clock,
            input: req.input,
            amount: req.amount_in,
            mode: req.mode,
            walk: req.walk,
        }) {
            Ok(sides) => {
                let priced = self.swapped(&sides, req.amount_in);
                let priced = priced.as_ref().map(|(priced, turns)| (priced, *turns));
                self.turns(&sides, priced, req.input == self.base.mint)
            }
            Err(Refusal::NotHeld(key)) => return Err(Decline::NotHeld(key)),
            Err(Refusal::Absent(key)) => return Err(Decline::Absent(key)),
            Err(_) => None,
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
            compute_units: self.compute_units(turns),
        })
    }
}
