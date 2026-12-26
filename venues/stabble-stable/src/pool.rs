//! **A pool, opened**: what its account said when it was written. The
//! balances a swap is priced on are the pool's own, so the invariant at
//! the target amplification is worked out as the pool opens; a quote
//! reads the vault the pool's tokens sit in (whether it is active), and
//! a Token-2022 mint's extensions, once for a state that stands
//! ([`Pool::work_out`]); a leg reads the vault for the addresses it names
//! and derives the vault's and the wallets' token accounts.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::mint::{movable_fee, token_program_of, MintOf};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{PoolState, VaultState};
use crate::price::{self, Invariant, Sides, Swapped};
use crate::program::{self, PROGRAM, VAULT_PROGRAM};
use crate::trade;
use crate::INFO;

/// **What a swap is declared at**: a model of what its instruction burns,
/// measured on the venue's program on every recorded case, both ways, from
/// an atom to the most a pool takes. The program works the invariant out
/// again at every swap: the declaration is a base, a cost for each turn of
/// the invariant's loop and one for each turn of the new balance's. 84
/// swaps on six pools of two tokens burnt 66,274 to 215,153 units (two to
/// fifteen turns of the invariant, two to eleven of the balance), and were
/// declared 1.20 to 1.52 times that. Both loops' every turn is 1,090,000: a
/// transaction holds it. Each token past two costs the swap a step more,
/// and each turn of the invariant's loop another: 350 swaps on four pools
/// of three to five tokens burnt 69,700 to 114,992, declared 1.29 to 1.65
/// times that.
const BASE_COMPUTE_UNITS: u32 = 66_000;
const D_TURN_COMPUTE_UNITS: u32 = 13_500;
const Y_TURN_COMPUTE_UNITS: u32 = 2_500;
const TOKEN_COMPUTE_UNITS: u32 = 4_000;
const D_TURN_TOKEN_COMPUTE_UNITS: u32 = 3_000;
/// Where the turns are not known: both loops' every turn.
const MOST_COMPUTE_UNITS: u32 = BASE_COMPUTE_UNITS
    + D_TURN_COMPUTE_UNITS * price::TURNS as u32
    + Y_TURN_COMPUTE_UNITS * price::TURNS as u32;

const PAUSED: &str = "the pool is paused";
const VAULT_PAUSED: &str = "the pool's vault is paused";
const TRANSFER_FEE: &str = "a mint that withholds a fee on transfers";
const NO_SWAP: &str = "the program's arithmetic has no answer for the pool";

/// **What a pool's quotes read**, each as it is refused: the vault, and
/// whether each side's mint is one the module prices.
#[derive(Debug, Clone)]
struct Read {
    vault: Result<VaultState, Refusal>,
    mints: [Result<(), Refusal>; 2],
}

/// A pool, opened.
///
/// # What a pool keeps across its states
///
/// The token programs of its two mints, read once, and the address its
/// vault signs as, derived at its first leg: a pool opened again
/// ([`Pool::reopen`]) carries them over, its mints being written once.
#[derive(Debug, Clone)]
pub struct StabblePool {
    key: Address,
    /// Which of the pool's pairs this is, where it has more than one.
    place: u16,
    state: PoolState,
    a: Side,
    b: Side,
    /// The invariant at the target amplification, of the balances the
    /// account states: what every swap after the ramp is priced on.
    target: Option<Invariant>,
    worked: Worked<Read>,
    /// The vault's authority: a leg derives it again only where the vault
    /// states another.
    authority: program::Authority,
}

impl StabblePool {
    /// **The pool at `key` on its pair at `place`, from what `accounts`
    /// hold of it**: its own account and the pair's two mints. What [`dad_venue::Venue::open`] opens,
    /// as its own type.
    pub fn at(key: Address, place: u16, accounts: &dyn Accounts) -> Result<StabblePool, Refusal> {
        StabblePool::open(key, place, accounts, None)
    }

