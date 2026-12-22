//! **Two coins of a pool of stablecoins, opened**: its reserves and its curves, as
//! its account said them when it was written. A quote reads the program's
//! config (a coin's rate) and a Token-2022 mint (what its transfers do),
//! once for a state that stands ([`Pool::work_out`]); a leg reads nothing
//! and derives the wallets' two token accounts.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::mint::{movable_fee, token_program_of, MintOf};
use dad_token::pda;
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{PoolState, Rates};
use crate::price::{self, Priced};
use crate::program::{CONFIG, PROGRAM};
use crate::trade;
use crate::INFO;

/// **What a swap is declared at**: a fifth over the most the bench measured
/// on every recorded pool at every size, either amount pinned.
const COMPUTE_UNITS: u32 = 198_000;

const PAUSED: &str = "the pool is paused";
const RATED: &str = "a coin whose rate is not one";
const TRANSFER_FEE: &str = "a mint that withholds a fee on transfers";

/// A pool, opened.
///
/// # What a pool keeps across its states
///
/// The token programs of its two mints, read once: a pool opened again
/// ([`Pool::reopen`]) carries them over, its mints being written once.
#[derive(Debug, Clone)]
pub struct PerenaPool {
    key: Address,
    /// Which two of its coins.
    pair: u16,
    state: PoolState,
    sides: [Side; 2],
    /// `None` where the module's arithmetic does not hold a curve.
    priced: Option<[Priced; 2]>,
    /// Whether the config's rates and the mints are ones the module
    /// prices.
    worked: Worked<Result<(), Refusal>>,
}

impl PerenaPool {
    /// **A pair of the pool at `key`, from what `accounts` hold of it**: its
    /// own account and the pair's two mints. What [`dad_venue::Venue::open`] opens,
    /// as its own type.
    pub fn at(key: Address, pair: u16, accounts: &dyn Accounts) -> Result<PerenaPool, Refusal> {
        PerenaPool::open(key, pair, accounts, None)
    }

    fn open(
        key: Address,
        pair: u16,
        accounts: &dyn Accounts,
        kept: Option<&PerenaPool>,
    ) -> Result<PerenaPool, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data, pair).ok_or(Refusal::Degenerate(
            "the account is not a pool of two coins, or three, or not of that pair",
        ))?;
        let [first, second] = &state.coins;
        if first.mint == second.mint {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        let side = |mint: Address| -> Result<Side, Refusal> {
            let kept = kept.and_then(|kept| kept.sides.iter().find(|side| side.mint == mint));
            let token_program = match kept {
                Some(kept) => kept.token_program,
                None => token_program_of(accounts, &mint)?,
            };
            Ok(Side {
                mint,
                token_program,
                native: false,
            })
        };
        Ok(PerenaPool {
            key,
            pair,
            sides: [side(first.mint)?, side(second.mint)?],
            priced: Priced::of(first).zip(Priced::of(second)).map(Into::into),
            state,
            worked: Worked::NONE,
        })
    }

    /// The pool's account, as it was opened.
    pub fn state(&self) -> &PoolState {
        &self.state
    }

    /// What a quote reads: the config, for the rate of each coin, and each
    /// Token-2022 mint, one that is not paused and moves whole with no
    /// program called on the transfer.
    fn read(&self, accounts: &dyn Accounts) -> Result<(), Refusal> {
        let config = accounts.owned(&CONFIG, &PROGRAM)?;
        let rates = Rates::decode(&config.data)
            .ok_or(Refusal::Degenerate("the config's account is not one"))?;
        for (coin, side) in self.state.coins.iter().zip(&self.sides) {
            let one = |(num, den): (u32, u32)| num == den;
            if !one(coin.rate) || !rates.of(&coin.mint).is_none_or(one) {
                return Err(Refusal::Unsupported(RATED));
            }
            if side.token_program == TOKEN_PROGRAM {
                continue;
            }
            let mint = accounts.owned(&side.mint, &side.token_program)?;
            let fee = movable_fee(&mint.data, MintOf::Pool)?;
            if fee.is_some_and(|fee| fee.charges(None)) {
                return Err(Refusal::Unsupported(TRANSFER_FEE));
            }
        }
        Ok(())
    }

    /// The place in the pool of the mint that goes in.
    fn place(&self, input: &Address) -> Result<usize, Refusal> {
        self.sides
            .iter()
            .position(|side| side.mint == *input)
            .ok_or(Refusal::NotThePool)
    }

    /// What the pool's own account says against every swap.
    fn trades(&self) -> Result<&[Priced; 2], Refusal> {
        if self.state.paused {
            return Err(Refusal::Inactive(PAUSED));
        }
        // The reserves are kept in the pool's decimals: a coin of others is
        // scaled as it crosses.
        let scaled = |coin: &crate::accounts::Coin| coin.decimals != self.state.decimals;
        if self.state.coins.iter().any(scaled) {
            return Err(Refusal::Unsupported(
                "a coin of other decimals than the pool",
            ));
        }
        if self.state.kept.0 == 0 || self.state.kept.0 > self.state.kept.1 {
            return Err(Refusal::Degenerate(
                "the pool's fee is not a part of the input",
            ));
        }
        self.priced
            .as_ref()
            .ok_or(Refusal::Degenerate("the pool's curve is not one"))
    }

    /// **The coins a swap of `q` crosses**, in and out, in the contract's
    /// order: zero, the mint, the pause, the rates and the mints.
    fn meet(&self, q: &Query<'_>) -> Result<(usize, &Priced, &Priced), Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let input = self.place(&q.input)?;
        let priced = self.trades()?;
        match self.worked.at(q.accounts) {
            Some(read) => read.clone()?,
            None => self.read(q.accounts)?,
        }
        Ok((input, &priced[input], &priced[1 - input]))
    }
}

