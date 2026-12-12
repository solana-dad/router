//! **A pool, opened**: what its account said when it was written. A quote
//! reads the pool's two vaults and nothing else, once for a state that
//! stands ([`Pool::work_out`]); a leg reads nothing and derives the
//! wallet's two token accounts.

use std::sync::Arc;

use dad_token::address::TOKEN_PROGRAM;
use dad_token::{account as token_account, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, JitRead, JitReads, Leg, LegReq, Mode, Pair, Pool,
    Query, Quoted, Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{AmmInfo, Status};
use crate::price::{self, Fee, Priced};
use crate::program::{self, PROGRAM};
use crate::trade::{self, Amounts};
use crate::INFO;

/// What a swap is declared at: the most it burns and a fifth more. On the
/// recorded pools a swap burns 14,800 to 16,400 units, the first swap of a
/// pool that waits and the first of an epoch included. On states written
/// over them it reaches 17,045, with fees over denominators of thirty bits
/// and more, which no pool has, at the first swap of an epoch and of a
/// pool that waits: a margin of 17%, still under the number.
///
/// The number is the swap's alone: what a transaction carries beside it
/// is the assembler's to count. Measured on the same pools, the creation
/// of a token account that finds its account there burns 4,338 to 14,838
/// units, by the address, and one that creates the account 13,417 to
/// 23,917: each is declared by itself (`dad_tx::budget::Creation`).
const SWAP_COMPUTE_UNITS: u32 = 20_000;

const NOT_OPEN_YET: &str = "the pool is not open yet";
const NO_SWAP: &str = "the pool's status does not swap";

/// **The reserves a swap is priced on**: each vault's balance less the
/// fees the pool owes out of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reserves {
    /// Of the coin, the pool's base.
    pub coin: u64,
    /// Of the pc, the pool's quote.
    pub pc: u64,
    /// What the two vaults hold, the fees owed in it.
    pub coin_vault: u64,
    pub pc_vault: u64,
}

/// A pool, opened.
///
/// # What a pool keeps across its states
///
/// The authority of its vaults, which is the program's address for the
/// nonce the pool's account states. A pool opened again
/// ([`Pool::reopen`]) carries it over while the account states the same
/// nonce, and derives it again where it states another. Every pool found
/// on chain states the nonce whose authority is a constant
/// ([`program::AUTHORITY`]): opening one derives nothing.
#[derive(Debug, Clone)]
pub struct V4Pool {
    key: Address,
    state: AmmInfo,
    status: Status,
    authority: Address,
    coin: Side,
    pc: Side,
    /// The reserves a pool opened from its frames was given
    /// ([`V4Pool::from_frame`]): its quotes read no vault. `None` on a
    /// pool opened from its account.
    stated: Option<Reserves>,
    /// The reserves, as they are refused, where the caller's accounts
    /// stand.
    worked: Worked<Result<Reserves, Refusal>>,
}