    fn open(
        key: Address,
        place: u16,
        accounts: &dyn Accounts,
        kept: Option<&StabblePool>,
    ) -> Result<StabblePool, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data, place).ok_or(Refusal::Degenerate(
            "the account is not a pool of two to five tokens, or has no such pair",
        ))?;
        if state.a.mint == state.b.mint {
            return Err(Refusal::Degenerate("the pair's two mints are one"));
        }
        let side = |mint: Address, kept: Option<&Side>| -> Result<Side, Refusal> {
            let token_program = match kept.filter(|kept| kept.mint == mint) {
                Some(kept) => kept.token_program,
                None => token_program_of(accounts, &mint)?,
            };
            // The program moves token accounts only: SOL is traded
            // wrapped.
            Ok(Side {
                mint,
                token_program,
                native: false,
            })
        };
        let a = side(state.a.mint, kept.map(|k| &k.a))?;
        let b = side(state.b.mint, kept.map(|k| &k.b))?;
        Ok(StabblePool {
            key,
            place,
            target: price::invariant(state.amp.target, state.balances()),
            state,
            a,
            b,
            worked: Worked::NONE,
            authority: kept.map(|kept| kept.authority.clone()).unwrap_or_default(),
        })
    }

    /// The pool's account, as it was opened.
    pub fn state(&self) -> &PoolState {
        &self.state
    }

    fn vault(&self, accounts: &dyn Accounts) -> Result<VaultState, Refusal> {
        let account = accounts.owned(&self.state.vault, &VAULT_PROGRAM)?;
        VaultState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the pool's vault is not a vault"))
    }

    /// A mint the module prices: one that is not paused, and moves whole
    /// with no program called on the transfer.
    fn priced(accounts: &dyn Accounts, side: &Side) -> Result<(), Refusal> {
        if side.token_program == TOKEN_PROGRAM {
            return Ok(());
        }
        let mint = accounts.owned(&side.mint, &side.token_program)?;
        match movable_fee(&mint.data, MintOf::Pool)?.filter(|fee| fee.charges(None)) {
            Some(_) => Err(Refusal::Unsupported(TRANSFER_FEE)),
            None => Ok(()),
        }
    }

    fn read(&self, accounts: &dyn Accounts) -> Read {
        Read {
            vault: self.vault(accounts),
            mints: [
                Self::priced(accounts, &self.a),
                Self::priced(accounts, &self.b),
            ],
        }
    }

    /// The sides of a swap that gives `input`.
    fn sides(&self, input: &Address) -> Result<Sides<'_>, Refusal> {
        let (a, b) = (&self.state.a, &self.state.b);
        let [first, second] = self.state.places.map(usize::from);
        let (gives, receives, places) = if *input == a.mint {
            (a, b, [first, second])
        } else if *input == b.mint {
            (b, a, [second, first])
        } else {
            return Err(Refusal::NotThePool);
        };
        Ok(Sides {
            gives,
            receives,
            places,
            balances: self.state.balances(),
        })
    }

    /// **What a swap of `q` meets**, in the contract's order: zero, the
    /// mint, the pause, the vault and its pause, the mints, the
    /// amplification at the clock; with the invariant there.
    fn meet(&self, q: &Query<'_>) -> Result<(Sides<'_>, u64, Option<Invariant>), Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let sides = self.sides(&q.input)?;
        if !self.state.active {
            return Err(Refusal::Inactive(PAUSED));
        }
        let read;
        let read = match self.worked.at(q.accounts) {
            Some(read) => read,
            None => {
                read = self.read(q.accounts);
                &read
            }
        };
        let vault = read.vault.clone()?;
        if !vault.active {
            return Err(Refusal::Inactive(VAULT_PAUSED));
        }
        read.mints[0].clone()?;
        read.mints[1].clone()?;
        let amp = price::amp_at(&self.state.amp, q.clock.unix_timestamp)
            .ok_or(Refusal::Degenerate(NO_SWAP))?;
        let d = if amp == self.state.amp.target {
            self.target
        } else {
            price::invariant(amp, self.state.balances())
        };
        Ok((sides, amp, d))
    }

    /// **The swap of `q`, priced whole**, or why there is none.
    pub fn swapped(&self, q: &Query<'_>) -> Result<Swapped, Refusal> {
        let (sides, amp, d) = self.meet(q)?;
        let d = d.ok_or(Refusal::NoDepth)?;
        price::exact_in(amp, q.amount, &sides, &d, self.state.fee).ok_or(Refusal::NoDepth)
    }

    /// **The compute a swap is declared at**, by the turns its two loops
    /// take and the pool's tokens.
    pub fn compute_units(&self, swapped: &Swapped) -> u32 {
        let more = (self.state.balances().len() as u32).saturating_sub(2);
        let d_turn = D_TURN_COMPUTE_UNITS + D_TURN_TOKEN_COMPUTE_UNITS * more;
        (BASE_COMPUTE_UNITS + TOKEN_COMPUTE_UNITS * more)
            .saturating_add(d_turn.saturating_mul(u32::from(swapped.d_turns)))
            .saturating_add(Y_TURN_COMPUTE_UNITS.saturating_mul(u32::from(swapped.y_turns)))
    }
}

