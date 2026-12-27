//! **A pair of the program's one account, opened**: two of its dollars. A
//! quote reads their two accounts and mints, M's mint, and the M that backs
//! each, once for a state that stands ([`Pool::work_out`]); a leg reads
//! nothing.

use std::sync::Arc;

use dad_token::address::TOKEN_2022_PROGRAM;
use dad_token::mint::{self, MintOf};
use dad_token::{account as token_account, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Kept, Leg, LegReq, Mode, Pair, Pool, Query, Quoted,
    Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{index_of_m, Listed, Terms};
use crate::price::{counted, NoIndex, Rate, Swapped, ONE};
use crate::program::{pair_at, Dollar, Yield, M, M_ACCOUNT, POOL, PROGRAM};
use crate::trade;
use crate::INFO;

/// **What a swap is declared at**: a fifth over the most the bench
/// measured.
const COMPUTE_UNITS: u32 = 175_000;

/// A pair, opened.
#[derive(Debug, Clone)]
pub struct MSwapPool {
    /// Its place among the account's pairs.
    place: u16,
    base: &'static Dollar,
    quote: &'static Dollar,
    worked: Worked<Result<Read, Refusal>>,
}

/// What a quote reads of one of the two dollars.
#[derive(Debug, Clone, Copy)]
struct Backed {
    /// What an atom is worth.
    index: u64,
    supply: u64,
    /// The M that backs it.
    m: u64,
}

/// What a quote reads: the base, the quote, and what an atom of M is worth.
#[derive(Debug, Clone, Copy)]
struct Read {
    sides: [Backed; 2],
    m: u64,
}

/// A swap of a query, ready to price.
struct Met {
    rate: Rate,
    from: Backed,
    to: Backed,
}

impl Met {
    /// Whether the M that backs the input, and the two supplies, let the
    /// swap run.
    fn runs(&self, swapped: &Swapped) -> bool {
        swapped.m <= self.from.m
            && swapped.input <= self.from.supply
            && self.to.supply.checked_add(swapped.output).is_some()
    }
}

/// The M account at `key`, which can move what it holds.
fn holds_m(accounts: &dyn Accounts, key: &Address) -> Result<u64, Refusal> {
    let account = accounts.owned(key, &TOKEN_2022_PROGRAM)?;
    let held = token_account::decode(&account.data, &TOKEN_2022_PROGRAM)
        .filter(|held| held.mint == M)
        .ok_or(Refusal::Degenerate("an account of M's is not one"))?;
    match held.frozen {
        true => Err(Refusal::Inactive("an account of M's is frozen")),
        false => Ok(held.amount),
    }
}

impl MSwapPool {
    /// **The pair at `place` of the account at `key`**
    /// ([`pair_at`]). What [`dad_venue::Venue::open`] opens, as its own
    /// type.
    pub fn at(key: Address, place: u16, accounts: &dyn Accounts) -> Result<MSwapPool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let listed = Listed::decode(&account.data)
            .filter(|_| key == POOL)
            .ok_or(Refusal::Degenerate("the account is not the program's own"))?;
        let [base, quote] = pair_at(place).ok_or(Refusal::NotThePool)?;
        if !listed.has(base) || !listed.has(quote) {
            return Err(Refusal::Inactive("the program no longer swaps the dollar"));
        }
        Ok(MSwapPool {
            place,
            base,
            quote,
            worked: Worked::NONE,
        })
    }

    fn backed(dollar: &Dollar, of_m: u64, accounts: &dyn Accounts) -> Result<Backed, Refusal> {
        let own = accounts.owned(&dollar.global, &dollar.program)?;
        let terms = Terms::decode(&own.data, dollar)
            .ok_or(Refusal::Degenerate("a dollar's own account is not one"))?;
        if !terms.lets {
            return Err(Refusal::Inactive("the dollar does not let the program in"));
        }
        let index = match &terms.index {
            None => ONE,
            Some(last) => counted(last, of_m).map_err(|why| match why {
                NoIndex::Refused => Refusal::Inactive("the dollar's program refuses M's index"),
                NoIndex::Shared => {
                    Refusal::Unsupported("the dollar's issuer keeps a part of what M earns")
                }
            })?,
        };
        let mint = accounts.owned(&dollar.mint, &dollar.token_program)?;
        mint::refuse_unmovable(&mint.data, MintOf::Pair)?;
        Ok(Backed {
            index,
            supply: mint::supply(&mint.data)?,
            m: holds_m(accounts, &dollar.vault)?,
        })
    }

    fn read(&self, accounts: &dyn Accounts) -> Result<Read, Refusal> {
        let mint = accounts.owned(&M, &TOKEN_2022_PROGRAM)?;
        mint::refuse_unmovable(&mint.data, MintOf::Pool)?;
        let m = index_of_m(&mint.data)?;
        // What passes through it leaves it as it was.
        holds_m(accounts, &M_ACCOUNT)?;
        Ok(Read {
            sides: [
                MSwapPool::backed(self.base, m, accounts)?,
                MSwapPool::backed(self.quote, m, accounts)?,
            ],
            m,
        })
    }

    /// The two dollars of a swap of `input`: the one burnt first.
    fn way(&self, input: &Address) -> Option<[&'static Dollar; 2]> {
        match *input {
            mint if mint == self.base.mint => Some([self.base, self.quote]),
            mint if mint == self.quote.mint => Some([self.quote, self.base]),
            _ => None,
        }
    }

    /// **What a swap of `q` meets**, in the contract's order: zero, the
    /// mint, what the accounts say.
    fn meet(&self, q: &Query<'_>) -> Result<Met, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let [burnt, _] = self.way(&q.input).ok_or(Refusal::NotThePool)?;
        let read = match self.worked.at(q.accounts) {
            Some(read) => read.clone()?,
            None => self.read(q.accounts)?,
        };
        let [base, quote] = read.sides;
        let (from, to) = match burnt.mint == self.base.mint {
            true => (base, quote),
            false => (quote, base),
        };
        Ok(Met {
            rate: Rate {
                input: from.index,
                output: to.index,
                m: read.m,
            },
            from,
            to,
        })
    }
}

