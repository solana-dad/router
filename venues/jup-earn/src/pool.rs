//! **A market, opened**: a token and the interest-bearing one issued for
//! it. A quote reads the token's reserve at the lending market, what this
//! market supplied there, the supply of the token it issued and its
//! rewards, once for a state that stands ([`Pool::work_out`]); a leg reads
//! the reserve for the vault it names.

use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::mint::{self, MintOf};
use dad_token::pda;
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};
use dad_venue_juplend::accounts::{Position, Reserve};
use dad_venue_juplend::price::{lets_in, lets_out, unit_prices};
use dad_venue_juplend::program::{rate_model, MARKET_PROGRAM};

use crate::accounts::{Lending, Rewards};
use crate::price::Rate;
use crate::program::{PROGRAM, REWARDS_PROGRAM};
use crate::trade::{self, Fixed, Way};
use crate::INFO;

/// **What a swap is declared at**: over a fifth above the most the bench
/// measured, 72,632 units, for a redemption under Token-2022.
const COMPUTE_UNITS: u32 = 90_000;

const NOT_ITS_OWN: Refusal = Refusal::Degenerate("not the market's own account");
const NO_MINT_PINNED: &str = "the venue pins no interest-bearing token paid";

/// A market, opened.
///
/// # What a market keeps across its states
///
/// The addresses of its accounts and its mints' token program: a market
/// opened again ([`Pool::reopen`]) carries them over while it names the
/// same accounts.
#[derive(Debug, Clone)]
pub struct EarnMarket {
    state: Lending,
    at: Fixed,
    worked: Worked<Result<Read, Refusal>>,
}

/// What a quote reads.
#[derive(Debug, Clone, Copy)]
struct Read {
    reserve: Reserve,
    position: Position,
    rewards: Rewards,
    supply: u64,
}

/// What a swap meets at its second.
struct Now {
    deposit: bool,
    read: Read,
    units: [u128; 2],
    rate: Rate,
    now: u64,
}

/// The accounts a market's own names.
fn named(state: &Lending) -> [Address; 5] {
    let s = state;
    [s.mint, s.share, s.rewards, s.reserve, s.position]
}

impl EarnMarket {
    /// **The market at `key`, from what `accounts` hold of it**: its own
    /// account and its two mints. What [`dad_venue::Venue::open`] opens,
    /// as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<EarnMarket, Refusal> {
        EarnMarket::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        before: Option<&EarnMarket>,
    ) -> Result<EarnMarket, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = Lending::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a market"))?;
        if state.mint == state.share {
            return Err(Refusal::Degenerate("the market's two mints are one"));
        }
        let at = match before.filter(|before| named(&before.state) == named(&state)) {
            Some(before) => before.at,
            None => {
                let token_program = mint::token_program_of(accounts, &state.mint)?;
                // The program calls one token program for both.
                if mint::token_program_of(accounts, &state.share)? != token_program {
                    return Err(Refusal::Unsupported("mints of two token programs"));
                }
                let rate_model = rate_model(&state.mint)
                    .ok_or(Refusal::Degenerate("the rate model cannot be derived"))?;
                Fixed {
                    lending: key,
                    mint: state.mint,
                    share: state.share,
                    token_program,
                    reserve: state.reserve,
                    position: state.position,
                    rate_model,
                    rewards: state.rewards,
                }
            }
        };
        Ok(EarnMarket {
            state,
            at,
            worked: Worked::NONE,
        })
    }

    /// The market's account, as it was opened.
    pub fn state(&self) -> &Lending {
        &self.state
    }

    /// The accounts of its swaps.
    pub fn accounts(&self) -> &Fixed {
        &self.at
    }

    /// **The same market as `accounts` hold it now**, reading its own
    /// account alone; refused where that names others than it did.
    pub fn again(&self, accounts: &dyn Accounts) -> Result<EarnMarket, Refusal> {
        let account = accounts.owned(&self.at.lending, &PROGRAM)?;
        let state = Lending::decode(&account.data)
            .filter(|state| named(state) == named(&self.state))
            .ok_or(NOT_ITS_OWN)?;
        Ok(EarnMarket {
            state,
            at: self.at,
            worked: Worked::NONE,
        })
    }

    /// Where the lending market keeps the token.
    pub fn vault(&self, accounts: &dyn Accounts) -> Result<Address, Refusal> {
        self.reserve(accounts).map(|reserve| reserve.vault)
    }

    fn reserve(&self, accounts: &dyn Accounts) -> Result<Reserve, Refusal> {
        let account = accounts.owned(&self.at.reserve, &MARKET_PROGRAM)?;
        Reserve::decode(&account.data)
            .filter(|reserve| reserve.mint == self.at.mint)
            .ok_or(NOT_ITS_OWN)
    }

    fn read(&self, accounts: &dyn Accounts) -> Result<Read, Refusal> {
        let at = &self.at;
        // The lending market counts what its vault is given: a mint that
        // withholds a part of a transfer would leave it short.
        if at.token_program != TOKEN_PROGRAM {
            let account = accounts.owned(&at.mint, &at.token_program)?;
            let fee = mint::movable_fee(&account.data, MintOf::Pair)?;
            if fee.is_some_and(|fee| fee.charges(None)) {
                return Err(Refusal::Unsupported("the token withholds a transfer fee"));
            }
        }
        let reserve = self.reserve(accounts)?;
        let position = accounts.owned(&at.position, &MARKET_PROGRAM)?;
        let position = Position::supplied(&position.data)
            .filter(|position| (position.pool, position.mint) == (at.lending, at.mint))
            .ok_or(NOT_ITS_OWN)?;
        if !position.with_interest {
            return Err(Refusal::Unsupported("a market that earns no interest"));
        }
        if !position.active {
            return Err(Refusal::Inactive("the lending market paused this one"));
        }
        let rewards = accounts.owned(&at.rewards, &REWARDS_PROGRAM)?;
        let rewards = Rewards::decode(&rewards.data).ok_or(NOT_ITS_OWN)?;
        let share = accounts.owned(&at.share, &at.token_program)?;
        let supply = mint::supply(&share.data)
            .map_err(|_| Refusal::Degenerate("the token issued is not a mint"))?;
        Ok(Read {
            reserve,
            position,
            rewards,
            supply,
        })
    }

    /// **What a swap of `q` meets**, in the contract's order: zero, the
    /// mint, the market's accounts, its rate at the second.
    fn meet(&self, q: &Query<'_>) -> Result<Now, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let deposit = q.input == self.at.mint;
        if !deposit && q.input != self.at.share {
            return Err(Refusal::NotThePool);
        }
        let read = match self.worked.at(q.accounts) {
            Some(read) => read.clone()?,
            None => self.read(q.accounts)?,
        };
        let rated = u64::try_from(q.clock.unix_timestamp).ok().and_then(|now| {
            let units = unit_prices(&read.reserve, now.into())?;
            let rate = Rate::at(&self.state, &read.rewards, units[0], read.supply, now)?;
            Some((units, rate, now))
        });
        let (units, rate, now) =
            rated.ok_or(Refusal::Inactive("the market's rate cannot be counted"))?;
        Ok(Now {
            deposit,
            read,
            units,
            rate,
            now,
        })
    }
}

