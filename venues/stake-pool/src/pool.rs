//! **A pool, opened**: its lamports, its tokens and its fees, as its account
//! said them when it was written, and whether the account of its fees takes
//! them, read then too. A quote reads the list of its validators and its
//! reserve (what a withdrawal can be paid from), and a Token-2022 mint
//! (what its transfers do), once for a state that stands
//! ([`Pool::work_out`]); a leg reads nothing and derives the account of
//! who trades.

use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::mint::{movable_fee, MintOf};
use dad_token::{account as token_account, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Held, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted,
    Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{at_stake, Fee, StakePool};
use crate::price::{Filled, Rate, Way};
use crate::program::authority;
use crate::trade;

/// **What a swap is declared at**: a fifth over the most the bench measured
/// on every recorded pool at every size, by way and by token program.
const DEPOSIT_COMPUTE_UNITS: u32 = 20_000;
const WITHDRAW_COMPUTE_UNITS: u32 = 26_500;
/// What the calls of Token-2022 burn over that.
const TOKEN_2022_COMPUTE_UNITS: u32 = 7_000;

const STALE: &str = "the pool has not counted its stake this epoch";
const SIGNED: &str = "a swap this way wants the signature of the pool's authority";
const NO_RATE: &str = "the pool has nothing in it";
const NOT_ITS_OWN: &str = "an account of the pool is not the one it says";
const TRANSFER_FEE: &str = "a mint that withholds a fee on transfers";

/// **What a pool's quotes read**, each as it is refused: whether its mint
/// is one the module prices, and what its reserve can pay.
#[derive(Debug, Clone)]
struct Read {
    mint: Result<(), Refusal>,
    pays: Result<u64, Refusal>,
}

/// Whether the account of the pool's fees takes them: a token account of
/// its mint that is not frozen. Where it is not one the program charges a
/// withdrawal nothing, and cannot run a deposit that has a fee to mint.
fn fees_go(state: &StakePool, accounts: &dyn Accounts) -> Result<bool, Refusal> {
    match accounts.get(&state.fee_account) {
        Held::NotHeld => Err(Refusal::NotHeld(state.fee_account)),
        Held::Absent => Ok(false),
        Held::Present(account) => Ok(account.owner == state.token_program
            && token_account::decode(&account.data, &state.token_program)
                .is_some_and(|account| account.mint == state.mint && !account.frozen)),
    }
}

/// A stake pool, opened.
#[derive(Debug, Clone)]
pub struct OpenPool {
    info: &'static Info,
    key: Address,
    state: StakePool,
    authority: Address,
    /// Whether the account of its fees takes them.
    fees_go: bool,
    worked: Worked<Read>,
}

impl OpenPool {
    /// **The pool at `key`, from what `accounts` hold of it**: its own
    /// account and the one of its fees. What [`dad_venue::Venue::open`] opens, as its own type;
    /// `info` is its deploy's.
    pub fn at(
        info: &'static Info,
        key: Address,
        accounts: &dyn Accounts,
    ) -> Result<OpenPool, Refusal> {
        OpenPool::open(info, key, accounts, None)
    }

    fn open(
        info: &'static Info,
        key: Address,
        accounts: &dyn Accounts,
        before: Option<&OpenPool>,
    ) -> Result<OpenPool, Refusal> {
        // Only an account the venue's program owns is opened.
        let program = info.program;
        let account = accounts.owned(&key, &program)?;
        let state = StakePool::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a stake pool"))?;
        if state.mint == WRAPPED_SOL_MINT {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        if ![TOKEN_PROGRAM, TOKEN_2022_PROGRAM].contains(&state.token_program) {
            return Err(Refusal::Degenerate("a token of no token program"));
        }
        // Derived once: its bump is written once.
        let authority = match before.filter(|before| before.state.bump == state.bump) {
            Some(before) => before.authority,
            None => authority(&key, state.bump, &program).ok_or(Refusal::Degenerate(
                "the pool's authority cannot be derived",
            ))?,
        };
        Ok(OpenPool {
            info,
            key,
            fees_go: fees_go(&state, accounts)?,
            state,
            authority,
            worked: Worked::NONE,
        })
    }

    /// The pool's account, as it was opened.
    pub fn state(&self) -> &StakePool {
        &self.state
    }

    /// A mint the module prices: one that is not paused, and moves whole
    /// with no program called on the transfer.
    fn priced(&self, accounts: &dyn Accounts) -> Result<(), Refusal> {
        if self.state.token_program == TOKEN_PROGRAM {
            return Ok(());
        }
        let mint = accounts.owned(&self.state.mint, &self.state.token_program)?;
        match movable_fee(&mint.data, MintOf::Pool)?.filter(|fee| fee.charges(None)) {
            Some(_) => Err(Refusal::Unsupported(TRANSFER_FEE)),
            None => Ok(()),
        }
    }

    /// **What the reserve can pay**: the pool's lamports that are not at
    /// its validators, which leave the reserve's rent out. The reserve's own
    /// lamports are never read; whatever they hold over that count (what
    /// someone sent it) is left there.
    fn pays(&self, accounts: &dyn Accounts) -> Result<u64, Refusal> {
        let list = accounts.owned(&self.state.validators, &self.info.program)?;
        let staked = at_stake(&list.data).ok_or(Refusal::Degenerate(NOT_ITS_OWN))?;
        Ok(self.state.lamports.saturating_sub(staked))
    }

    fn read(&self, accounts: &dyn Accounts) -> Read {
        Read {
            mint: self.priced(accounts),
            pays: self.pays(accounts),
        }
    }

    /// Whether a deposit's fee is shared with its referrer.
    fn refers(&self) -> bool {
        let state = &self.state;
        state.referral != 0
            && state.deposit_fee.numerator != 0
            && state.deposit_fee.denominator != 0
    }

    fn way(&self, input: &Address) -> Result<Way, Refusal> {
        if *input == WRAPPED_SOL_MINT {
            Ok(Way::Deposit)
        } else if *input == self.state.mint {
            Ok(Way::Withdraw)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// Whether the pool swaps that way at `clock`: its stake counted this
    /// epoch, and no one's signature wanted.
    fn runs(&self, way: Way, clock: &Clock) -> Result<(), Refusal> {
        let state = &self.state;
        let signs = match way {
            Way::Deposit => state.deposit_authority,
            Way::Withdraw => state.withdraw_authority,
        };
        if signs.is_some() {
            return Err(Refusal::Inactive(SIGNED));
        }
        if state.epoch < clock.epoch {
            return Err(Refusal::Inactive(STALE));
        }
        Ok(())
    }

    /// **What a swap of `q` meets**, in the contract's order: zero, the
    /// mint, the pool's state, its mint, its rate, what its reserve can
    /// pay.
    fn meet(&self, q: &Query<'_>) -> Result<(Way, Rate, u64), Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let way = self.way(&q.input)?;
        self.runs(way, q.clock)?;
        let read;
        let read = match self.worked.at(q.accounts) {
            Some(read) => read,
            None => {
                read = self.read(q.accounts);
                &read
            }
        };
        read.mint.clone()?;
        let state = &self.state;
        let (fee, back) = match way {
            Way::Deposit => (state.deposit_fee, state.referral),
            Way::Withdraw if self.fees_go => (state.withdraw_fee, 0),
            Way::Withdraw => (
                Fee {
                    numerator: 0,
                    denominator: 0,
                },
                0,
            ),
        };
        let rate = Rate::new(way, state.lamports, state.supply, fee, back)
            .ok_or(Refusal::Inactive(NO_RATE))?;
        Ok((way, rate, read.pays.clone()?))
    }

    /// Whether the pool takes a swap of `amount` that comes to `filled`.
    fn takes(&self, way: Way, amount: u64, filled: &Filled, pays: u64) -> bool {
        let state = &self.state;
        match way {
            // Its two counts are a `u64` each.
            Way::Deposit => {
                state.lamports.checked_add(amount).is_some()
                    && state.supply.checked_add(filled.moved).is_some()
                    && (self.fees_go || filled.fee == 0)
            }
            Way::Withdraw => filled.out <= pays && filled.moved <= state.supply,
        }
    }
}

impl Pool for OpenPool {
    /// A deposit whose fee is shared with its referrer has no least output.
    fn requires_swap_program(&self, _input: &Address, _mode: Mode) -> bool {
        self.refers()
    }

    fn info(&self) -> &'static Info {
        self.info
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        Pair {
            base: Side {
                mint: self.state.mint,
                token_program: self.state.token_program,
                native: false,
            },
            quote: Side {
                mint: WRAPPED_SOL_MINT,
                token_program: TOKEN_PROGRAM,
                native: true,
            },
        }
    }

    /// The list of its validators, and a Token-2022 mint (what its transfers
    /// do).
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let state = &self.state;
        let mut reads = vec![state.validators];
        if state.token_program != TOKEN_PROGRAM {
            reads.push(state.mint);
        }
        reads
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let (way, rate, pays) = self.meet(q)?;
        // The program has no pinned output: nothing to price that way.
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        let filled = rate
            .filled(q.amount)
            .filter(|filled| self.takes(way, q.amount, filled, pays))
            .ok_or(Refusal::NoDepth)?;
        Ok(Quoted {
            amount: filled.out,
            fee_amount: filled.fee,
            fee_mint: self.state.mint,
            walk_steps: None,
        })
    }

    /// Refused as a quote is for the pool's state, never for the amount or
    /// the mode: `no_depth` where a withdrawal finds the reserve empty.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let (way, rate, pays) = self.meet(q)?;
        if way == Way::Withdraw && pays == 0 {
            return Err(Refusal::NoDepth);
        }
        rate.at_spot(q.amount, q.mode == Mode::ExactIn)
            .ok_or(Refusal::NoDepth)
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            OpenPool::open(self.info, self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The list, the reserve and the mint, which are all a quote reads.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.read(accounts));
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let state = &self.state;
        let way = if req.input == WRAPPED_SOL_MINT && req.output == state.mint {
            Way::Deposit
        } else if req.input == state.mint && req.output == WRAPPED_SOL_MINT {
            Way::Withdraw
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        // Native SOL is paid to the trader's own wallet.
        if way == Way::Withdraw && req.recipient != req.trader {
            return Err(Decline::Recipient("the SOL is paid to who trades"));
        }
        self.runs(way, clock)?;
        // Who a deposit pays, or whose tokens a withdrawal burns.
        let owner = req.recipient;
        let tokens = pda::ata(&owner, &state.token_program, &state.mint)
            .ok_or(Decline::Layout("an address of the swap cannot be derived"))?;
        let swap = trade::swap(
            self.info.program,
            &trade::Accounts {
                pool: self.key,
                authority: self.authority,
                reserve: state.reserve,
                mint: state.mint,
                fee_account: state.fee_account,
                token_program: state.token_program,
                trader: req.trader,
                tokens,
            },
            way,
            req.amount_in,
            // The program would not count the referral's part.
            (way == Way::Withdraw || !self.refers()).then(|| req.min_out()),
        );
        let ((source, input_program), (destination, output_program), units) = match way {
            Way::Deposit => (
                (req.trader, TOKEN_PROGRAM),
                (tokens, state.token_program),
                DEPOSIT_COMPUTE_UNITS,
            ),
            Way::Withdraw => (
                (tokens, state.token_program),
                (req.trader, TOKEN_PROGRAM),
                WITHDRAW_COMPUTE_UNITS,
            ),
        };
        let more = match state.token_program == TOKEN_PROGRAM {
            true => 0,
            false => TOKEN_2022_COMPUTE_UNITS,
        };
        Ok(Leg {
            swap,
            amount_in_at: Some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: input_program,
            output_token_program: output_program,
            before: Vec::new(),
            token_accounts: vec![TokenAccount {
                address: tokens,
                owner,
                mint: state.mint,
                token_program: state.token_program,
            }],
            // A swap creates nothing and extends nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: units + more,
        })
    }
}