impl Pool for StabblePool {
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

    /// The vault, and each Token-2022 mint (what its transfers do).
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let mut reads = vec![self.state.vault];
        for side in [&self.a, &self.b] {
            if side.token_program != TOKEN_PROGRAM {
                reads.push(side.mint);
            }
        }
        reads
    }

    /// The vault many pools sit in: a quote asks only whether it is active.
    fn shared(&self, key: &Address) -> bool {
        *key == self.state.vault
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        // The program has no pinned output: nothing to price that way, for
        // what the pool's state would answer at any amount.
        if q.mode == Mode::ExactOut {
            self.meet(q)?;
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        let swapped = self.swapped(q)?;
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
        let (sides, amp, d) = self.meet(q)?;
        let d = d.ok_or(Refusal::NoDepth)?;
        price::at_spot(
            amp,
            q.amount,
            &sides,
            d.d,
            self.state.fee,
            q.mode == Mode::ExactIn,
        )
        .ok_or(Refusal::NoDepth)
    }

    /// **The small-trade bound**: the program's invariant settles at a
    /// difference of a hundred, so the output's balance can stand over the
    /// point of the curve it solves for the input's balance; a swap is paid
    /// that much over the slope, and one more for the rounding of the new
    /// balance, in the output's atoms rounded up. Nothing for an amount of
    /// the output: the program pins none. Nothing where there is no
    /// answer.
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        if q.mode == Mode::ExactOut {
            return 0;
        }
        let Ok((sides, amp, Some(d))) = self.meet(q) else {
            return 0;
        };
        let token = sides.receives;
        match price::balance(amp, sides.balances, d.d, sides.places[1]) {
            Some((y0, _)) => {
                let over = token.balance.saturating_sub(y0).saturating_add(1);
                if token.up {
                    over.div_ceil(token.factor)
                } else {
                    over.saturating_mul(token.factor)
                }
            }
            None => 0,
        }
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            StabblePool::open(self.key, self.place, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The vault and the mints, which are all a quote reads.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.read(accounts));
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let (gives, receives) = if req.input == self.a.mint && req.output == self.b.mint {
            (&self.a, &self.b)
        } else if req.input == self.b.mint && req.output == self.a.mint {
            (&self.b, &self.a)
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        if !self.state.active {
            return Err(Refusal::Inactive(PAUSED).into());
        }
        let vault = self.vault(accounts)?;
        if !vault.active {
            return Err(Refusal::Inactive(VAULT_PAUSED).into());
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
            Ok(swapped) => self.compute_units(&swapped),
            Err(_) => MOST_COMPUTE_UNITS,
        };
        let no_address = || Decline::Layout("an address of the swap cannot be derived");
        let vault_authority = self
            .authority
            .of(&self.state.vault, vault.authority_bump)
            .ok_or_else(no_address)?;
        let accounts = trade::accounts_of(
            req.trader,
            req.recipient,
            gives,
            receives,
            self.key,
            self.state.vault,
            &vault,
            vault_authority,
        )
        .ok_or_else(no_address)?;
        let (source, destination) = (accounts.source, accounts.destination);
        // The limit is the request's own.
        let swap = trade::swap(&accounts, req.amount_in, req.min_out());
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