impl Pool for MSwapPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        POOL
    }

    fn pair(&self) -> Pair {
        let side = |dollar: &Dollar| Side {
            mint: dollar.mint,
            token_program: dollar.token_program,
            native: false,
        };
        Pair {
            base: side(self.base),
            quote: side(self.quote),
        }
    }

    /// The instruction carries no least output: a swap goes through the
    /// `swap` program, which holds what is received to one.
    fn requires_swap_program(&self, _input: &Address, _mode: Mode) -> bool {
        true
    }

    /// A dollar worth more than one is sold as the dollars it is worth when
    /// it is quoted: once M has earned, fewer atoms are worth them, by what
    /// M earns between the quote and the swap.
    fn keeps_input(&self, q: &Query<'_>) -> Kept {
        match self.way(&q.input) {
            Some([burnt, _]) if burnt.earns == Yield::Scaled => Kept::Dust,
            _ => Kept::Nothing,
        }
    }

    /// M's mint and the account it passes through, and of each dollar its
    /// own account, its mint and the M that backs it.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let mut reads = vec![M, M_ACCOUNT];
        for dollar in [self.base, self.quote] {
            reads.extend([dollar.global, dollar.mint, dollar.vault]);
        }
        reads
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let met = self.meet(q)?;
        let swapped = match q.mode {
            Mode::ExactIn => met.rate.exact_in(q.amount),
            Mode::ExactOut => met.rate.exact_out(q.amount),
        }
        .filter(|swapped| met.runs(swapped))
        .ok_or(Refusal::NoDepth)?;
        Ok(Quoted {
            amount: match q.mode {
                Mode::ExactIn => swapped.output,
                Mode::ExactOut => swapped.input,
            },
            // The program takes none.
            fee_amount: 0,
            fee_mint: q.input,
            walk_steps: None,
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let met = self.meet(q)?;
        met.rate
            .at_spot(q.amount, q.mode == Mode::ExactIn)
            .filter(|_| met.from.m != 0)
            .ok_or(Refusal::NoDepth)
    }

    /// **The small-trade bound**: selling a dollar worth more than one, an
    /// atom at most ([`Rate::beats_spot_by`]). Nothing any other way.
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        match q.mode {
            Mode::ExactIn => self.meet(q).map_or(0, |met| met.rate.beats_spot_by()),
            Mode::ExactOut => 0,
        }
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(MSwapPool::at(POOL, self.place, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>))
    }

    /// All a quote reads, the two supplies of it.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out_with_supply(accounts, |accounts| self.read(accounts));
    }

    /// **The instruction's amount is of dollars**: the atoms of whichever
    /// side is worth one each. So it pins the output of a sale of the dollar
    /// worth more, for which a route writes the input where the program does
    /// not read it ([`trade::swap`]), and the input of a purchase of it.
    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        const NOT_THE_PAIR: Decline = Decline::Layout("the mints are not the pool's");
        let [from, to] = self.way(&req.input).ok_or(NOT_THE_PAIR)?;
        if req.output != to.mint {
            return Err(NOT_THE_PAIR);
        }
        let account = |owner: Address, dollar: &Dollar| {
            pda::ata(&owner, &dollar.token_program, &dollar.mint)
                .map(|address| TokenAccount {
                    address,
                    owner,
                    mint: dollar.mint,
                    token_program: dollar.token_program,
                })
                .ok_or(Decline::Layout("an address of the swap cannot be derived"))
        };
        let source = account(req.trader, from)?;
        let destination = account(req.recipient, to)?;
        let given = req.mode == Mode::ExactIn;
        let (dollars, unread, at) = match from.earns {
            Yield::Scaled if given => (
                req.amount_out,
                Some(req.amount_in),
                Some(trade::UNREAD_INPUT_AT),
            ),
            Yield::Scaled => (req.amount_out, None, None),
            _ => (req.amount_in, None, given.then_some(trade::DOLLARS_AT)),
        };
        Ok(Leg {
            swap: trade::swap(
                [from, to],
                req.trader,
                [source.address, destination.address],
                dollars,
                unread,
            ),
            amount_in_at: at,
            amount_in_mask: None,
            source: source.address,
            destination: destination.address,
            input_token_program: source.token_program,
            output_token_program: destination.token_program,
            before: Vec::new(),
            token_accounts: vec![source, destination],
            // A swap creates nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_UNITS,
        })
    }
}
