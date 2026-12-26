//! **A pool, opened**: the numbers of its own account, the token program of
//! each mint and the addresses its swaps name. A quote reads the program's
//! config and the token accounts the fees go to, once for a state that
//! stands ([`Pool::work_out`]); a leg derives the wallet's two token
//! accounts and the platform's.

use std::sync::Arc;

use dad_token::address::{is_token_program, TOKEN_PROGRAM};
use dad_token::mint::{self as token_mint, MintOf};
use dad_token::{account as token_account, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Held, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted,
    Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{Beneficiary, PlatformConfig, PoolState, BENEFICIARIES};
use crate::price::{self, Curve, Swapped};
use crate::program::{self, CONFIG, PROGRAM};
use crate::{trade, COMPUTE_UNITS, COMPUTE_UNITS_A_BENEFICIARY, COMPUTE_UNITS_A_TRY, INFO};

const WHOLE_FEE: Refusal = Refusal::Degenerate("the pool's fees are the whole of a swap or more");

/// What a quote reads besides the pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Terms {
    /// The platform's part, then the beneficiaries'; zero past them.
    fees: [u16; 1 + BENEFICIARIES],
    /// What they leave of a swap.
    kept: u128,
    /// The platform's account of mint A.
    platform: Address,
}

/// A pool, opened.
///
/// It keeps the addresses of its vaults and of the token accounts its fees
/// go to: a pool opened again ([`Pool::reopen`]) derives them no more.
#[derive(Debug, Clone)]
pub struct ScaleAmmPool {
    key: Address,
    state: PoolState,
    a: Side,
    b: Side,
    /// Whether a quote reads the mint of each side: one under Token-2022
    /// that can come to stop or to tax a transfer.
    watched: [bool; 2],
    vaults: [Address; 2],
    /// The addresses the program tries before it finds the two vaults.
    tries: u32,
    /// The beneficiaries' accounts of mint A.
    beneficiaries: Vec<Address>,
    /// The platform's wallet and its account of mint A, where the program's
    /// config was held.
    platform: Option<(Address, Address)>,
    worked: Worked<Result<Terms, Refusal>>,
}

/// The program's config.
fn config(accounts: &dyn Accounts) -> Result<PlatformConfig, Refusal> {
    let config = accounts.owned(&CONFIG, &PROGRAM)?;
    PlatformConfig::decode(&config.data)
        .ok_or(Refusal::Degenerate("the program's config does not read"))
}

/// The token account of a wallet the fees go to.
fn fee_account(to: &Beneficiary, mint: &Side) -> Result<Address, Refusal> {
    pda::ata(&to.wallet, &mint.token_program, &mint.mint).ok_or(Refusal::Degenerate(
        "a token account of the fees cannot be derived",
    ))
}