impl Pool for PerenaPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        Pair {
            base: self.sides[0],
            quote: self.sides[1],
        }
    }

    /// The config, and each Token-2022 mint (what its transfers do).
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let extended = |side: &&Side| side.token_program != TOKEN_PROGRAM;
        std::iter::once(CONFIG)
            .chain(self.sides.iter().filter(extended).map(|side| side.mint))
            .collect()
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let (_, from, to) = self.meet(q)?;
        let kept = self.state.kept;
        let swapped = match q.mode {
            Mode::ExactIn => price::exact_in(from, to, kept, q.amount),
            Mode::ExactOut => price::exact_out(from, to, kept, q.amount),
        }
        .filter(|swapped| swapped.out != 0)
        .ok_or(Refusal::NoDepth)?;
        Ok(Quoted {
            amount: match q.mode {
                Mode::ExactIn => swapped.out,
                Mode::ExactOut => swapped.input,
            },
            fee_amount: swapped.fee,
            fee_mint: q.input,
            walk_steps: None,
        })
    }

    /// Refused as a quote is for the pool's state, never for the amount or
    /// the mode: `no_depth` where the output's reserve is empty.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let (_, from, to) = self.meet(q)?;
        if to.x == 0 || from.y == 0 {
            return Err(Refusal::NoDepth);
        }
        let given = q.mode == Mode::ExactIn;
        price::at_spot(from, to, self.state.kept, q.amount, given).ok_or(Refusal::NoDepth)
    }

    /// **The small-trade bound**: a reserve stands over its curve by the
    /// atom it is rounded up to and what earlier swaps left, and the swap
    /// that moves it keeps that ([`price::beats_spot_by`]). Nothing where
    /// there is no answer.
    fn small_trade_bound(&self, q: &Query<'_>) -> u64 {
        self.meet(q).map_or(0, |(_, from, to)| {
            price::beats_spot_by(from, to, self.state.kept, q.mode == Mode::ExactIn)
        })
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            PerenaPool::open(self.key, self.pair, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The config and the mints, which are all a quote reads.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.read(accounts));
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let (Ok(input), Ok(output)) = (self.place(&req.input), self.place(&req.output)) else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        if input == output {
            return Err(Decline::Layout("the mints are not the pool's"));
        }
        self.trades()?;
        let (gives, receives) = (self.sides[input], self.sides[output]);
        let account = |owner: &Address, side: &Side| {
            pda::ata(owner, &side.token_program, &side.mint)
                .ok_or(Decline::Layout("an address of the swap cannot be derived"))
        };
        let source = account(&req.trader, &gives)?;
        let destination = account(&req.recipient, &receives)?;
        // The limit is the request's own.
        let (amount, limit) = match req.mode {
            Mode::ExactIn => (req.amount_in, req.min_out()),
            Mode::ExactOut => (req.amount_out, req.max_in()),
        };
        let swap = trade::swap(
            &trade::Accounts {
                pool: self.key,
                places: [input, output].map(|side| self.state.places[side]),
                mint_in: gives.mint,
                mint_out: receives.mint,
                trader: req.trader,
                source,
                destination,
                vault_in: self.state.coins[input].vault,
                vault_out: self.state.coins[output].vault,
            },
            req.mode,
            amount,
            limit,
        );
        let needs = |address: Address, owner: Address, side: &Side| TokenAccount {
            address,
            owner,
            mint: side.mint,
            token_program: side.token_program,
        };
        Ok(Leg {
            swap,
            amount_in_at: (req.mode == Mode::ExactIn).then_some(trade::AMOUNT_AT),
            amount_in_mask: None,
            source,
            destination,
            input_token_program: gives.token_program,
            output_token_program: receives.token_program,
            before: Vec::new(),
            token_accounts: vec![
                needs(source, req.trader, &gives),
                needs(destination, req.recipient, &receives),
            ],
            // A swap creates nothing and extends nothing.
            payer_rent: 0,
            rent_ahead: 0,
            compute_units: COMPUTE_UNITS,
        })
    }
}
