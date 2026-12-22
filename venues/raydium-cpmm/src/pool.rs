//! **A pool, opened**: what its account said when it was written. A quote
//! reads the pool's config and its two vaults, and a mint that can come to
//! stop or to tax a transfer, once for a state that stands
//! ([`Pool::work_out`]); a leg reads nothing and derives the wallets'
//! two token accounts.

use std::sync::Arc;

use dad_token::address::{TOKEN_2022_PROGRAM, TOKEN_PROGRAM};
use dad_token::fee::TransferFeeConfig;
use dad_token::mint::MintOf;
use dad_token::{account as token_account, ceiling, mint as token_mint, pda};
use dad_venue::{
    Accounts, Address, Clock, Decline, Info, JitRead, JitReads, Leg, LegReq, Mode, Pair, Pool,
    Query, Quoted, Reading, Refusal, Side, TokenAccount, Walk, Worked,
};

/// Where a token account keeps its amount.
const TOKEN_AMOUNT_AT: u16 = 64;

use crate::accounts::{AmmConfig, CreatorFeeOn, PoolState, STATUS_SWAP_DISABLED};
use crate::price::{self, Rates, Swap, RATE_DENOMINATOR};
use crate::program::{AUTHORITY, AUTHORITY_BUMP, PROGRAM};
use crate::trade::{self, Amounts};
use crate::INFO;

/// **What a swap is declared at**, by what the pool is: a model of what
/// its instruction burns, measured on the venue's program
/// ([`CpmmPool::compute_units`]).
///
/// A swap of two mints of the token program burns 24,400 to 25,350
/// compute units, whichever way and in whichever mode, from a million
/// atoms to the most a wallet can hold, whatever the wallet and the
/// config, with a creator's fee on either side or none: the number is
/// over the most of them.
const SWAP_COMPUTE_UNITS: u32 = 25_500;
/// What a side under Token-2022 adds: its transfer, and the mint read
/// for what it withholds.
const TOKEN_2022_SIDE_COMPUTE_UNITS: u32 = 3_000;
/// What a mint that carries a transfer fee adds to its side, whatever
/// the fee: the fee worked out by the program and again by Token-2022,
/// and kept apart in the account it is withheld in.
const TRANSFER_FEE_COMPUTE_UNITS: u32 = 1_700;
/// What each extension of a Token-2022 mint adds to its side: the
/// program and Token-2022 look a mint's extensions up one after the
/// other, some sixteen times a swap, and an extension written before the
/// ones they look for is passed every time.
const MINT_EXTENSION_COMPUTE_UNITS: u32 = 270;
/// What is counted for each extension a wallet can give its own token
/// account of a Token-2022 mint, switched off as it may be: the
/// account's extensions are looked up too, and passed. The leg knows
/// nothing of the wallet's accounts, so its number counts every one a
/// wallet can give ([`WALLET_EXTENSIONS`], and one more for each of
/// [`CONFIDENTIAL_TRANSFER_MINT`] and [`CONFIDENTIAL_TRANSFER_FEE_CONFIG`]
/// the mint carries). It is the sum that is held, not each one: given
/// together, they cost 124 each on average at most; one alone, the guard
/// against calls from other programs, up to 140; the two any account can
/// take, up to 248 together, under the 250 counted for them.
const WALLET_EXTENSION_COMPUTE_UNITS: u32 = 125;
/// What any token account under Token-2022 can be given: a memo asked of
/// every transfer in, and the guard against calls from other programs.
const WALLET_EXTENSIONS: u32 = 2;
/// A mint's extension that lets its accounts take the confidential state
/// of an account.
const CONFIDENTIAL_TRANSFER_MINT: u16 = 4;
/// A mint's extension that lets its accounts take what they owe in
/// confidential fees.
const CONFIDENTIAL_TRANSFER_FEE_CONFIG: u16 = 16;

const SWAPS_DISABLED: &str = "the pool's swaps are disabled";
const NOT_OPEN_YET: &str = "the pool is not open yet";
const NO_SWAP_AT_THESE_FEES: Refusal = Refusal::Degenerate(
    "the config's fees are the whole of a swap or more, or nothing where the program divides by \
     them",
);

/// **The reserves a swap is priced on**: each vault's balance less the
/// fees the pool owes out of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Reserves {
    pub token_0: u64,
    pub token_1: u64,
    /// What the two vaults hold, the fees owed in it.
    pub vault_0: u64,
    pub vault_1: u64,
}