impl ScaleAmmPool {
    /// **The pool at `key`, from what `accounts` hold of it**: its own
    /// account and its two mints. What [`dad_venue::Venue::open`] opens, as
    /// its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<ScaleAmmPool, Refusal> {
        ScaleAmmPool::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        kept: Option<&ScaleAmmPool>,
    ) -> Result<ScaleAmmPool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        if state.mint_a == state.mint_b {
            return Err(Refusal::Degenerate("a pool of one mint"));
        }
        let mut watched = [false; 2];
        let mut sides = [state.mint_a, state.mint_b].map(|mint| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            // Both sides are token accounts: SOL is traded wrapped.
            native: false,
        });
        for (side, watched) in sides.iter_mut().zip(&mut watched) {
            let mint = accounts.account(&side.mint)?;
            if !is_token_program(&mint.owner) {
                return Err(Refusal::Degenerate(
                    "a mint of the pool is not a token program's",
                ));
            }
            side.token_program = mint.owner;
            *watched = token_mint::watched(&mint)?;
        }
        let [a, b] = sides;
        let kept = kept.filter(|kept| {
            kept.a == a && kept.b == b && kept.state.beneficiaries == state.beneficiaries
        });
        let (vaults, tries, beneficiaries) = match kept {
            Some(kept) => (kept.vaults, kept.tries, kept.beneficiaries.clone()),
            None => {
                let vault = |side: &Side| {
                    program::vault(&key, &side.mint)
                        .ok_or(Refusal::Degenerate("a vault of the pool has no address"))
                };
                let ((vault_a, bump_a), (vault_b, bump_b)) = (vault(&a)?, vault(&b)?);
                let accounts = state.beneficiaries.iter().map(|to| fee_account(to, &a));
                (
                    [vault_a, vault_b],
                    u32::from(u8::MAX - bump_a) + u32::from(u8::MAX - bump_b),
                    accounts.collect::<Result<_, _>>()?,
                )
            }
        };
        let mut pool = ScaleAmmPool {
            key,
            state,
            a,
            b,
            watched,
            vaults,
            tries,
            beneficiaries,
            platform: kept.and_then(|kept| kept.platform),
            worked: Worked::NONE,
        };
        pool.platform = match config(accounts) {
            Ok(config) => Some((config.platform.wallet, pool.platform_account(&config)?)),
            Err(_) => None,
        };
        Ok(pool)
    }

    /// `true` for a swap that gives mint A.
    fn a_in(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.a.mint {
            Ok(true)
        } else if *input == self.b.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    fn curve(&self) -> Curve {
        Curve {
            reserve_a: self.state.reserve_a,
            reserve_b: self.state.reserve_b,
            shift: self.state.shift,
        }
    }

    /// The platform's part, and its account of mint A.
    fn platform(&self, accounts: &dyn Accounts) -> Result<(u16, Address), Refusal> {
        let config = config(accounts)?;
        Ok((config.platform.bps, self.platform_account(&config)?))
    }

    /// The platform's account of mint A: the one kept, while the config
    /// names the wallet it was derived for.
    fn platform_account(&self, config: &PlatformConfig) -> Result<Address, Refusal> {
        match self.platform {
            Some((wallet, account)) if wallet == config.platform.wallet => Ok(account),
            _ => fee_account(&config.platform, &self.a),
        }
    }

    /// What a quote reads besides the pool: the program sends every fee to
    /// a token account that is there, and fails where one is not.
    fn terms(&self, accounts: &dyn Accounts) -> Result<Terms, Refusal> {
        for (side, _) in [&self.a, &self.b]
            .into_iter()
            .zip(self.watched)
            .filter(|(_, watched)| *watched)
        {
            let mint = accounts.owned(&side.mint, &side.token_program)?;
            if token_mint::movable_fee(&mint.data, MintOf::Pool)?.is_some() {
                return Err(Refusal::Unsupported("a mint that withholds of a transfer"));
            }
        }
        let (bps, platform) = self.platform(accounts)?;
        for key in self.beneficiaries.iter().chain([&platform]) {
            let account = match accounts.get(key) {
                Held::Present(account) => account,
                Held::NotHeld => return Err(Refusal::NotHeld(*key)),
                Held::Absent => {
                    return Err(Refusal::Inactive(
                        "a token account the fees go to is not there",
                    ))
                }
            };
            token_account::decode(&account.data, &self.a.token_program)
                .filter(|held| {
                    account.owner == self.a.token_program
                        && held.mint == self.a.mint
                        && !held.frozen
                })
                .ok_or(Refusal::Inactive(
                    "a token account the fees go to takes nothing",
                ))?;
        }
        let mut fees = [0; 1 + BENEFICIARIES];
        let parts = self.state.beneficiaries.iter().map(|to| to.bps);
        for (fee, part) in fees.iter_mut().zip([bps].into_iter().chain(parts)) {
            *fee = part;
        }
        Ok(Terms {
            kept: price::kept(&fees).ok_or(WHOLE_FEE)?,
            fees,
            platform,
        })
    }

    /// The checks of a quote and of a spot answer, in the contract's
    /// order: zero, the mint, the pool's own state, what it reads.
    fn asked(&self, q: &Query<'_>) -> Result<(bool, Terms), Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let a_in = self.a_in(&q.input)?;
        if !self.state.enabled {
            return Err(Refusal::Inactive("the pool is disabled"));
        }
        if self.state.curve != 0 {
            return Err(Refusal::Unsupported("the exponential curve"));
        }
        let terms = match self.worked.at(q.accounts) {
            Some(terms) => terms.clone()?,
            None => self.terms(q.accounts)?,
        };
        if self.state.reserve_b == 0 || (!a_in && self.state.reserve_a == 0) {
            return Err(Refusal::NoDepth);
        }
        Ok((a_in, terms))
    }

    /// **What a swap pays**, with the fee it is charged.
    pub fn priced(&self, q: &Query<'_>) -> Result<Swapped, Refusal> {
        let (a_in, terms) = self.asked(q)?;
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        let swap = if a_in { price::buy } else { price::sell };
        swap(q.amount, &self.curve(), &terms.fees).ok_or(Refusal::NoDepth)
    }
}

