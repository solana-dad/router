//! **A pool, opened**: what its account said when it was written. A quote
//! reads the pool's two vaults and the account the admin's share of the
//! fee goes to on the output's side, once for a state that stands
//! ([`Pool::work_out`]), with the invariant of the two reserves at the
//! target amplification worked out with them; a leg reads the same and
//! derives the wallets' two token accounts.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::{account as token_account, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{PoolState, Token};
use crate::price::{self, Invariant, Swapped};
use crate::program::{self, PROGRAM};
use crate::trade;
use crate::INFO;

/// **What a swap is declared at**: a model of what its instruction burns,
/// measured on the venue's program on every recorded case, both ways, from
/// an atom to the most a vault takes. Most of a swap is Newton's method,
/// twice, in 192-bit integers: the declaration is a base, a cost for each
/// turn of the invariant's loop and one for each turn of the new
/// reserve's, a fifth over what was measured at least. The bench measured
/// about 15,500 units around the loops, 4,600 to 5,300 a turn of the
/// invariant and 2,050 to 2,600 a turn of the reserve, the larger the
/// numbers the more: 76 swaps on six pools burnt 32,810 to 187,136, and
/// were declared 1.24 to 1.43 times that.
const BASE_COMPUTE_UNITS: u32 = 18_000;
const D_TURN_COMPUTE_UNITS: u32 = 7_000;
const Y_TURN_COMPUTE_UNITS: u32 = 3_100;
/// The most a swap may be declared at and still be quoted: what a
/// transaction's whole compute leaves once the assembler adds its fifth.
/// The invariant of a pool all on one side can take every one of its 256
/// turns, past that.
const MOST_QUOTED_COMPUTE_UNITS: u32 = 1_400_000 / 6 * 5;
/// Where the turns are not known (the vaults not held, or no price): the
/// whole of a transaction.
const MOST_COMPUTE_UNITS: u32 = 1_400_000;

const PAUSED: &str = "the pool is paused";
const BEYOND_A_TRANSACTION: &str =
    "a swap whose Newton's method burns more compute than a transaction gives it";
const NO_SWAP: &str = "the program's arithmetic has no answer for the pool";

/// **The reserves a swap is priced on**: the two vaults' balances.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reserves {
    pub a: u64,
    pub b: u64,
}

/// **What a pool's quotes read**, each as it is refused: the reserves,
/// whether each side's admin-fee account takes a transfer, and the
/// invariant of each direction at the target amplification.
#[derive(Debug, Clone)]
struct Read {
    reserves: Result<Reserves, Refusal>,
    admin: [Result<(), Refusal>; 2],
    target: [Option<Invariant>; 2],
}

/// A pool, opened.
///
/// # What a pool keeps across its states
///
/// The authority of its vaults, derived once from the pool's address and
/// nonce: a pool opened again ([`Pool::reopen`]) carries it over while the
/// account states the same nonce, and derives nothing.
#[derive(Debug, Clone)]
pub struct SaberPool {
    key: Address,
    state: PoolState,
    authority: Address,
    a: Side,
    b: Side,
    worked: Worked<Read>,
}