/// A pool, opened.
///
/// # What a pool keeps across its states
///
/// Nothing derived: a pool's account names its config, its vaults and the
/// account its swaps write a price to, and the authority of every pool's
/// vaults is one constant. A pool opened again ([`Pool::reopen`]) is the
/// pool opened from what the accounts hold now, and neither derives an
/// address.
#[derive(Debug, Clone)]
pub struct CpmmPool {
    key: Address,
    state: PoolState,
    /// The token the creator's fee is taken in, and whether the pool
    /// takes one at all.
    creator_side: CreatorFeeOn,
    takes_creator_fee: bool,
    /// What the pool owes out of each vault.
    owed_0: u64,
    owed_1: u64,
    token_0: Side,
    token_1: Side,
    /// Whether a quote reads the mint of each side again: one that can
    /// come to stop or to tax a transfer.
    watched_0: bool,
    watched_1: bool,
    /// What a swap on the pool is declared at. `None` on a pool opened
    /// from its creation without a mint under Token-2022: its leg reads
    /// the mint.
    compute_units: Option<u32>,
    /// The reserves a pool opened from its frames was given
    /// ([`CpmmPool::from_frame`]): its quotes read no vault. `None` on a
    /// pool opened from its account.
    stated: Option<Reserves>,
    /// What its quotes read, where the caller's accounts stand.
    worked: Worked<Read>,
}

/// What a quote withholds of each side's mint, token 0's first, as each is
/// refused.
type MintFees = [Result<Option<TransferFeeConfig>, Refusal>; 2];

/// **What a pool's quotes read**, each as it is refused.
#[derive(Debug, Clone)]
struct Read {
    /// The rates of a swap that gives token 0, then of one that takes it.
    rates: [Result<Rates, Refusal>; 2],
    reserves: Result<Reserves, Refusal>,
    /// Where a quote reads a mint.
    fees: Option<Box<MintFees>>,
}

/// Where a pool's mints under Token-2022 are known from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mints {
    /// Read when the pool is opened.
    Read,
    /// Not read: whether its creation moved each, token 0's first, whole
    /// into its vault. A quote reads one that was not; a leg reads both.
    Shown([bool; 2]),
}

/// What the pool keeps of a mint under Token-2022, read when it is
/// opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Extended {
    /// Whether a quote reads the mint again at every call: one with an
    /// extension that can come to stop a transfer or to withhold a part
    /// of it. Which extensions a mint has is settled when it is created;
    /// what they say is not.
    watched: bool,
    /// What a swap burns more for the mint ([`CpmmPool::compute_units`]).
    compute_units: u32,
}

impl Extended {
    /// A mint of the token program: no extension, never read.
    const NONE: Extended = Extended {
        watched: false,
        compute_units: 0,
    };

    fn of(mint: &[u8]) -> Result<Extended, Refusal> {
        let guards = token_mint::transfer_guards(mint)?;
        let taxed = token_mint::transfer_fee_config(mint)?.is_some();
        // Every entry reads: `transfer_guards` walked them all.
        let (extensions, the_wallets) = token_mint::extensions(mint)?.fold(
            (0u32, WALLET_EXTENSIONS),
            |(extensions, the_wallets), entry| {
                let one_more = matches!(
                    entry,
                    Ok((
                        CONFIDENTIAL_TRANSFER_MINT | CONFIDENTIAL_TRANSFER_FEE_CONFIG,
                        _
                    ))
                );
                (
                    extensions.saturating_add(1),
                    the_wallets.saturating_add(u32::from(one_more)),
                )
            },
        );
        let mut compute_units = TOKEN_2022_SIDE_COMPUTE_UNITS
            .saturating_add(MINT_EXTENSION_COMPUTE_UNITS.saturating_mul(extensions))
            .saturating_add(WALLET_EXTENSION_COMPUTE_UNITS.saturating_mul(the_wallets));
        if taxed {
            compute_units = compute_units.saturating_add(TRANSFER_FEE_COMPUTE_UNITS);
        }
        Ok(Extended {
            watched: guards.guarded || guards.non_transferable || taxed,
            compute_units,
        })
    }
}

