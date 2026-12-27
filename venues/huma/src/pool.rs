//! **A mode of the pool, opened**: USDC and the token its lenders hold. A
//! quote reads the pool's settings and state, the token's supply and, for
//! a withdrawal, the pool's own account and the market it lends on, once
//! for a state that stands ([`Pool::work_out`]).

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::{account as token_account, mint, pda, rent};
use dad_venue::{
    Accounts, Address, Clock, Decline, Held, Info, Leg, LegReq, Mode as Asked, Pair, Pool, Query,
    Quoted, Refusal, Side, TokenAccount, Walk, Worked,
};
use dad_venue_jup_earn::EarnMarket;

use crate::accounts::{lent_on_jupiter, ModeConfig, PoolConfig, PoolState, PAUSED_AT};
use crate::price::{self, Rate};
use crate::program::{
    Mode, CONFIG_PROGRAM, HUMA_CONFIG, MODES, POOL_CONFIG, POOL_STATE, PROGRAM, USDC, VAULT,
};
use crate::trade::{self, Source, Withdrawal};
use crate::INFO;

/// **What a swap is declared at**: over a fifth above the most the bench
/// measured. A deposit, a withdrawal that takes from the lending market
/// too, and the account of a trader who never withdrew.
const DEPOSIT_COMPUTE_UNITS: u32 = 52_000;
const WITHDRAWAL_COMPUTE_UNITS: u32 = 166_000;
const LENDER_COMPUTE_UNITS: u32 = 44_000;

/// The seconds after which the program holds a mode's count for stale.
const STALE_AFTER: u64 = 5 * DAY;

/// The length of a lender's account at the program.
const LENDER_LEN: usize = 409;
const DAY: u64 = 86_400;

const NOT_ITS_OWN: Refusal = Refusal::Degenerate("not the pool's own account");
const NO_OUTPUT_PINNED: &str = "the program pins no output";

/// A mode of the pool, opened.
///
/// # What a mode keeps across its states
///
/// Where its pool lends what it can take back at once, with the addresses
/// of that market: a mode opened again ([`Pool::reopen`]) carries them
/// over while the pool names the same.
#[derive(Debug, Clone)]
pub struct HumaMode {
    mode: Mode,
    a_year_bps: f64,
    from: Option<(Source, EarnMarket)>,
    worked: Worked<Result<Read, Refusal>>,
}

/// What a quote reads.
#[derive(Debug, Clone)]
struct Read {
    config: PoolConfig,
    state: PoolState,
    supply: u64,
    /// What only a withdrawal reads.
    out: Result<Out, Refusal>,
}

#[derive(Debug, Clone)]
struct Out {
    /// What the pool's account holds, and what it holds of the market's
    /// token.
    vault: u64,
    shares: u64,
    market: EarnMarket,
}

/// What a swap meets at its second.
struct Now {
    deposit: bool,
    read: Read,
    rate: Rate,
    now: u64,
}

impl Now {
    /// What all the modes hold.
    fn total(&self) -> Result<u128, Refusal> {
        (self.rate.assets)
            .checked_add(self.read.state.others)
            .ok_or(NOT_ITS_OWN)
    }

    /// **What the pool can pay at once**: what its account holds past what
    /// is owed and kept there, and that with what it lends.
    fn liquid(&self, out: &Out) -> (u128, u128) {
        let Read { config, state, .. } = &self.read;
        let aside = state.owed.saturating_add(config.kept.into());
        let at_hand = u128::from(out.vault).saturating_sub(aside);
        (at_hand, at_hand + u128::from(state.lent))
    }
}

