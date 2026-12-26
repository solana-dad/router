//! **A pool, opened**: what its account said when it was written. The
//! balances and weights a swap is priced on are the pool's own; a quote
//! reads the vault the pool's tokens sit in (whether it is active), and a
//! Token-2022 mint's extensions, once for a state that stands
//! ([`Pool::work_out`]); a leg reads the vault for the addresses it names
//! and derives the vault's and the wallets' token accounts.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::mint::{movable_fee, token_program_of, MintOf};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};
use dad_venue_stabble_stable::accounts::VaultState;
use dad_venue_stabble_stable::program::Authority;
use dad_venue_stabble_stable::trade;

use crate::accounts::PoolState;
use crate::price::{self, Sides, Steps, Swapped};
use crate::program::{PROGRAM, VAULT_PROGRAM};
use crate::INFO;

/// **What a swap is declared at**: a model of what its instruction burns,
/// measured on the venue's program on every recorded case, both ways: a
/// base, and a cost for each root and each product of the power where it
/// is raised in the binary fixed point. Swaps whose power took no root
/// burnt 30,408 to 43,194 units (a mint of Token-2022 the most), one root
/// or two 48,251 to 67,601, the thirty of a weight over another that is no
/// binary fraction, as a third, 319,775 to 347,349; each is declared 1.2 to
/// 1.9 times that.
const BASE_COMPUTE_UNITS: u32 = 58_000;
const ROOT_COMPUTE_UNITS: u32 = 12_000;
const PRODUCT_COMPUTE_UNITS: u32 = 200;
/// Where the steps are not known: a power of thirty roots and as many
/// products, more than any weight of the program's takes.
const MOST_COMPUTE_UNITS: u32 =
    BASE_COMPUTE_UNITS + 30 * ROOT_COMPUTE_UNITS + 40 * PRODUCT_COMPUTE_UNITS;

const PAUSED: &str = "the pool is paused";
const VAULT_PAUSED: &str = "the pool's vault is paused";
const TRANSFER_FEE: &str = "a mint that withholds a fee on transfers";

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
pub struct WeightedPool {
    key: Address,
    /// Which of the pool's pairs this is, where it has more than one.
    place: u16,
    state: PoolState,
    a: Side,
    b: Side,
    worked: Worked<Read>,
    authority: Authority,
}

impl WeightedPool {
    /// **The pool at `key` on its pair at `place`, from what `accounts`
    /// hold of it**: its own account and the pair's two mints. What
    /// [`dad_venue::Venue::open`] opens, as its own type.
    pub fn at(key: Address, place: u16, accounts: &dyn Accounts) -> Result<WeightedPool, Refusal> {
        WeightedPool::open(key, place, accounts, None)
    }

    fn open(
        key: Address,
        place: u16,
        accounts: &dyn Accounts,
        kept: Option<&WeightedPool>,
    ) -> Result<WeightedPool, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data, place).ok_or(Refusal::Degenerate(
            "the account is not a pool of two to four tokens, or has no such pair",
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
        Ok(WeightedPool {
            key,
            place,
            a: side(state.a.mint, kept.map(|k| &k.a))?,
            b: side(state.b.mint, kept.map(|k| &k.b))?,
            state,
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

    /// **The tokens of a swap of `input`**, in the contract's order: zero,
    /// the mint, the pause, the vault and its pause, the mints.
    fn meet(&self, q: &Query<'_>) -> Result<Sides<'_>, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let sides = if q.input == self.a.mint {
            Sides {
                input: &self.state.a,
                output: &self.state.b,
            }
        } else if q.input == self.b.mint {
            Sides {
                input: &self.state.b,
                output: &self.state.a,
            }
        } else {
            return Err(Refusal::NotThePool);
        };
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
        if !read.vault.clone()?.active {
            return Err(Refusal::Inactive(VAULT_PAUSED));
        }
        read.mints[0].clone()?;
        read.mints[1].clone()?;
        Ok(sides)
    }

    /// **The swap of `q`, priced whole**, or why there is none.
    pub fn swapped(&self, q: &Query<'_>) -> Result<Swapped, Refusal> {
        let sides = self.meet(q)?;
        price::exact_in(q.amount, &sides, self.state.fee).ok_or(Refusal::NoDepth)
    }

    /// **The compute a swap is declared at**, by the roots and products
    /// its power took.
    pub fn compute_units(steps: &Steps) -> u32 {
        BASE_COMPUTE_UNITS
            .saturating_add(ROOT_COMPUTE_UNITS.saturating_mul(u32::from(steps.roots)))
            .saturating_add(PRODUCT_COMPUTE_UNITS.saturating_mul(u32::from(steps.products)))
    }
}

impl Pool for WeightedPool {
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
        let sides = self.meet(q)?;
        let swapped = price::exact_in(q.amount, &sides, self.state.fee).ok_or(Refusal::NoDepth)?;
        if swapped.out == 0 {
            return Err(Refusal::NoDepth);
        }
        Ok(Quoted {
            amount: swapped.out,
            fee_amount: swapped.fee,
            fee_mint: sides.output.mint,
            walk_steps: None,
        })
    }

    /// Refused as a quote is for the pool's state, never for the amount or
    /// the mode.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let sides = self.meet(q)?;
        price::at_spot(q.amount, &sides, self.state.fee, q.mode == Mode::ExactIn)
            .ok_or(Refusal::NoDepth)
    }

    /// **The small-trade bound**: the power of a weight ratio other than
    /// one to four is raised in thirty fractional bits, and each of its
    /// roots and products can take it under its exact value by an ulp,
    /// which the output's fall gains of its balance
    /// ([`price::power_bound`]). Nothing for an amount of the output: the
    /// program pins none. Nothing where there is no answer.
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        if q.mode == Mode::ExactOut {
            return 0;
        }
        self.meet(q).map_or(0, |sides| price::power_bound(&sides))
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            WeightedPool::open(self.key, self.place, accounts, Some(self))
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
        // The swap is priced again for the steps its compute is declared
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
            Ok(swapped) => WeightedPool::compute_units(&swapped.steps),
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
        let swap = trade::swap_on(PROGRAM, &accounts, req.amount_in, req.min_out());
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