impl CpmmPool {
    /// **The pool at `key`, from what `accounts` hold of it**: its own
    /// account, and each of its mints that is under Token-2022. What
    /// [`dad_venue::Venue::open`] opens, as its own type, for a caller
    /// that asks it what the contract does not.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<CpmmPool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        CpmmPool::opened(key, state, None, Mints::Read, accounts)
    }

    /// The pool of `state`, its account's, with the reserves its frames
    /// state where it is opened from them, and each of its mints under
    /// Token-2022 as `accounts` hold it.
    pub(crate) fn opened(
        key: Address,
        state: PoolState,
        stated: Option<Reserves>,
        mints: Mints,
        accounts: &dyn Accounts,
    ) -> Result<CpmmPool, Refusal> {
        let creator_side = CreatorFeeOn::of(state.creator_fee_on).ok_or(Refusal::Unsupported(
            "a side of the creator's fee this module does not know",
        ))?;
        let takes_creator_fee = match state.enable_creator_fee {
            0 => false,
            1 => true,
            _ => {
                return Err(Refusal::Degenerate(
                    "the pool's creator fee is neither on nor off",
                ))
            }
        };
        // The program signs for the vaults with the bump the pool states,
        // and their authority is the address of one bump.
        if state.auth_bump != AUTHORITY_BUMP {
            return Err(Refusal::Degenerate(
                "the pool's bump is not its vaults' authority's",
            ));
        }
        if state.token_0_mint == state.token_1_mint {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        let (owed_0, owed_1) = state.owed().ok_or(Refusal::Degenerate(
            "the fees the pool owes are past an amount",
        ))?;
        // A mint under the token program has no extension and is not
        // read. One under Token-2022 is read once here: whether it can
        // come to stop or to tax a transfer; or, on a pool opened from its
        // creation, not read where the creation moved it whole into its
        // vault, and read at every quote where it did not.
        let side = |mint: Address,
                    token_program: Address,
                    whole: Option<bool>|
         -> Result<(Side, Option<Extended>), Refusal> {
            let extended = if token_program == TOKEN_PROGRAM {
                Some(Extended::NONE)
            } else if token_program == TOKEN_2022_PROGRAM {
                match whole {
                    None => Some(Extended::of(
                        &accounts.owned(&mint, &TOKEN_2022_PROGRAM)?.data,
                    )?),
                    Some(_) => None,
                }
            } else {
                return Err(Refusal::Degenerate(
                    "a token program of the pool is not a token program",
                ));
            };
            Ok((
                Side {
                    mint,
                    token_program,
                    // Both sides are token accounts: SOL is traded wrapped.
                    native: false,
                },
                extended,
            ))
        };
        let whole = match mints {
            Mints::Read => [None, None],
            Mints::Shown(whole) => whole.map(Some),
        };
        let (token_0, extended_0) = side(state.token_0_mint, state.token_0_program, whole[0])?;
        let (token_1, extended_1) = side(state.token_1_mint, state.token_1_program, whole[1])?;
        let watched = |extended: Option<Extended>, whole: Option<bool>| match extended {
            Some(extended) => extended.watched,
            None => whole != Some(true),
        };
        let compute_units = match (extended_0, extended_1) {
            (Some(extended_0), Some(extended_1)) => Some(
                SWAP_COMPUTE_UNITS
                    .saturating_add(extended_0.compute_units)
                    .saturating_add(extended_1.compute_units),
            ),
            _ => None,
        };
        Ok(CpmmPool {
            key,
            state,
            creator_side,
            takes_creator_fee,
            owed_0,
            owed_1,
            token_0,
            token_1,
            watched_0: watched(extended_0, whole[0]),
            watched_1: watched(extended_1, whole[1]),
            compute_units,
            stated,
            worked: Worked::NONE,
        })
    }

    /// The same pool on `reserves`, as its frames state them.
    pub(crate) fn with_reserves(&self, reserves: Reserves) -> CpmmPool {
        CpmmPool {
            stated: Some(reserves),
            worked: Worked::NONE,
            ..self.clone()
        }
    }

    /// Whether a swap that gives `input` gives token 0.
    fn zero_for_one(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.token_0.mint {
            Ok(true)
        } else if *input == self.token_1.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// Whether the pool swaps at `clock`: its status lets it, and the
    /// time it opens at has come. The program reads the clock's seconds
    /// unsigned, as the time is kept.
    fn swaps_at(&self, clock: &Clock) -> Result<(), Refusal> {
        if self.state.status & STATUS_SWAP_DISABLED != 0 {
            return Err(Refusal::Inactive(SWAPS_DISABLED));
        }
        if clock.unix_timestamp.cast_unsigned() < self.state.open_time {
            return Err(Refusal::Inactive(NOT_OPEN_YET));
        }
        Ok(())
    }

    /// [`CpmmPool::rates_of`], as it was worked out or as it reads.
    fn rates_at(&self, read: Reading<'_, Read>, zero_for_one: bool) -> Result<Rates, Refusal> {
        match read.worked {
            Some(worked) => worked.rates[usize::from(!zero_for_one)].clone(),
            None => self.rates_of(read.accounts, zero_for_one),
        }
    }

    /// [`CpmmPool::tracked_reserves`], as they were worked out or as they
    /// read.
    fn reserves_at(&self, read: Reading<'_, Read>) -> Result<Reserves, Refusal> {
        match read.worked {
            Some(worked) => worked.reserves.clone(),
            None => self.tracked_reserves(read.accounts),
        }
    }

    /// [`CpmmPool::transfer_fee`] of the mint of token 0 (`zero`) or of
    /// token 1, as it was worked out or as it reads.
    fn fee_at(
        &self,
        read: Reading<'_, Read>,
        zero: bool,
    ) -> Result<Option<TransferFeeConfig>, Refusal> {
        match read.worked {
            Some(worked) => match &worked.fees {
                Some(fees) => fees[usize::from(!zero)].clone(),
                None => Ok(None),
            },
            None if zero => Self::transfer_fee(read.accounts, (&self.token_0, self.watched_0)),
            None => Self::transfer_fee(read.accounts, (&self.token_1, self.watched_1)),
        }
    }

    /// The rates of the pool's config as the caller holds it, for a swap
    /// that crosses the pool `zero_for_one` or the other way: the
    /// creator's rate where the pool takes one, on the side its token is.
    fn rates_of(&self, accounts: &dyn Accounts, zero_for_one: bool) -> Result<Rates, Refusal> {
        let config = accounts.owned(&self.state.amm_config, &PROGRAM)?;
        let config = AmmConfig::decode(&config.data)
            .ok_or(Refusal::Degenerate("the pool's config does not read"))?;
        let rates = Rates {
            trade: config.trade_fee_rate,
            creator: if self.takes_creator_fee {
                config.creator_fee_rate
            } else {
                0
            },
            creator_on_input: self.creator_side.on_input(zero_for_one),
            protocol: config.protocol_fee_rate,
            fund: config.fund_fee_rate,
        };
        match rates.kept() {
            Some(_) => Ok(rates),
            None => Err(NO_SWAP_AT_THESE_FEES),
        }
    }

    /// **The rates a swap that gives `input` is charged at**, from the
    /// pool's config as the caller holds it: the trade fee, and the
    /// creator's where the pool takes one, with the side it is taken on
    /// that way.
    pub fn rates(&self, input: &Address, accounts: &dyn Accounts) -> Result<Rates, Refusal> {
        let zero_for_one = self.zero_for_one(input)?;
        self.rates_of(accounts, zero_for_one)
    }

    /// **The share of a swap that gives `input` its fees take, in basis
    /// points**, rounded up: of the input the rate charged on it, and of
    /// what is left the rate charged on the output. It is the config's,
    /// the same whatever the amount but for the atoms a swap rounds.
    ///
    /// A refusal is the one a quote would give for the pool's state: a
    /// pool that does not swap, or not yet, fees that leave no swap.
    pub fn fee_bps(
        &self,
        input: &Address,
        accounts: &dyn Accounts,
        clock: &Clock,
    ) -> Result<u64, Refusal> {
        let zero_for_one = self.zero_for_one(input)?;
        self.swaps_at(clock)?;
        let rates = self.rates_of(accounts, zero_for_one)?;
        let (kept_in, kept_out) = rates.kept().ok_or(NO_SWAP_AT_THESE_FEES)?;
        let whole = u128::from(RATE_DENOMINATOR);
        let taken = whole * whole - kept_in * kept_out;
        // Of 10¹² at most: a u64.
        Ok((taken * 10_000).div_ceil(whole * whole) as u64)
    }

    /// **The reserves a swap is priced on now**, from the pool's two
    /// vaults as the caller holds them: each balance less the fees the
    /// pool owes out of it. Not the vaults' balances.
    pub fn tracked_reserves(&self, accounts: &dyn Accounts) -> Result<Reserves, Refusal> {
        // A pool opened from its frames: the reserves its last frame
        // states, and no vault read.
        if let Some(stated) = self.stated {
            return Ok(stated);
        }
        let vault_0 = self.vault(accounts, &self.state.token_0_vault, &self.token_0)?;
        let vault_1 = self.vault(accounts, &self.state.token_1_vault, &self.token_1)?;
        let owed = Refusal::Degenerate("a vault holds less than the fees the pool owes");
        Ok(Reserves {
            token_0: vault_0.checked_sub(self.owed_0).ok_or(owed.clone())?,
            token_1: vault_1.checked_sub(self.owed_1).ok_or(owed)?,
            vault_0,
            vault_1,
        })
    }

    /// The balance of a vault of the pool, which must be a token account
    /// of `side`'s program and mint, held by the pools' authority, that
    /// can move.
    fn vault(&self, accounts: &dyn Accounts, vault: &Address, side: &Side) -> Result<u64, Refusal> {
        let account = accounts.owned(vault, &side.token_program)?;
        let account = token_account::decode(&account.data, &side.token_program).ok_or(
            Refusal::Degenerate("a vault of the pool is not a token account"),
        )?;
        if account.mint != side.mint {
            return Err(Refusal::Degenerate(
                "a vault of the pool is of another mint",
            ));
        }
        if account.owner != AUTHORITY {
            return Err(Refusal::Degenerate(
                "a vault of the pool is not its authority's",
            ));
        }
        if account.frozen {
            return Err(Refusal::Inactive("a vault of the pool is frozen"));
        }
        Ok(account.amount)
    }

    /// What the mint of `side` withholds on a transfer now, where it is
    /// one a quote reads. A mint its issuer has paused does not trade,
    /// and one that calls a program on transfer, or does not transfer, is
    /// not priced.
    fn transfer_fee(
        accounts: &dyn Accounts,
        (side, read): (&Side, bool),
    ) -> Result<Option<TransferFeeConfig>, Refusal> {
        if !read {
            return Ok(None);
        }
        let mint = accounts.owned(&side.mint, &side.token_program)?;
        token_mint::movable_fee(&mint.data, MintOf::Pool)
    }

    /// Whether the pool's account can count the fees of `swap`: its
    /// counts of the protocol's and of the fund's fees stay amounts.
    ///
    /// The creator's count is not asked: its fee is a part of the input,
    /// which the vault's own limit holds, or of what the curve gives,
    /// which the vault holds beside what the pool already owes out of it.
    fn counts(&self, zero_for_one: bool, swap: &Swap) -> bool {
        let state = &self.state;
        let (protocol, fund) = if zero_for_one {
            (state.protocol_fees_token_0, state.fund_fees_token_0)
        } else {
            (state.protocol_fees_token_1, state.fund_fees_token_1)
        };
        protocol.checked_add(swap.protocol_fee).is_some()
            && fund.checked_add(swap.fund_fee).is_some()
    }

    /// **The swap of a query, priced whole**: what the pool's two vaults
    /// take and send, and each fee in the token it is taken in, with what
    /// reaches or leaves the trader, a mint's transfer fee taken: the
    /// quote's amount.
    fn priced(&self, q: &Query<'_>) -> Result<(Swap, u64), Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let zero_for_one = self.zero_for_one(&q.input)?;
        self.swaps_at(q.clock)?;
        let read = self.worked.read(q.accounts);
        let rates = self.rates_at(read, zero_for_one)?;
        let reserves = self.reserves_at(read)?;
        let (reserve_in, reserve_out, vault_in) = if zero_for_one {
            (reserves.token_0, reserves.token_1, reserves.vault_0)
        } else {
            (reserves.token_1, reserves.token_0, reserves.vault_1)
        };
        // The program divides each reserve by the other for the price it
        // writes down: with nothing on a side there is no swap. Nothing to
        // pay out of pays nothing, which is refused below; nothing to pay
        // into would price the whole of the other side.
        if reserve_in == 0 {
            return Err(Refusal::NoDepth);
        }
        let fee_in = self.fee_at(read, zero_for_one)?;
        let fee_out = self.fee_at(read, !zero_for_one)?;
        let epoch = q.clock.epoch;
        // What a mint withholds is taken on the way in, where the pool
        // prices what arrives, and on the way out, where the trader
        // receives what is left: each at the schedule of the clock's
        // epoch, as the program reads it.
        let arrives = |fee: &Option<TransferFeeConfig>, sent: u64| match fee {
            Some(fee) => fee.amount_after_fee(sent, epoch),
            None => Some(sent),
        };
        let sent_for = |fee: &Option<TransferFeeConfig>, arrives: u64| match fee {
            Some(fee) => fee.active(epoch).pre_fee_amount(arrives),
            None => Some(arrives),
        };
        let (swap, amount) = match q.mode {
            Mode::ExactIn => {
                let arrived = arrives(&fee_in, q.amount).ok_or(Refusal::NoDepth)?;
                let swap = price::exact_in(arrived, reserve_in, reserve_out, &rates)
                    .ok_or(Refusal::NoDepth)?;
                let received = arrives(&fee_out, swap.output).ok_or(Refusal::NoDepth)?;
                (swap, received)
            }
            Mode::ExactOut => {
                let sent = sent_for(&fee_out, q.amount).ok_or(Refusal::NoDepth)?;
                let swap = price::exact_out(sent, reserve_in, reserve_out, &rates)
                    .ok_or(Refusal::NoDepth)?;
                let paid = sent_for(&fee_in, swap.input).ok_or(Refusal::NoDepth)?;
                (swap, paid)
            }
        };
        // A swap that pays nothing is none: one of which nothing arrives
        // is among them.
        if amount == 0 {
            return Err(Refusal::NoDepth);
        }
        // The vault takes the whole input, the fees in it: past the most
        // a balance can be there is no swap. Nor where the pool's account
        // cannot count the fees.
        if vault_in.checked_add(swap.input).is_none() || !self.counts(zero_for_one, &swap) {
            return Err(Refusal::NoDepth);
        }
        Ok((swap, amount))
    }

    /// **The swap a quote prices, whole**: what the pool's two vaults take
    /// and send, the trade fee and the creator's each in the token it is
    /// taken in, and the protocol's and the fund's shares of the trade
    /// fee. What the contract's quote has one number and one mint for:
    /// [`Swap::input_fee`] is the quote's fee, and [`Swap::output_fee`]
    /// what the pool keeps of the output besides.
    ///
    /// The vaults' amounts are not the trader's where a mint withholds a
    /// part of a transfer: the quote's is.
    pub fn swap(&self, q: &Query<'_>) -> Result<Swap, Refusal> {
        self.priced(q).map(|(swap, _)| swap)
    }

    /// **What a swap on this pool is declared at**: the most a swap of
    /// two mints of the token program burns, and for each side under
    /// Token-2022 what its transfer adds, what a transfer fee adds where
    /// the mint carries one, what each extension of the mint adds, and
    /// what each extension adds that a wallet can give its own token
    /// account of the mint. It is the same whichever way the swap goes,
    /// in whichever mode and for whichever wallet: a leg reads none of
    /// the wallet's accounts, and the program derives nothing from the
    /// wallet.
    ///
    /// What moves the burn under the number, measured on the venue's
    /// program: the pool's two mints most; the amount, by some three
    /// hundred units between a million atoms and the most a wallet can
    /// hold; the extensions of the wallet's own account under Token-2022,
    /// by up to 124 each on average where all are given together, up to
    /// 140 for one alone, and up to 248 for the two any account can take;
    /// the wallet's address, by up to 62; and the clock, the observation
    /// account, the config's rates and the creator's side, by less.
    ///
    /// On every recorded pool and on states written over them (the
    /// bench's page has the numbers), no swap burnt more than its pool
    /// declares. On the recorded pools a swap burnt 0.6% to 11.2% under
    /// the number; on mints written with up to fifteen extensions more,
    /// up to 16.1% under, where an extension costs less than the 270
    /// counted for it.
    ///
    /// `None` on a pool opened from its creation with a mint under
    /// Token-2022 it did not read ([`CpmmPool::created`]): its leg reads
    /// the mint for it.
    pub const fn compute_units(&self) -> Option<u32> {
        self.compute_units
    }

    /// What a swap on the pool is declared at, its mints under Token-2022
    /// read now where they were not when it was opened: each as the caller
    /// holds it, or, one the pool's creation moved whole that the caller
    /// does not hold, at the costliest mint that moves whole
    /// ([`ceiling::WHOLE_MINT`]). One a quote reads at every call is named.
    fn compute_units_now(&self, accounts: &dyn Accounts) -> Result<u32, Refusal> {
        if let Some(units) = self.compute_units {
            return Ok(units);
        }
        let mut units = SWAP_COMPUTE_UNITS;
        for (side, watched) in [
            (&self.token_0, self.watched_0),
            (&self.token_1, self.watched_1),
        ] {
            if side.token_program == TOKEN_2022_PROGRAM {
                let stand_in = (!watched).then_some(&ceiling::WHOLE_MINT[..]);
                let mint = ceiling::held_or(accounts, &side.mint, &TOKEN_2022_PROGRAM, stand_in)?;
                units = units.saturating_add(Extended::of(&mint)?.compute_units);
            }
        }
        Ok(units)
    }
}

impl Pool for CpmmPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// Each vault's balance less the protocol's, the fund's and the
    /// creator's fees the pool account counts against it, the config's
    /// rates: on two mints of the classic token program, which withhold
    /// nothing on a transfer.
    fn jit(&self, input: &Address, accounts: &dyn Accounts, _clock: &Clock) -> Option<JitReads> {
        let zero_for_one = self.zero_for_one(input).ok()?;
        if self.token_0.token_program != TOKEN_PROGRAM
            || self.token_1.token_program != TOKEN_PROGRAM
        {
            return None;
        }
        let rates = self.rates_of(accounts, zero_for_one).ok()?;
        let fee_in = u32::try_from(rates.on_input()?).ok()?;
        let fee_out = u32::try_from(rates.on_output()).ok()?;
        let side = |vault: Address, owed: [u16; 3]| {
            let mut terms = vec![JitRead {
                account: vault,
                neg: false,
                off: TOKEN_AMOUNT_AT,
                signed: false,
            }];
            terms.extend(owed.map(|off| JitRead {
                account: self.key,
                neg: true,
                off,
                signed: false,
            }));
            terms
        };
        let zero = side(self.state.token_0_vault, PoolState::OWED_0_AT);
        let one = side(self.state.token_1_vault, PoolState::OWED_1_AT);
        let (input, output) = if zero_for_one {
            (zero, one)
        } else {
            (one, zero)
        };
        Some(JitReads {
            bins: None,
            fee_in_ppm: fee_in,
            fee_out_ppm: fee_out,
            input,
            output,
            cl: None,
            curve: None,
        })
    }

    fn key(&self) -> Address {
        self.key
    }

    /// Token 0 is the base and token 1 the quote: the order the program
    /// keeps them in, the lower address first, which says nothing of
    /// which of the two the pool is a market of.
    fn pair(&self) -> Pair {
        Pair {
            base: self.token_0,
            quote: self.token_1,
        }
    }

    /// The pool's config and its two vaults, then each mint that can come
    /// to stop or tax a transfer, the input's first. No vault on a pool
    /// opened from its frames, whose reserves the frames state.
    fn reads(&self, input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let mut keys = vec![self.state.amm_config];
        if self.stated.is_none() {
            keys.extend([self.state.token_0_vault, self.state.token_1_vault]);
        }
        let mints = if *input == self.token_1.mint {
            [
                (&self.token_1, self.watched_1),
                (&self.token_0, self.watched_0),
            ]
        } else {
            [
                (&self.token_0, self.watched_0),
                (&self.token_1, self.watched_1),
            ]
        };
        keys.extend(
            mints
                .into_iter()
                .filter(|(_, watched)| *watched)
                .map(|(side, _)| side.mint),
        );
        keys
    }

    fn touch(&self, _base_in: bool, _amount: u64) -> u64 {
        let worked = self.worked.value().map_or(0, |worked| {
            u64::from(worked.rates[0].is_ok())
                ^ u64::from(worked.rates[1].is_ok())
                ^ u64::from(worked.reserves.is_ok())
                ^ u64::from(worked.fees.is_some())
        });
        worked
            ^ self.owed_0
            ^ u64::from(self.takes_creator_fee)
            ^ u64::from(self.state.status)
            ^ u64::from(self.token_0.mint.as_array()[0])
            ^ u64::from(self.token_0.mint.as_array()[31])
            ^ u64::from(self.token_1.mint.as_array()[0])
            ^ u64::from(self.token_1.mint.as_array()[31])
    }

    /// The fee stated is what the program takes from the input: the trade
    /// fee, and the creator's where the pool takes it there
    /// ([`CpmmPool::swap`] for the creator's where it is taken from the
    /// output).
    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        self.priced(q).map(|(swap, amount)| Quoted {
            amount,
            fee_amount: swap.input_fee(),
            fee_mint: q.input,
            walk_steps: None,
        })
    }

    /// **What `q.amount` is worth at the pool's price before a swap moves
    /// it**: the rate of the two reserves and the config's fees
    /// ([`price::at_spot`]), and what each mint withholds on a transfer as
    /// it is charged at the amount, by the schedule in force at the
    /// clock's epoch.
    ///
    /// - [`Mode::ExactIn`]: of `q.amount` sent, what arrives is priced at
    ///   the rate, rounded up, and of what the pool sends for it, what is
    ///   left is the answer. An amount of which nothing arrives is worth
    ///   nothing.
    /// - [`Mode::ExactOut`]: the least the pool can send for `q.amount`
    ///   to be left costs its worth at the rate, rounded down, and the
    ///   answer is the least sent in that leaves the pool that.
    ///
    /// An answer past a u64 at any step is [`u64::MAX`]. It reads what a
    /// quote reads and is refused as a quote is for the pool's state;
    /// never for the amount but zero, and never for the mode. A pool with
    /// nothing on a side has no depth, nor one across a mint of which no
    /// transfer leaves anything.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let zero_for_one = self.zero_for_one(&q.input)?;
        self.swaps_at(q.clock)?;
        let read = self.worked.read(q.accounts);
        let rates = self.rates_at(read, zero_for_one)?;
        let reserves = self.reserves_at(read)?;
        let (reserve_in, reserve_out) = if zero_for_one {
            (reserves.token_0, reserves.token_1)
        } else {
            (reserves.token_1, reserves.token_0)
        };
        let fee_in = self.fee_at(read, zero_for_one)?;
        let fee_out = self.fee_at(read, !zero_for_one)?;
        let epoch = q.clock.epoch;
        // What is left of an amount sent, and the least sent that leaves
        // an amount; the second is none where it is past a u64.
        let left = |fee: &Option<TransferFeeConfig>, sent: u64| match fee {
            Some(fee) => fee.amount_after_fee(sent, epoch),
            None => Some(sent),
        };
        let sent_for = |fee: &Option<TransferFeeConfig>, left: u64| match fee {
            Some(fee) => fee.active(epoch).pre_fee_amount(left),
            None => Some(left),
        };
        // A mint that leaves nothing of the largest transfer there is
        // leaves nothing of any: nothing trades across it.
        let trades = |fee: &Option<TransferFeeConfig>| left(fee, u64::MAX) != Some(0);
        if !trades(&fee_in) || !trades(&fee_out) {
            return Err(Refusal::NoDepth);
        }
        let at_rate = |amount: u64, exact_in: bool| {
            price::at_spot(amount, reserve_in, reserve_out, &rates, exact_in)
                .ok_or(Refusal::NoDepth)
        };
        match q.mode {
            Mode::ExactIn => {
                let arrived = left(&fee_in, q.amount).ok_or(Refusal::NoDepth)?;
                let sent = at_rate(arrived, true)?;
                // Past a u64 the answer is the most one holds, whatever
                // the mint would withhold of it.
                if sent == u64::MAX {
                    return Ok(sent);
                }
                left(&fee_out, sent).ok_or(Refusal::NoDepth)
            }
            Mode::ExactOut => {
                // The least the pool sends for the amount to be left, and
                // what it costs at the rate: the rate is asked also where
                // that is past a u64, so that where nothing trades the
                // amount is not why.
                let sent = sent_for(&fee_out, q.amount);
                let takes = at_rate(sent.unwrap_or(q.amount), false)?;
                Ok(sent
                    .and_then(|_| sent_for(&fee_in, takes))
                    .unwrap_or(u64::MAX))
            }
        }
    }

    /// The pool as its account is now ([`CpmmPool`]).
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(CpmmPool::at(self.key, accounts).map(|pool| Arc::new(pool) as Arc<dyn Pool>))
    }

    /// The config's rates either way, the two vaults, and what each mint a
    /// quote reads withholds.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| Read {
            rates: [true, false].map(|zero_for_one| self.rates_of(accounts, zero_for_one)),
            reserves: self.tracked_reserves(accounts),
            fees: (self.watched_0 || self.watched_1).then(|| {
                Box::new([
                    Self::transfer_fee(accounts, (&self.token_0, self.watched_0)),
                    Self::transfer_fee(accounts, (&self.token_1, self.watched_1)),
                ])
            }),
        });
    }

    /// What its mints withhold, where a quote reads one.
    fn prepared_bytes(&self) -> u64 {
        let fees = self.worked.value().and_then(|read| read.fees.as_deref());
        fees.map_or(0, |fees| size_of_val(fees) as u64)
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let (gives, receives, vault_in, vault_out) =
            if req.input == self.token_0.mint && req.output == self.token_1.mint {
                (
                    &self.token_0,
                    &self.token_1,
                    self.state.token_0_vault,
                    self.state.token_1_vault,
                )
            } else if req.input == self.token_1.mint && req.output == self.token_0.mint {
                (
                    &self.token_1,
                    &self.token_0,
                    self.state.token_1_vault,
                    self.state.token_0_vault,
                )
            } else {
                return Err(Decline::Layout("the mints are not the pool's"));
            };
        // A swap with no quote has no leg: on a pool whose swaps are
        // disabled, or that is not open yet.
        self.swaps_at(clock)?;
        // The only addresses a leg derives: the wallets' two token
        // accounts.
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source =
            pda::ata(&req.trader, &gives.token_program, &gives.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &receives.token_program, &receives.mint).ok_or(no_address)?;
        // The limit is the request's own, zero included: the program
        // takes a minimum of zero.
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
        let side = |token_account: Address, vault: Address, side: &Side| trade::Side {
            token_account,
            vault,
            token_program: side.token_program,
            mint: side.mint,
        };
        let swap = trade::swap(
            &trade::Accounts {
                trader: req.trader,
                amm_config: self.state.amm_config,
                pool: self.key,
                input: side(source, vault_in, gives),
                output: side(destination, vault_out, receives),
                observation: self.state.observation_key,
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
            compute_units: self.compute_units_now(accounts)?,
        })
    }
}