impl HumaMode {
    /// **The mode at `key`, from what `accounts` hold of it**: its own
    /// account, its pool's settings and the market the pool lends on.
    /// What [`dad_venue::Venue::open`] opens, as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<HumaMode, Refusal> {
        HumaMode::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        before: Option<&HumaMode>,
    ) -> Result<HumaMode, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = ModeConfig::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a mode"))?;
        let mode = MODES
            .into_iter()
            .find(|mode| (mode.key, mode.id) == (key, state.id))
            .ok_or(Refusal::Unsupported("a mode of another pool"))?;
        let source = HumaMode::config(accounts)?.source;
        let kept = before
            .and_then(|before| before.from.as_ref())
            .filter(|(from, _)| Some(from.deployment) == source);
        let from = match (kept, source) {
            (Some(kept), _) => Some(kept.clone()),
            (None, Some(source)) => {
                let deployment = accounts.owned(&source, &PROGRAM)?;
                match lent_on_jupiter(&deployment.data) {
                    Some(market) => {
                        let market = EarnMarket::at(market, accounts)?;
                        let of = *market.accounts();
                        // The program pays USDC from there.
                        Source::of(source, of)
                            .filter(|_| (of.mint, of.token_program) == (USDC, TOKEN_PROGRAM))
                            .map(|from| (from, market))
                    }
                    None => None,
                }
            }
            (None, None) => None,
        };
        Ok(HumaMode {
            mode,
            a_year_bps: state.a_year_bps,
            from,
            worked: Worked::NONE,
        })
    }

    fn config(accounts: &dyn Accounts) -> Result<PoolConfig, Refusal> {
        let account = accounts.owned(&POOL_CONFIG, &PROGRAM)?;
        PoolConfig::decode(&account.data)
            .filter(|config| config.mint == USDC)
            .ok_or(NOT_ITS_OWN)
    }

    /// Where a withdrawal takes from what the pool's account lacks.
    fn from(&self, config: &PoolConfig) -> Result<&(Source, EarnMarket), Refusal> {
        (self.from.as_ref())
            .filter(|(from, _)| Some(from.deployment) == config.source)
            .ok_or(Refusal::Unsupported(
                "the pool takes back what it lends from no market the module knows",
            ))
    }

    fn read(&self, accounts: &dyn Accounts) -> Result<Read, Refusal> {
        let huma = accounts.owned(&HUMA_CONFIG, &CONFIG_PROGRAM)?;
        if *huma.data.get(PAUSED_AT).ok_or(NOT_ITS_OWN)? != 0 {
            return Err(Refusal::Inactive("Huma paused its pools"));
        }
        let config = HumaMode::config(accounts)?;
        let state = accounts.owned(&POOL_STATE, &PROGRAM)?;
        let state = PoolState::decode(&state.data, &self.mode.key).ok_or(NOT_ITS_OWN)?;
        if !state.on {
            return Err(Refusal::Inactive("the pool is not on"));
        }
        let token = accounts.owned(&self.mode.mint, &TOKEN_PROGRAM)?;
        let supply = mint::supply(&token.data)
            .map_err(|_| Refusal::Degenerate("the mode's token is not a mint"))?;
        Ok(Read {
            out: self.read_out(&config, accounts),
            config,
            state,
            supply,
        })
    }

    fn read_out(&self, config: &PoolConfig, accounts: &dyn Accounts) -> Result<Out, Refusal> {
        let (from, market) = self.from(config)?;
        let holds = |key, mint| {
            let account = accounts.owned(&key, &TOKEN_PROGRAM)?;
            token_account::decode(&account.data, &TOKEN_PROGRAM)
                .filter(|account| account.mint == mint)
                .map(|account| account.amount)
                .ok_or(NOT_ITS_OWN)
        };
        let mut market = market.again(accounts)?;
        market.work_out(accounts);
        Ok(Out {
            vault: holds(VAULT, USDC)?,
            shares: holds(from.shares, from.market.share)?,
            market,
        })
    }

    /// **What a swap of `q` meets**, in the contract's order: zero, the
    /// mint, the pool's accounts, the mode's assets at the second.
    fn meet(&self, q: &Query<'_>) -> Result<Now, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let deposit = q.input == USDC;
        if !deposit && q.input != self.mode.mint {
            return Err(Refusal::NotThePool);
        }
        let read = match self.worked.at(q.accounts) {
            Some(read) => read.clone()?,
            None => self.read(q.accounts)?,
        };
        let state = &read.state;
        let (now, assets) = u64::try_from(q.clock.unix_timestamp)
            .ok()
            .and_then(|now| {
                let seconds = now.checked_sub(state.counted)?;
                Some((now, price::grown(state.assets, self.a_year_bps, seconds)?))
            })
            .ok_or(Refusal::Inactive("the interest cannot be counted"))?;
        // A withdrawal counts its own mode's interest and takes the others'
        // as they were left.
        if !deposit && now.saturating_sub(state.others_counted) > STALE_AFTER {
            return Err(Refusal::Inactive("another mode was counted too long ago"));
        }
        let supply = read.supply;
        if assets == 0 || supply == 0 {
            return Err(Refusal::NoDepth);
        }
        Ok(Now {
            deposit,
            read,
            rate: Rate { assets, supply },
            now,
        })
    }

    fn deposited(&self, met: &Now, amount: u64) -> Result<u64, Refusal> {
        let config = &met.read.config;
        let after = met.total()?.saturating_add(amount.into());
        if amount < config.least_deposit || after > config.cap {
            return Err(Refusal::NoDepth);
        }
        (met.rate.tokens(amount))
            .filter(|tokens| *tokens != 0)
            .ok_or(Refusal::NoDepth)
    }

    /// What `tokens` withdrawn pay, and their fee.
    fn withdrawn(&self, met: &Now, tokens: u64, q: &Query<'_>) -> Result<(u64, u64), Refusal> {
        let Read {
            config, state, out, ..
        } = &met.read;
        let out = out.as_ref().map_err(Refusal::clone)?;
        // What was given back since the day began, and this.
        let today = met.now / DAY * DAY;
        let lets = |window: crate::accounts::Window, most: u128| {
            let returned = if window.since < today {
                0
            } else {
                window.shares
            };
            returned.saturating_add(tokens.into()) <= most
        };
        if tokens > met.rate.supply
            || !lets(state.returned, config.most_a_day)
            || !lets(state.at_once, config.most_at_once_a_day)
        {
            return Err(Refusal::NoDepth);
        }
        let worth = met.rate.worth(tokens).ok_or(Refusal::NoDepth)?;
        let (at_hand, liquid) = met.liquid(out);
        let fee = price::fee(config.fees(), worth, liquid, met.total()?).ok_or(Refusal::NoDepth)?;
        let paid = (worth.checked_sub(fee))
            .filter(|paid| *paid != 0)
            .ok_or(Refusal::NoDepth)?;
        // What the pool's account lacks comes from the lending market.
        let lacks = u128::from(worth).saturating_sub(at_hand);
        if lacks > 0 {
            let lacks = u64::try_from(lacks).map_err(|_| Refusal::NoDepth)?;
            let taken = out.market.quote(&Query {
                input: out.market.accounts().share,
                amount: lacks,
                mode: Asked::ExactOut,
                ..*q
            })?;
            if lacks > state.lent || taken.amount > out.shares {
                return Err(Refusal::NoDepth);
            }
        }
        Ok((paid, fee))
    }
}