impl V4Pool {
    /// **The pool at `key`, from what `accounts` hold of it**: its own
    /// account. What [`dad_venue::Venue::open`] opens, as its own type,
    /// for a caller that asks it what the contract does not.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<V4Pool, Refusal> {
        V4Pool::open(key, accounts, None)
    }

    pub(crate) fn open(
        key: Address,
        accounts: &dyn Accounts,
        kept: Option<&V4Pool>,
    ) -> Result<V4Pool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = AmmInfo::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        V4Pool::opened(key, state, kept, None)
    }

    /// The pool of `state`, its account's, with the reserves its frames
    /// state where it is opened from them.
    pub(crate) fn opened(
        key: Address,
        state: AmmInfo,
        kept: Option<&V4Pool>,
        stated: Option<Reserves>,
    ) -> Result<V4Pool, Refusal> {
        let status = match Status::of(state.status) {
            Some(Status::Uninitialized) => {
                return Err(Refusal::Degenerate("the account was never made a pool"))
            }
            Some(status) => status,
            None => {
                return Err(Refusal::Unsupported(
                    "a status of the pool this module does not know",
                ))
            }
        };
        if state.coin_mint == state.pc_mint {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        // The authority is the nonce's: carried over while the nonce is
        // the same.
        let authority = match kept.filter(|kept| kept.state.nonce == state.nonce) {
            Some(kept) => kept.authority,
            None => program::authority(state.nonce).ok_or(Refusal::Degenerate(
                "the pool's nonce gives its vaults no authority",
            ))?,
        };
        // The program trades the mints of the token program and no other:
        // both sides are its token accounts, and SOL is traded wrapped.
        let side = |mint: Address| Side {
            mint,
            token_program: TOKEN_PROGRAM,
            native: false,
        };
        Ok(V4Pool {
            key,
            status,
            authority,
            coin: side(state.coin_mint),
            pc: side(state.pc_mint),
            state,
            stated,
            worked: Worked::NONE,
        })
    }

    /// The same pool on `reserves`, as its frames state them.
    pub(crate) fn with_reserves(&self, reserves: Reserves) -> V4Pool {
        V4Pool {
            stated: Some(reserves),
            worked: Worked::NONE,
            ..self.clone()
        }
    }

    /// The fee a swap is charged on its input, as the pool states it.
    pub const fn fee(&self) -> Fee {
        Fee {
            numerator: self.state.swap_fee_numerator,
            denominator: self.state.swap_fee_denominator,
        }
    }

    /// **The whole fee a swap that gives `input` is charged, in basis
    /// points**, rounded up. It is the pool's own fraction of the input,
    /// the same whichever mint goes in and whatever the amount, but for
    /// its rounding up to an atom: always `Some` for a mint of the pool
    /// that trades at `clock`.
    ///
    /// A refusal is the one a quote would give for the pool's state: a
    /// pool that does not swap, or not yet, a fee that is the whole swap.
    pub fn fee_bps(&self, input: &Address, clock: &Clock) -> Result<Option<u64>, Refusal> {
        self.coin_in(input)?;
        self.swaps_at(clock)?;
        let fee = self.fee();
        if !fee.charges_less_than_all() {
            return Err(WHOLE_FEE);
        }
        Ok(fee.bps())
    }

    /// **The reserves a swap is priced on now**, from the pool's two
    /// vaults as the caller holds them: each balance less the fees the
    /// pool owes out of it. Not the vaults' balances. On a pool opened
    /// from its frames, the reserves its last frame states: no vault is
    /// read.
    pub fn tracked_reserves(&self, accounts: &dyn Accounts) -> Result<Reserves, Refusal> {
        if let Some(stated) = self.stated {
            return Ok(stated);
        }
        let coin_vault = self.vault(accounts, &self.state.coin_vault, &self.coin)?;
        let pc_vault = self.vault(accounts, &self.state.pc_vault, &self.pc)?;
        let owed = Refusal::Degenerate("a vault holds less than the fees the pool owes");
        Ok(Reserves {
            coin: coin_vault
                .checked_sub(self.state.need_take_pnl_coin)
                .ok_or(owed.clone())?,
            pc: pc_vault
                .checked_sub(self.state.need_take_pnl_pc)
                .ok_or(owed)?,
            coin_vault,
            pc_vault,
        })
    }

    /// The same, as they were worked out or as they read.
    fn reserves(&self, accounts: &dyn Accounts) -> Result<Reserves, Refusal> {
        match self.worked.at(accounts) {
            Some(reserves) => reserves.clone(),
            None => self.tracked_reserves(accounts),
        }
    }

    /// The balance of a vault of the pool, which must be an account of
    /// the token program, of `side`'s mint, held by the pool's authority,
    /// that can move.
    fn vault(&self, accounts: &dyn Accounts, vault: &Address, side: &Side) -> Result<u64, Refusal> {
        let account = accounts.owned(vault, &TOKEN_PROGRAM)?;
        let account = token_account::decode(&account.data, &TOKEN_PROGRAM).ok_or(
            Refusal::Degenerate("a vault of the pool is not a token account"),
        )?;
        if account.mint != side.mint {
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

    /// `true` for a swap that gives the coin.
    fn coin_in(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.coin.mint {
            Ok(true)
        } else if *input == self.pc.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// Whether the pool's status lets it swap at `clock`.
    fn swaps_at(&self, clock: &Clock) -> Result<(), Refusal> {
        match self.status {
            Status::Swaps => Ok(()),
            Status::WaitingTrade => {
                let open =
                    i128::from(clock.unix_timestamp) >= i128::from(self.state.pool_open_time);
                if open {
                    Ok(())
                } else {
                    Err(Refusal::Inactive(NOT_OPEN_YET))
                }
            }
            Status::NoSwap | Status::Uninitialized => Err(Refusal::Inactive(NO_SWAP)),
        }
    }

    fn priced(&self, q: &Query<'_>) -> Result<Priced, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let coin_in = self.coin_in(&q.input)?;
        self.swaps_at(q.clock)?;
        let fee = self.fee();
        if !fee.charges_less_than_all() {
            return Err(WHOLE_FEE);
        }
        let reserves = self.reserves(q.accounts)?;
        let (reserve_in, reserve_out, vault_in) = if coin_in {
            (reserves.coin, reserves.pc, reserves.coin_vault)
        } else {
            (reserves.pc, reserves.coin, reserves.pc_vault)
        };
        // Nothing on the side a swap pays into is no pool to swap on. The
        // curve has no output by itself where the other side is empty.
        if reserve_in == 0 {
            return Err(Refusal::NoDepth);
        }
        let priced = match q.mode {
            Mode::ExactIn => price::exact_in(q.amount, reserve_in, reserve_out, fee),
            Mode::ExactOut => price::exact_out(q.amount, reserve_in, reserve_out, fee),
        }
        .ok_or(Refusal::NoDepth)?;
        if priced.amount == 0 {
            return Err(Refusal::NoDepth);
        }
        // The vault takes the whole input, the fee in it: past the most a
        // balance can be there is no swap.
        let taken = match q.mode {
            Mode::ExactIn => q.amount,
            Mode::ExactOut => priced.amount,
        };
        if vault_in.checked_add(taken).is_none() {
            return Err(Refusal::NoDepth);
        }
        Ok(priced)
    }
}

const WHOLE_FEE: Refusal = Refusal::Degenerate("the pool's swap fee is the whole swap or more");

impl V4Pool {
    /// **What `q.amount` is worth at the pool's price before a swap moves
    /// it** ([`Pool::at_spot`]): the two reserves a swap is priced on and
    /// the fee's fraction, as [`price::at_spot`] applies them.
    ///
    /// It reads the two vaults a quote reads, and is refused as a quote is
    /// for the pool's state: a status that does not swap, or not yet, a
    /// fee of the whole swap, a vault that is not the pool's or is frozen.
    /// `no_depth` is a side with nothing, and a vault of the input at the
    /// most a balance can be: no amount trades that way.
    fn spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let coin_in = self.coin_in(&q.input)?;
        self.swaps_at(q.clock)?;
        let fee = self.fee();
        if !fee.charges_less_than_all() {
            return Err(WHOLE_FEE);
        }
        let reserves = self.reserves(q.accounts)?;
        let (reserve_in, reserve_out, vault_in) = if coin_in {
            (reserves.coin, reserves.pc, reserves.coin_vault)
        } else {
            (reserves.pc, reserves.coin, reserves.pc_vault)
        };
        if vault_in == u64::MAX {
            return Err(Refusal::NoDepth);
        }
        price::at_spot(
            q.amount,
            reserve_in,
            reserve_out,
            fee,
            q.mode == Mode::ExactIn,
        )
        .ok_or(Refusal::NoDepth)
    }
}

impl Pool for V4Pool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// Each vault's balance less the profit the pool counts against it
    /// (`need_take_pnl`), and the pool's fee on the input where it is a
    /// whole number of parts per million (25 / 10,000 is 2,500).
    fn jit(&self, input: &Address, _accounts: &dyn Accounts, _clock: &Clock) -> Option<JitReads> {
        let coin_in = if *input == self.coin.mint {
            true
        } else if *input == self.pc.mint {
            false
        } else {
            return None;
        };
        let fee = self.fee();
        if !fee.charges_less_than_all()
            || (u128::from(fee.numerator) * 1_000_000) % u128::from(fee.denominator) != 0
        {
            return None;
        }
        let fee_in =
            u32::try_from(u128::from(fee.numerator) * 1_000_000 / u128::from(fee.denominator))
                .ok()?;
        let side = |vault: Address, pnl_at: u16| {
            vec![
                JitRead {
                    account: vault,
                    neg: false,
                    off: 64,
                    signed: false,
                },
                JitRead {
                    account: self.key,
                    neg: true,
                    off: pnl_at,
                    signed: false,
                },
            ]
        };
        let coin = side(self.state.coin_vault, AmmInfo::NEED_TAKE_PNL_COIN_AT);
        let pc = side(self.state.pc_vault, AmmInfo::NEED_TAKE_PNL_PC_AT);
        let (input, output) = if coin_in { (coin, pc) } else { (pc, coin) };
        Some(JitReads {
            bins: None,
            fee_in_ppm: fee_in,
            fee_out_ppm: 0,
            input,
            output,
            cl: None,
            curve: None,
        })
    }

    fn key(&self) -> Address {
        self.key
    }

    /// The coin is the base and the pc the quote, as the pool orders
    /// them.
    fn pair(&self) -> Pair {
        Pair {
            base: self.coin,
            quote: self.pc,
        }
    }

    /// The pool's two vaults: the reserves are their balances. None on a
    /// pool opened from its frames, whose reserves the frames state.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        if self.stated.is_some() {
            return Vec::new();
        }
        vec![self.state.coin_vault, self.state.pc_vault]
    }

    fn touch(&self, _base_in: bool, _amount: u64) -> u64 {
        let worked = self.worked.value().map_or(0, |worked| match worked {
            Ok(reserves) => reserves.coin ^ reserves.pc_vault,
            Err(_) => 1,
        });
        worked
            ^ u64::from(matches!(self.status, Status::Uninitialized))
            ^ u64::from(self.coin.mint.as_array()[0])
            ^ u64::from(self.coin.mint.as_array()[31])
            ^ u64::from(self.pc.mint.as_array()[0])
            ^ u64::from(self.pc.mint.as_array()[31])
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        self.priced(q).map(|priced| Quoted {
            amount: priced.amount,
            fee_amount: priced.fee,
            fee_mint: q.input,
            walk_steps: None,
        })
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.spot(q)
    }

    /// The pool at the state its account has now, with the authority that
    /// was derived for it while its nonce is the same ([`V4Pool`]).
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            V4Pool::open(self.key, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The reserves, which are all a quote reads.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| self.tracked_reserves(accounts));
    }

    fn leg(&self, req: &LegReq, _accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let (gives, receives) = if req.input == self.coin.mint && req.output == self.pc.mint {
            (&self.coin, &self.pc)
        } else if req.input == self.pc.mint && req.output == self.coin.mint {
            (&self.pc, &self.coin)
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        // A swap with no quote has no leg: on a pool whose status does not
        // swap, or not yet.
        self.swaps_at(clock)?;
        // The only addresses a leg derives: the wallets' two token
        // accounts.
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source =
            pda::ata(&req.trader, &gives.token_program, &gives.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &receives.token_program, &receives.mint).ok_or(no_address)?;
        // The limit is the request's own.
        let amounts = match req.mode {
            Mode::ExactIn => Amounts::ExactIn {
                amount_in: req.amount_in,
                min_out: req.min_out(),
            },
            Mode::ExactOut => Amounts::ExactOut {
                amount_out: req.amount_out,
                max_in: req.max_in(),
            },
        };
        let swap = trade::swap_v2(
            &trade::Accounts {
                pool: self.key,
                authority: self.authority,
                coin_vault: self.state.coin_vault,
                pc_vault: self.state.pc_vault,
                source,
                destination,
                trader: req.trader,
            },
            amounts,
        );
        let needs = |address: Address, owner: Address, side: &Side| TokenAccount {
            address,
            owner,
            mint: side.mint,
            token_program: side.token_program,
        };
        Ok(Leg {
            swap,
            // A pinned output goes verbatim: its first amount is the most
            // to give, not the input.
            amount_in_at: match req.mode {
                Mode::ExactIn => Some(trade::FIRST_AMOUNT_AT),
                Mode::ExactOut => None,
            },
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
            compute_units: SWAP_COMPUTE_UNITS,
        })
    }
}