impl SaberPool {
    /// **The pool at `key`, from what `accounts` hold of it**: its own
    /// account. What [`dad_venue::Venue::open`] opens, as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<SaberPool, Refusal> {
        SaberPool::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        kept: Option<&SaberPool>,
    ) -> Result<SaberPool, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        if state.a.mint == state.b.mint {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        if state.a.vault == state.b.vault {
            return Err(Refusal::Degenerate("the pool's two vaults are one"));
        }
        let authority = match kept.filter(|kept| kept.state.nonce == state.nonce) {
            Some(kept) => kept.authority,
            None => program::authority(&key, state.nonce).ok_or(Refusal::Degenerate(
                "the pool's nonce gives its vaults no authority",
            ))?,
        };
        // The program reads its vaults as the token program's accounts and
        // transfers through it alone: SOL is traded wrapped.
        let side = |mint: Address| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            native: false,
        };
        Ok(SaberPool {
            key,
            authority,
            a: side(state.a.mint),
            b: side(state.b.mint),
            state,
            worked: Worked::NONE,
        })
    }

    /// The pool's account, as it was opened.
    pub fn state(&self) -> &PoolState {
        &self.state
    }

    /// **The reserves a swap is priced on now**, from the pool's two
    /// vaults as the caller holds them.
    pub fn tracked_reserves(&self, accounts: &dyn Accounts) -> Result<Reserves, Refusal> {
        Ok(Reserves {
            a: self.vault(accounts, &self.state.a)?,
            b: self.vault(accounts, &self.state.b)?,
        })
    }

    /// The balance of a vault of the pool: a token account of its side's
    /// mint, held by the pool's authority, not frozen.
    fn vault(&self, accounts: &dyn Accounts, token: &Token) -> Result<u64, Refusal> {
        let account = accounts.owned(&token.vault, &TOKEN_PROGRAM)?;
        let account = token_account::decode(&account.data, &TOKEN_PROGRAM).ok_or(
            Refusal::Degenerate("a vault of the pool is not a token account"),
        )?;
        if account.mint != token.mint {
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

    /// Whether the account the admin's share of a fee in `token` goes to
    /// takes the transfer the program makes at every swap, of nothing
    /// too: a token account of that mint, not frozen.
    fn admin_fees(accounts: &dyn Accounts, token: &Token) -> Result<(), Refusal> {
        let account = accounts.owned(&token.admin_fees, &TOKEN_PROGRAM)?;
        let account = token_account::decode(&account.data, &TOKEN_PROGRAM).ok_or(
            Refusal::Degenerate("the pool's admin-fee account is not a token account"),
        )?;
        if account.mint != token.mint {
            return Err(Refusal::Degenerate(
                "the pool's admin-fee account is of another mint",
            ));
        }
        if account.frozen {
            return Err(Refusal::Inactive("the pool's admin-fee account is frozen"));
        }
        Ok(())
    }

    fn read(&self, accounts: &dyn Accounts) -> Read {
        let reserves = self.tracked_reserves(accounts);
        let target = match &reserves {
            Ok(r) => [
                price::invariant(self.state.amp.target, r.a, r.b),
                price::invariant(self.state.amp.target, r.b, r.a),
            ],
            Err(_) => [None, None],
        };
        Read {
            reserves,
            admin: [
                Self::admin_fees(accounts, &self.state.a),
                Self::admin_fees(accounts, &self.state.b),
            ],
            target,
        }
    }

    /// `true` for a swap that gives A.
    fn a_in(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.a.mint {
            Ok(true)
        } else if *input == self.b.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// **What a swap of `q` meets**, in the contract's order: zero, the
    /// mint, the pause, the amplification at the clock, the reserves in
    /// and out, the output's admin-fee account; with the invariant of the
    /// two in that order.
    fn sides(&self, q: &Query<'_>) -> Result<Sides, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let a_in = self.a_in(&q.input)?;
        if self.state.paused {
            return Err(Refusal::Inactive(PAUSED));
        }
        let amp = price::amp_at(&self.state.amp, q.clock.unix_timestamp)
            .ok_or(Refusal::Degenerate(NO_SWAP))?;
        let worked = self.worked.at(q.accounts);
        let read;
        let read = match worked {
            Some(read) => read,
            None => {
                read = self.read(q.accounts);
                &read
            }
        };
        let reserves = read.reserves.clone()?;
        let (source, destination) = if a_in {
            (reserves.a, reserves.b)
        } else {
            (reserves.b, reserves.a)
        };
        read.admin[usize::from(a_in)].clone()?;
        let at_target = q.clock.unix_timestamp >= self.state.amp.stop;
        let d = match read.target[usize::from(!a_in)] {
            Some(d) if at_target => Some(d),
            _ if at_target => None,
            _ => price::invariant(amp, source, destination),
        };
        Ok(Sides {
            amp,
            source,
            destination,
            d,
        })
    }

    /// **The swap of `q`, priced whole**, or why there is none.
    pub fn swapped(&self, q: &Query<'_>) -> Result<Swapped, Refusal> {
        let sides = self.sides(q)?;
        let d = sides.d.ok_or(Refusal::NoDepth)?;
        price::exact_in(
            sides.amp,
            q.amount,
            sides.source,
            sides.destination,
            &d,
            &self.state.fees,
        )
        .ok_or(Refusal::NoDepth)
    }

    /// The compute of a swap before its new reserve's turns: the base and
    /// the invariant's.
    fn invariant_units(d: &Invariant) -> u32 {
        BASE_COMPUTE_UNITS.saturating_add(D_TURN_COMPUTE_UNITS.saturating_mul(u32::from(d.turns)))
    }

    /// **The compute a swap is declared at**, by the turns its two loops
    /// take.
    pub fn compute_units(swapped: &Swapped) -> u32 {
        BASE_COMPUTE_UNITS
            .saturating_add(D_TURN_COMPUTE_UNITS.saturating_mul(u32::from(swapped.d_turns)))
            .saturating_add(Y_TURN_COMPUTE_UNITS.saturating_mul(u32::from(swapped.y_turns)))
    }
}

/// What a swap meets: the amplification, the reserves in and out, and
/// their invariant in that order, where the program finds one.
struct Sides {
    amp: u64,
    source: u64,
    destination: u64,
    d: Option<Invariant>,
}

impl Pool for SaberPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        Pair {
            base: self.a,
            quote: self.b,
        }
    }

    /// The pool's two vaults, and the admin-fee account of the output's
    /// side.
    fn reads(&self, input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let out = if *input == self.a.mint {
            &self.state.b
        } else {
            &self.state.a
        };
        vec![self.state.a.vault, self.state.b.vault, out.admin_fees]
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let sides = self.sides(q)?;
        // The program has no pinned output: nothing to price that way.
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        let d = sides.d.ok_or(Refusal::NoDepth)?;
        let swapped = price::exact_in(
            sides.amp,
            q.amount,
            sides.source,
            sides.destination,
            &d,
            &self.state.fees,
        )
        .ok_or(Refusal::NoDepth)?;
        if SaberPool::compute_units(&swapped) > MOST_QUOTED_COMPUTE_UNITS {
            return Err(Refusal::Unsupported(BEYOND_A_TRANSACTION));
        }
        if swapped.out == 0 {
            return Err(Refusal::NoDepth);
        }
        let output = if q.input == self.a.mint {
            self.b.mint
        } else {
            self.a.mint
        };
        Ok(Quoted {
            amount: swapped.out,
            fee_amount: swapped.fee,
            fee_mint: output,
            walk_steps: None,
        })
    }

    /// Refused as a quote is for the pool's state, never for the amount or
    /// the mode.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let sides = self.sides(q)?;
        let d = sides.d.ok_or(Refusal::NoDepth)?;
        // An invariant whose turns alone burn past a transaction leaves no
        // swap that way at any amount.
        if SaberPool::invariant_units(&d) > MOST_QUOTED_COMPUTE_UNITS {
            return Err(Refusal::Unsupported(BEYOND_A_TRANSACTION));
        }
        price::at_spot(
            sides.amp,
            q.amount,
            sides.source,
            sides.destination,
            d.d,
            &self.state.fees,
            q.mode == Mode::ExactIn,
        )
        .ok_or(Refusal::NoDepth)
    }

    /// **The small-trade bound**: the program's invariant is Newton's,
    /// settled at a difference of one, so the output's reserve can stand
    /// over the point of the curve it solves for the input's reserve; a
    /// swap is paid that much over the slope, less the atom it keeps, and
    /// one more for the rounding of the new reserve. Nothing for an amount
    /// of the output: the program pins none. Nothing where there is no
    /// answer.
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        if q.mode == Mode::ExactOut {
            return 0;
        }
        let Ok(sides) = self.sides(q) else {
            return 0;
        };
        let Some(d) = sides
            .d
            .filter(|d| SaberPool::invariant_units(d) <= MOST_QUOTED_COMPUTE_UNITS)
        else {
            return 0;
        };
        match price::other(sides.amp, sides.source, d.d) {
            Some((y0, _)) => sides.destination.saturating_sub(y0).saturating_add(1),
            None => 0,
        }
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            SaberPool::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The reserves, the admin-fee accounts and the invariant at the
    /// target amplification, which are all a quote reads and works out
    /// before its own turns.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.read(accounts));
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let (a_in, gives, receives) = if req.input == self.a.mint && req.output == self.b.mint {
            (true, &self.a, &self.b)
        } else if req.input == self.b.mint && req.output == self.a.mint {
            (false, &self.b, &self.a)
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        if self.state.paused {
            return Err(Refusal::Inactive(PAUSED).into());
        }
        // The swap is priced again for the turns its compute is declared
        // at; a swap the program would refuse is no leg.
        let swapped = self.swapped(&Query {
            accounts,
            clock,
            input: req.input,
            amount: req.amount_in,
            mode: Mode::ExactIn,
            walk: Walk::WIDEST,
        });
        let compute_units = match swapped {
            Ok(swapped) => SaberPool::compute_units(&swapped),
            Err(_) => MOST_COMPUTE_UNITS,
        };
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source =
            pda::ata(&req.trader, &gives.token_program, &gives.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &receives.token_program, &receives.mint).ok_or(no_address)?;
        let (token_in, token_out) = if a_in {
            (&self.state.a, &self.state.b)
        } else {
            (&self.state.b, &self.state.a)
        };
        let swap = trade::swap(
            &trade::Accounts {
                pool: self.key,
                authority: self.authority,
                trader: req.trader,
                source,
                vault_in: token_in.vault,
                vault_out: token_out.vault,
                destination,
                admin_fees: token_out.admin_fees,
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
            compute_units,
        })
    }
}