impl Pool for HumaMode {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.mode.key
    }

    fn pair(&self) -> Pair {
        let side = |mint| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            native: false,
        };
        Pair {
            base: side(self.mode.mint),
            quote: side(USDC),
        }
    }

    /// Neither instruction carries a least output: a mode goes through
    /// the `swap` program, which holds what is received to one.
    fn requires_swap_program(&self, _input: &Address, _mode: Asked) -> bool {
        true
    }

    /// The settings, the pool's state, the token's supply; and what a
    /// withdrawal is paid from.
    fn reads(&self, input: &Address, walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        let mut keys = vec![HUMA_CONFIG, POOL_CONFIG, POOL_STATE, self.mode.mint];
        if let Some((from, market)) = &self.from {
            keys.extend([VAULT, from.shares, from.market.lending]);
            keys.extend(market.reads(input, walk, accounts));
        }
        keys
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let met = self.meet(q)?;
        if q.mode == Asked::ExactOut {
            return Err(Refusal::Unsupported(NO_OUTPUT_PINNED));
        }
        let (amount, fee_amount) = if met.deposit {
            (self.deposited(&met, q.amount)?, 0)
        } else {
            self.withdrawn(&met, q.amount, q)?
        };
        Ok(Quoted {
            amount,
            fee_amount,
            fee_mint: USDC,
            walk_steps: None,
        })
    }

    /// A withdrawal at the fee of its next atom.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let met = self.meet(q)?;
        let mut fee_bps = 0;
        if !met.deposit {
            let out = met.read.out.as_ref().map_err(Refusal::clone)?;
            let (_, liquid) = met.liquid(out);
            fee_bps = price::next_fee(met.read.config.fees(), liquid, met.total()?)
                .filter(|fee_bps| *fee_bps < 10_000)
                .ok_or(Refusal::NoDepth)?;
        }
        (met.rate)
            .at_spot(met.deposit, q.amount, q.mode == Asked::ExactIn, fee_bps)
            .ok_or(Refusal::NoDepth)
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            HumaMode::open(self.mode.key, accounts, Some(self))
                .map(|mode| Arc::new(mode) as Arc<dyn Pool>),
        )
    }

    /// The accounts a quote reads, decoded; the interest is the clock's.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out_with_supply(accounts, |accounts| self.read(accounts));
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let token = self.mode.mint;
        let deposit = (req.input, req.output) == (USDC, token);
        if !deposit && (req.input, req.output) != (token, USDC) {
            return Err(Decline::Layout("the mints are not the pool's"));
        }
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        if req.mode == Asked::ExactOut {
            return Err(Decline::ExactOutShape(NO_OUTPUT_PINNED));
        }
        if req.recipient != req.trader {
            return Err(Decline::Recipient(
                "the program pays the trader's own account",
            ));
        }
        const UNDERIVED: Decline = Decline::Layout("an address of the swap cannot be derived");
        let own = |owner: Address, mint: Address| {
            pda::ata(&owner, &TOKEN_PROGRAM, &mint)
                .map(|address| TokenAccount {
                    address,
                    owner,
                    mint,
                    token_program: TOKEN_PROGRAM,
                })
                .ok_or(UNDERIVED)
        };
        let source = own(req.trader, req.input)?;
        let destination = own(req.trader, req.output)?;
        let mut leg = Leg {
            swap: trade::deposit(
                &self.mode,
                req.trader,
                [source.address, destination.address],
                req.amount_in,
            ),
            amount_in_at: Some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            source: source.address,
            destination: destination.address,
            input_token_program: TOKEN_PROGRAM,
            output_token_program: TOKEN_PROGRAM,
            before: Vec::new(),
            token_accounts: vec![source, destination],
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: DEPOSIT_COMPUTE_UNITS,
        };
        if deposit {
            return Ok(leg);
        }
        let config = HumaMode::config(accounts)?;
        let (from, market) = self.from(&config)?;
        let lender = trade::lender_state(&self.mode, &req.trader).ok_or(UNDERIVED)?;
        let treasury = own(config.treasury, USDC)?;
        let who = Withdrawal {
            trader: req.trader,
            lender,
            source: source.address,
            destination: destination.address,
            treasury: treasury.address,
            market_vault: market.vault(accounts)?,
        };
        leg.swap = trade::withdraw(&self.mode, from, &who, req.amount_in);
        leg.token_accounts.push(treasury);
        leg.compute_units = WITHDRAWAL_COMPUTE_UNITS;
        // The program keeps an account of each lender, and creates it once:
        // where it is not known to be there or not, there is no leg.
        let there = match accounts.get(&lender) {
            Held::Present(account) if account.owner == PROGRAM => return Ok(leg),
            Held::Present(account) => account.lamports,
            Held::Absent => 0,
            Held::NotHeld => return Err(Decline::NotHeld(lender)),
        };
        let rate = rent::rate_or_ceiling(accounts).map_err(|why| Decline::Config(why.reason()))?;
        let wallets = [req.payer, req.trader];
        leg.before = vec![trade::create_lender(
            &self.mode,
            wallets,
            lender,
            source.address,
        )];
        leg.payer_rent = rent::exempt(LENDER_LEN, rate).saturating_sub(there);
        leg.rent_ahead = leg.payer_rent;
        leg.compute_units += LENDER_COMPUTE_UNITS;
        Ok(leg)
    }
}