impl Pool for ScaleAmmPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        Pair {
            base: self.b,
            quote: self.a,
        }
    }

    /// The program's config, the mints a quote reads, and the token
    /// accounts the fees go to: the platform's once the config that names
    /// it is held.
    fn reads(&self, _input: &Address, _walk: Walk, accounts: &dyn Accounts) -> Vec<Address> {
        let mut reads = vec![CONFIG];
        for (side, watched) in [&self.a, &self.b].into_iter().zip(self.watched) {
            if watched {
                reads.push(side.mint);
            }
        }
        reads.extend(&self.beneficiaries);
        reads.extend(self.platform(accounts).ok().map(|(_, key)| key));
        reads
    }

    /// The platform's token account, which every pool of a mint A pays
    /// into: a quote asks only whether it takes tokens, not what it holds.
    fn shared(&self, key: &Address) -> bool {
        self.platform.is_some_and(|(_, account)| account == *key)
    }

    /// The same one.
    fn paid(&self, key: &Address) -> bool {
        self.shared(key)
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        self.priced(q).map(|swapped| Quoted {
            amount: swapped.pays,
            fee_amount: swapped.fee,
            fee_mint: self.a.mint,
            walk_steps: None,
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let (a_in, terms) = self.asked(q)?;
        let exact_in = q.mode == Mode::ExactIn;
        price::at_spot(q.amount, a_in, &self.curve(), terms.kept, exact_in).ok_or(Refusal::NoDepth)
    }

    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        if q.mode != Mode::ExactIn {
            return 0;
        }
        self.asked(q).map_or(0, |(a_in, terms)| {
            price::small_trade_bound(a_in, &self.curve(), &terms.fees)
        })
    }

    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.terms(accounts));
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            ScaleAmmPool::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let a_in = match self.a_in(&req.input) {
            Ok(true) if req.output == self.b.mint => true,
            Ok(false) if req.output == self.a.mint => false,
            _ => return Err(Decline::Layout("the mints are not the pool's")),
        };
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        if req.pays_another_wallet() {
            return Err(Decline::Recipient(
                "the program pays only the wallet that signs",
            ));
        }
        let platform = match self.worked.at(accounts) {
            Some(Ok(terms)) => terms.platform,
            _ => match self.platform(accounts) {
                Ok((_, platform)) => platform,
                Err(Refusal::NotHeld(key)) => return Err(Decline::NotHeld(key)),
                Err(Refusal::Absent(key)) => return Err(Decline::Absent(key)),
                Err(_) => return Err(Decline::Layout("the program's config does not read")),
            },
        };
        let account = |owner: Address, side: &Side| {
            pda::ata(&owner, &side.token_program, &side.mint)
                .map(|address| TokenAccount {
                    address,
                    owner,
                    mint: side.mint,
                    token_program: side.token_program,
                })
                .ok_or(Decline::Layout("an address of the swap cannot be derived"))
        };
        let (gives, receives) = if a_in {
            (&self.a, &self.b)
        } else {
            (&self.b, &self.a)
        };
        let source = account(req.trader, gives)?;
        let destination = account(req.trader, receives)?;
        let (trader_a, trader_b) = if a_in {
            (source.address, destination.address)
        } else {
            (destination.address, source.address)
        };
        let side = |side: &Side, trader, vault| trade::Side {
            mint: side.mint,
            token_program: side.token_program,
            trader,
            vault,
        };
        let swap = trade::swap(
            &trade::Accounts {
                pool: self.key,
                owner: self.state.owner,
                trader: req.trader,
                a: side(&self.a, trader_a, self.vaults[0]),
                b: side(&self.b, trader_b, self.vaults[1]),
                platform,
                beneficiaries: &self.beneficiaries,
            },
            req.amount_in,
            req.min_out(),
            a_in,
        );
        Ok(Leg {
            swap,
            amount_in_at: Some(trade::AMOUNT_IN_AT),
            amount_in_mask: None,
            source: source.address,
            destination: destination.address,
            input_token_program: gives.token_program,
            output_token_program: receives.token_program,
            before: Vec::new(),
            token_accounts: vec![source, destination],
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_UNITS
                + COMPUTE_UNITS_A_BENEFICIARY * self.beneficiaries.len() as u32
                + COMPUTE_UNITS_A_TRY * self.tries,
        })
    }
}