impl Pool for EarnMarket {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.at.lending
    }

    fn pair(&self) -> Pair {
        let side = |mint| Side {
            mint,
            token_program: self.at.token_program,
            native: false,
        };
        Pair {
            base: side(self.at.share),
            quote: side(self.at.mint),
        }
    }

    /// The token's reserve, what this market supplied, its rewards, the
    /// token it issued, and the token itself where it is under Token-2022.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let at = &self.at;
        let mut keys = vec![at.reserve, at.position, at.rewards, at.share];
        if at.token_program == TOKEN_2022_PROGRAM {
            keys.push(at.mint);
        }
        keys
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let Now {
            deposit,
            read,
            units,
            rate,
            now,
        } = self.meet(q)?;
        let way = match (deposit, q.mode) {
            (true, Mode::ExactIn) => Way::Deposit,
            (true, Mode::ExactOut) => return Err(Refusal::Unsupported(NO_MINT_PINNED)),
            (false, Mode::ExactIn) => Way::Redeem,
            (false, Mode::ExactOut) => Way::Withdraw,
        };
        // The program reads the most there is as all the trader has.
        let amount = Some(q.amount)
            .filter(|amount| *amount != u64::MAX)
            .and_then(|amount| rate.moves(way, amount))
            .ok_or(Refusal::NoDepth)?;
        let positions = [Some(read.position), None];
        if way == Way::Deposit {
            lets_in([q.amount.into(), 0], &positions, units)?;
        } else {
            let (shares, paid) = match way {
                Way::Withdraw => (amount, q.amount),
                _ => (q.amount, amount),
            };
            if shares > read.supply {
                return Err(Refusal::NoDepth);
            }
            lets_out(
                [paid.into(), 0],
                &positions,
                units,
                &read.reserve,
                now.into(),
            )?;
        }
        Ok(Quoted {
            amount,
            fee_amount: 0,
            fee_mint: q.input,
            walk_steps: None,
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let met = self.meet(q)?;
        if !met.deposit && met.read.supply == 0 {
            return Err(Refusal::NoDepth);
        }
        (met.rate)
            .at_spot(met.deposit, q.amount, q.mode == Mode::ExactIn)
            .ok_or(Refusal::NoDepth)
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            EarnMarket::open(self.at.lending, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The accounts a quote reads, decoded; the rate is the clock's.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out_with_supply(accounts, |accounts| self.read(accounts));
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let at = &self.at;
        let deposit = req.input == at.mint && req.output == at.share;
        if !deposit && (req.input != at.share || req.output != at.mint) {
            return Err(Decline::Layout("the mints are not the pool's"));
        }
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        let (way, amounts) = match (deposit, req.mode) {
            (true, Mode::ExactIn) => (Way::Deposit, (req.amount_in, req.min_out())),
            (true, Mode::ExactOut) => return Err(Decline::ExactOutShape(NO_MINT_PINNED)),
            (false, Mode::ExactIn) => (Way::Redeem, (req.amount_in, req.min_out())),
            (false, Mode::ExactOut) => (Way::Withdraw, (req.amount_out, req.max_in())),
        };
        if req.recipient != req.trader {
            return Err(Decline::Recipient(
                "the program pays the trader's own account",
            ));
        }
        let vault = self.vault(accounts)?;
        let own = |mint: Address| {
            pda::ata(&req.trader, &at.token_program, &mint)
                .map(|address| TokenAccount {
                    address,
                    owner: req.trader,
                    mint,
                    token_program: at.token_program,
                })
                .ok_or(Decline::Layout("an address of the swap cannot be derived"))
        };
        let (source, destination) = (own(req.input)?, own(req.output)?);
        let used = [source.address, destination.address, vault];
        Ok(Leg {
            swap: trade::swap(at, way, req.trader, used, amounts),
            amount_in_at: (way != Way::Withdraw).then_some(trade::AMOUNT_AT),
            amount_in_mask: None,
            source: source.address,
            destination: destination.address,
            input_token_program: at.token_program,
            output_token_program: at.token_program,
            before: Vec::new(),
            token_accounts: vec![source, destination],
            // A swap creates nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_UNITS,
        })
    }
}
