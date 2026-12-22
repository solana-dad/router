//! **A pair, opened**: its two mints and its fee each way, as its account
//! said them when it was written. A quote reads the exchange (whether it is
//! frozen, the fees it holds), the vaults of the two tokens, which every
//! pair of a token shares, and a Token-2022 mint (what its transfers do),
//! once for a state that stands ([`Pool::work_out`]); a leg reads the
//! exchange and derives the wallets' two token accounts.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::mint::{movable_fee, token_program_of, MintOf};
use dad_token::{account as token_account, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, Leg, LegReq, Mode, Pair, Pool, Query, Quoted, Refusal,
    Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{Exchange, PairState};
use crate::price::{self, Swapped};
use crate::program::{self, Token, EXCHANGE, PROGRAM};
use crate::trade;
use crate::INFO;

/// **What a swap is declared at**: a fifth over the most the bench measured
/// on every recorded pair at every size, 31,241 units between two
/// Token-2022 mints (23,230 between two of the token program). What one
/// burns does not move with its amount.
const COMPUTE_UNITS: u32 = 38_000;

const FROZEN: &str = "the exchange is frozen";
const NO_RATE: &str = "the pair's fee this way is not one the program swaps at";
const TRANSFER_FEE: &str = "a mint that withholds a fee on transfers";

/// **What a pair's quotes read**, each as it is refused: the exchange,
/// whether each side's mint is one the module prices, and what each
/// side's vault holds.
#[derive(Debug, Clone)]
struct Read {
    exchange: Result<Exchange, Refusal>,
    mints: [Result<(), Refusal>; 2],
    vaults: [Result<u64, Refusal>; 2],
}

/// A pair, opened.
///
/// # What a pair keeps across its states
///
/// The token programs of its two mints, read once, and the addresses of
/// what the program keeps of each token, derived once: a pair opened again
/// ([`Pool::reopen`]) carries them over, its mints being written once.
#[derive(Debug, Clone)]
pub struct StablePair {
    key: Address,
    state: PairState,
    x: Side,
    y: Side,
    tokens: [Token; 2],
    worked: Worked<Read>,
}

/// What a swap of a query meets: the fee it is swapped at, the fees the
/// exchange holds and what the output's vault does.
struct Met {
    bps: u64,
    fee_balance: u64,
    held: u64,
}

impl StablePair {
    /// **The pair at `key`, from what `accounts` hold of it**: its own
    /// account and its two mints. What [`dad_venue::Venue::open`] opens,
    /// as its own type.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<StablePair, Refusal> {
        StablePair::open(key, accounts, None)
    }

    fn open(
        key: Address,
        accounts: &dyn Accounts,
        kept: Option<&StablePair>,
    ) -> Result<StablePair, Refusal> {
        // Only an account the venue's program owns is opened.
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PairState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pair"))?;
        let mints = [state.mint_x, state.mint_y];
        if mints[0] == mints[1] {
            return Err(Refusal::Degenerate("the pair's two mints are one"));
        }
        let (x, y, tokens) = match kept.filter(|kept| [kept.x.mint, kept.y.mint] == mints) {
            Some(kept) => (kept.x, kept.y, kept.tokens),
            None => {
                // The program finds a swap's pair at the address its mints
                // make.
                if program::pair(&mints[0], &mints[1], state.bump) != Some(key) {
                    return Err(Refusal::Degenerate(
                        "the pair is not at the address of its mints",
                    ));
                }
                let side = |mint| -> Result<Side, Refusal> {
                    Ok(Side {
                        mint,
                        token_program: token_program_of(accounts, &mint)?,
                        native: false,
                    })
                };
                let token = |mint| {
                    Token::of(mint).ok_or(Refusal::Degenerate(
                        "an address of the pair cannot be derived",
                    ))
                };
                (
                    side(mints[0])?,
                    side(mints[1])?,
                    [token(&mints[0])?, token(&mints[1])?],
                )
            }
        };
        Ok(StablePair {
            key,
            state,
            x,
            y,
            tokens,
            worked: Worked::NONE,
        })
    }

    /// The pair's account, as it was opened.
    pub fn state(&self) -> &PairState {
        &self.state
    }

    fn exchange(accounts: &dyn Accounts) -> Result<Exchange, Refusal> {
        let account = accounts.owned(&EXCHANGE, &PROGRAM)?;
        let exchange = Exchange::decode(&account.data)
            .ok_or(Refusal::Degenerate("the exchange's account is not one"))?;
        if exchange.frozen {
            return Err(Refusal::Inactive(FROZEN));
        }
        Ok(exchange)
    }

    /// A mint the module prices: one that is not paused, and moves whole
    /// with no program called on the transfer.
    fn priced(accounts: &dyn Accounts, side: &Side) -> Result<(), Refusal> {
        if side.token_program == TOKEN_PROGRAM {
            return Ok(());
        }
        let mint = accounts.owned(&side.mint, &side.token_program)?;
        match movable_fee(&mint.data, MintOf::Pair)?.filter(|fee| fee.charges(None)) {
            Some(_) => Err(Refusal::Unsupported(TRANSFER_FEE)),
            None => Ok(()),
        }
    }

    /// What the vault of `side` holds: a token account of its mint, not
    /// frozen.
    fn held(accounts: &dyn Accounts, side: &Side, token: &Token) -> Result<u64, Refusal> {
        let account = accounts.owned(&token.vault, &side.token_program)?;
        let account = token_account::decode(&account.data, &side.token_program)
            .filter(|account| account.mint == side.mint)
            .ok_or(Refusal::Degenerate(
                "a vault of the pair is not a token account of its mint",
            ))?;
        if account.frozen {
            return Err(Refusal::Inactive("a vault of the pair is frozen"));
        }
        Ok(account.amount)
    }

    fn read(&self, accounts: &dyn Accounts) -> Read {
        Read {
            exchange: Self::exchange(accounts),
            mints: [&self.x, &self.y].map(|side| Self::priced(accounts, side)),
            vaults: [(&self.x, &self.tokens[0]), (&self.y, &self.tokens[1])]
                .map(|(side, token)| Self::held(accounts, side, token)),
        }
    }

    /// The place in the pair of the mint that goes in.
    fn place(&self, input: &Address) -> Result<usize, Refusal> {
        if *input == self.x.mint {
            Ok(0)
        } else if *input == self.y.mint {
            Ok(1)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// The fee of a swap of the mint at `input`, as the program takes it.
    fn rate(&self, input: usize) -> Result<u64, Refusal> {
        price::rate([self.state.x_to_y_bps, self.state.y_to_x_bps][input])
            .ok_or(Refusal::Inactive(NO_RATE))
    }

    /// **What a swap of `q` meets**, in the contract's order: zero, the
    /// mint, the fee that way, the exchange, the mints, the vaults.
    fn meet(&self, q: &Query<'_>) -> Result<Met, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let input = self.place(&q.input)?;
        let bps = self.rate(input)?;
        let read;
        let read = match self.worked.at(q.accounts) {
            Some(read) => read,
            None => {
                read = self.read(q.accounts);
                &read
            }
        };
        let exchange = read.exchange.clone()?;
        read.mints[0].clone()?;
        read.mints[1].clone()?;
        read.vaults[input].clone()?;
        Ok(Met {
            bps,
            fee_balance: exchange.fee_balance,
            held: read.vaults[1 - input].clone()?,
        })
    }
}

impl Pool for StablePair {
    fn info(&self) -> &'static Info {
        &INFO
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        Pair {
            base: self.x,
            quote: self.y,
        }
    }

    /// The exchange, both vaults, and each Token-2022 mint (what its
    /// transfers do).
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let mut reads = vec![EXCHANGE, self.tokens[0].vault, self.tokens[1].vault];
        for side in [&self.x, &self.y] {
            if side.token_program != TOKEN_PROGRAM {
                reads.push(side.mint);
            }
        }
        reads
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let met = self.meet(q)?;
        // The program has no pinned output: nothing to price that way.
        if q.mode == Mode::ExactOut {
            return Err(Refusal::Unsupported("the venue pins no output"));
        }
        let Swapped { fee, out } = price::swapped(q.amount, met.bps)
            .filter(|swapped| swapped.out != 0 && swapped.out <= met.held)
            // The exchange counts its fees in a `u64`.
            .filter(|swapped| met.fee_balance.checked_add(swapped.fee).is_some())
            .ok_or(Refusal::NoDepth)?;
        Ok(Quoted {
            amount: out,
            fee_amount: fee,
            fee_mint: if q.input == self.x.mint {
                self.y.mint
            } else {
                self.x.mint
            },
            walk_steps: None,
        })
    }

    /// Refused as a quote is for the pair's state, never for the amount or
    /// the mode: `no_depth` where the output's vault is empty.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        let met = self.meet(q)?;
        if met.held == 0 {
            return Err(Refusal::NoDepth);
        }
        price::at_spot(q.amount, met.bps, q.mode == Mode::ExactIn).ok_or(Refusal::NoDepth)
    }

    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            StablePair::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The exchange, the mints and the vaults, which are all a quote reads.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.read(accounts));
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        let (input, gives, receives) = if req.input == self.x.mint && req.output == self.y.mint {
            (0, self.x, self.y)
        } else if req.input == self.y.mint && req.output == self.x.mint {
            (1, self.y, self.x)
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        // What the program cannot do is answered from the descriptor,
        // before anything is read.
        if req.mode == Mode::ExactOut {
            return Err(Decline::ExactOutShape("the venue pins no output"));
        }
        self.rate(input)?;
        Self::exchange(accounts)?;
        let account = |owner: &Address, side: &Side| {
            pda::ata(owner, &side.token_program, &side.mint)
                .ok_or(Decline::Layout("an address of the swap cannot be derived"))
        };
        let source = account(&req.trader, &gives)?;
        let destination = account(&req.recipient, &receives)?;
        let swap = trade::swap(
            &trade::Accounts {
                pair: self.key,
                trader: req.trader,
                source,
                destination,
                gives,
                receives,
                token_in: self.tokens[input],
                token_out: self.tokens[1 - input],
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
