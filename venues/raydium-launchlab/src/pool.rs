//! **A curve, opened**: what its account said when it was written, the
//! two fee vaults its swaps pay into, and its mints. A quote prices on the
//! curve's reserves and on the fee rates its two configs hold at the time
//! of the call, and reads nothing else but a mint that can stop or tax a
//! transfer, each worked out once for a state that stands
//! ([`Pool::work_out`]); a leg derives the wallet's two token accounts and
//! nothing of the curve's.

use std::sync::Arc;

use dad_token::address::{RENT_SYSVAR, SYSTEM_PROGRAM, TOKEN_PROGRAM};
use dad_token::ceiling::{self, MintBytes};
use dad_token::fee::TransferFeeConfig;
use dad_token::mint::MintOf;
use dad_token::{compute, mint as token_mint, pda, rent};
use dad_venue::{
    Account, Accounts, Address, After, Clock, Decline, Held, Info, JitCurve, JitRead, JitReads,
    Leg, LegReq, Mode, Moved, Pair, Pool, Query, Quoted, Reading, Refusal, Side, TokenAccount,
    Walk, Worked,
};

use crate::accounts::{CurveType, GlobalConfig, MigrateType, PlatformConfig, PoolState, Status};
use crate::price::{Curve, Priced, Rates};
use crate::program::{self, seed, PROGRAM};
use crate::trade::{self, Amounts};
use crate::INFO;

/// **What a swap is declared at**: a model of what its instruction
/// burns, each number the most measured on the recorded curves and on
/// written states ([`LaunchLabPool::compute_units`]).
///
/// A swap of two mints of the token program, either way and either pin,
/// paying no fee into a vault, on a curve whose two fee vaults the
/// program finds at its first try.
const SWAP_COMPUTE_UNITS: u32 = 47_200;
/// What the program spends on each further try at the address of a fee
/// vault, which it derives again at every swap. The build of slot
/// 478 594 274 derives each vault at two addresses, the prefixed one a
/// swap names and the one of the bare seeds it took before 2026-12-07,
/// and spends this on each further try at either
/// ([`FeeVaults::tries`]); it also spends more on the swap itself.
const TRY_COMPUTE_UNITS: u32 = 1_500;
/// What each fee paid into a vault adds: the platform's and the
/// creator's, where their rate is not zero; more where the quote is
/// under Token-2022, and more again where it withholds a fee.
const FEE_TRANSFER_COMPUTE_UNITS: u32 = 1_900;
const TOKEN_2022_FEE_TRANSFER_COMPUTE_UNITS: u32 = 5_800;
const TAXED_FEE_TRANSFER_COMPUTE_UNITS: u32 = 600;
/// What a mint under Token-2022 adds: the program and the token program
/// read its extensions; and what one that withholds a fee adds.
const TOKEN_2022_COMPUTE_UNITS: u32 = 6_100;
const TOKEN_2022_EXTENSION_COMPUTE_UNITS: u32 = 150;
const TRANSFER_FEE_COMPUTE_UNITS: u32 = 1_400;
/// What a pinned output adds, and more where its mint withholds a fee:
/// the program works out what must leave the vault.
const PINNED_OUTPUT_COMPUTE_UNITS: u32 = 250;
const PINNED_TAXED_OUTPUT_COMPUTE_UNITS: u32 = 1_600;
/// What a buy with its input pinned adds where the input buys more than
/// the curve has left, and the program fills it in part: it prices the
/// rest again. More under a quote of Token-2022.
const IN_PART_COMPUTE_UNITS: u32 = 2_800;
const TOKEN_2022_IN_PART_COMPUTE_UNITS: u32 = 1_400;
/// What the creation of a fee vault adds, where the swap creates it; more
/// for a vault of a mint under Token-2022, and more again for one of a
/// mint that withholds, whose account is longer.
const VAULT_CREATION_COMPUTE_UNITS: u32 = 11_400;
const TOKEN_2022_VAULT_CREATION_COMPUTE_UNITS: u32 = 7_700;
const TAXED_VAULT_CREATION_COMPUTE_UNITS: u32 = 300;
/// What a creation adds more where the vault's address holds lamports
/// already: the program tops the account up, allocates it and assigns it,
/// where it would create it whole.
const FUNDED_VAULT_CREATION_COMPUTE_UNITS: u32 = 3_000;
/// What the transfer by which another payer pays ahead adds.
const RENT_TRANSFER_COMPUTE_UNITS: u32 = 150;
/// The wallets' token accounts a swap reads and moves tokens from and to:
/// the trader's of the input and the recipient's of the output. Each is
/// declared at the costliest state its owner can leave it in, on the one
/// transfer from it and the one to the other
/// ([`dad_token::compute::own_units`]), and what the program reads more
/// of it ([`dad_token::compute::OWN_READ_UNITS`]).
const WALLETS_READ: u32 = 2;

/// Why a curve that is not raising has no quote.
const COMPLETE: &str = "the curve is complete and waits for its migration";
const MIGRATED: &str = "the curve migrated";

/// A curve, opened.
///
/// # What a curve keeps across its states
///
/// The two token accounts its swaps pay the platform's fee and the
/// creator's into, and the tries the program takes at each address:
/// addresses of the platform's config, the creator and the quote mint,
/// none of which a swap changes. A curve opened again ([`Pool::reopen`])
/// keeps them where its account still names the same three, and derives
/// nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchLabPool {
    key: Address,
    state: PoolState,
    global: GlobalConfig,
    platform: PlatformConfig,
    base: Side,
    quote: Side,
    /// Whether a quote reads the mint of each side again: one that can
    /// come to stop or to tax a transfer.
    base_watched: bool,
    quote_watched: bool,
    /// What a swap declares for the two mints, as they were when the
    /// curve was opened. `None` on a curve opened from its creation with a
    /// mint under Token-2022: its leg reads the mint.
    units: Option<MintUnits>,
    vaults: FeeVaults,
    /// What its quotes read, where the caller's accounts stand.
    worked: Worked<Read>,
}

/// **What a swap declares for the curve's two mints.**
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MintUnits {
    /// What the two mints add to what a swap burns, and whether each
    /// withholds a fee.
    compute: u32,
    base_taxed: bool,
    quote_taxed: bool,
    /// The quote mint's extensions.
    quote_extensions: u32,
    /// What a transfer of each side from a wallet's account and to one
    /// burns more at the account's costliest
    /// ([`dad_token::compute::own_units`]).
    base_own: (u32, u32),
    quote_own: (u32, u32),
}

impl MintUnits {
    /// The units of the coin's mint and the quote's, each its bytes and
    /// its token program.
    fn of(base: (&[u8], &Address), quote: (&[u8], &Address)) -> Result<MintUnits, Refusal> {
        let (_, base_taxed) = extended(base.0, base.1)?;
        let (quote_extensions, quote_taxed) = extended(quote.0, quote.1)?;
        // From the account, its one transfer clearing the delegate too.
        let own = |(data, owner): (&[u8], &Address)| -> Result<(u32, u32), Refusal> {
            Ok((
                compute::own_units(data, owner, true)?
                    .saturating_add(compute::cleared_units(owner)),
                compute::own_units(data, owner, false)?,
            ))
        };
        Ok(MintUnits {
            compute: mint_compute_units(base.0, base.1)?
                .saturating_add(mint_compute_units(quote.0, quote.1)?),
            base_taxed,
            quote_taxed,
            quote_extensions,
            base_own: own(base)?,
            quote_own: own(quote)?,
        })
    }
}

/// **A mint of SPL Token, whichever**: what a swap declares for such a
/// mint is its program's, whatever else its bytes say, so a curve that
/// has not read it declares it on these.
const TOKEN_MINT: [u8; token_mint::MINT_LEN] = {
    let mut mint = [0; token_mint::MINT_LEN];
    // Its `is_initialized`.
    mint[45] = 1;
    mint
};

/// Where a curve's mints are known from.
pub(crate) enum Mints {
    /// Read when the curve is opened.
    Read,
    /// Not read: the token program of each, the coin's first, and whether
    /// the curve's creation shows the coin withholds no fee. A quote reads
    /// a mint under Token-2022 it does not show so; a leg reads each mint
    /// under Token-2022.
    Shown {
        programs: [Address; 2],
        base_untaxed: bool,
    },
}

/// What each side's mint withholds, the base's first, as each is refused.
type MintFees = [Result<Option<TransferFeeConfig>, Refusal>; 2];

/// **What a curve's quotes read**, each as it is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Read {
    rates: Result<Rates, Refusal>,
    /// Where a quote reads a mint.
    fees: Option<Box<MintFees>>,
}

/// The two token accounts a curve's swaps pay the platform's fee and the
/// creator's into, and the tries past the first the program takes at
/// their addresses and at those of the bare seeds, together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FeeVaults {
    platform: Address,
    creator: Address,
    tries: u32,
}

/// A mint's extensions and whether it withholds a fee: none and no under
/// the token program.
fn extended(mint: &[u8], owner: &Address) -> Result<(u32, bool), Refusal> {
    if *owner == TOKEN_PROGRAM {
        return Ok((0, false));
    }
    let extensions = token_mint::extensions(mint)?.count();
    let taxed = token_mint::transfer_fee_config(mint)?.is_some();
    Ok((u32::try_from(extensions).unwrap_or(u32::MAX), taxed))
}

/// What a mint adds to the compute of a swap: nothing under the token
/// program; under Token-2022, by its extensions and its fee.
fn mint_compute_units(mint: &[u8], owner: &Address) -> Result<u32, Refusal> {
    if *owner == TOKEN_PROGRAM {
        return Ok(0);
    }
    let (extensions, taxed) = extended(mint, owner)?;
    Ok(TOKEN_2022_COMPUTE_UNITS
        .saturating_add(TOKEN_2022_EXTENSION_COMPUTE_UNITS.saturating_mul(extensions))
        .saturating_add(if taxed { TRANSFER_FEE_COMPUTE_UNITS } else { 0 }))
}

/// **The length of a fee vault of `mint`**: the token account the
/// program creates for the mint, with the extensions the mint obliges
/// its accounts to carry and no other. It is not an associated account,
/// and has no `ImmutableOwner`: under Token-2022 it is the associated
/// account's length less that extension's four bytes, and an account of
/// no extension at all is as long as one of the token program. `None`
/// for a mint whose extensions the token crate does not know.
fn fee_vault_len(mint: &Account) -> Result<Option<usize>, Refusal> {
    let Some(len) = token_mint::token_account_len(&mint.data, &mint.owner)? else {
        return Ok(None);
    };
    if mint.owner == TOKEN_PROGRAM {
        return Ok(Some(len));
    }
    // The account-type byte and the empty `ImmutableOwner` are all there
    // is of an associated account of a mint that obliges nothing.
    const BARE: usize = dad_token::account::TOKEN_ACCOUNT_LEN + 1 + 4;
    Ok(Some(if len == BARE {
        dad_token::account::TOKEN_ACCOUNT_LEN
    } else {
        len - 4
    }))
}

/// A swap priced at the trader's boundary.
struct Answer {
    /// What leaves the trader.
    paid: u64,
    /// What the recipient receives.
    received: u64,
    /// The venue's fee, in the quote.
    fee: u64,
    /// The curve as the swap leaves it.
    after: PoolState,
}

/// What the leg's instructions take as rent, and how.
struct Rent {
    /// The lamports, at most.
    lamports: u64,
    /// The fee vaults the swap creates, at most, and of those the ones at
    /// an address that holds lamports already, or may.
    created: u32,
    funded: u32,
}

impl LaunchLabPool {
    /// **The curve at `key`, from what `accounts` hold of it**: its
    /// account, its two configs and its two mints. What
    /// [`dad_venue::Venue::open`] opens, as its own type, for a caller
    /// that asks it what the contract does not.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<LaunchLabPool, Refusal> {
        let state = Self::state_at(&key, accounts)?;
        Self::opened(key, state, accounts)
    }

    /// The curve of `state`, with its configs and its mints as `accounts`
    /// hold them.
    pub(crate) fn opened(
        key: Address,
        state: PoolState,
        accounts: &dyn Accounts,
    ) -> Result<LaunchLabPool, Refusal> {
        let vaults = Self::fee_vaults(&state)?;
        Self::new(key, state, vaults, Mints::Read, accounts)
    }

    /// The curve of `state`, its mints shown, with its configs as
    /// `accounts` hold them.
    pub(crate) fn opened_shown(
        key: Address,
        state: PoolState,
        mints: Mints,
        accounts: &dyn Accounts,
    ) -> Result<LaunchLabPool, Refusal> {
        let vaults = Self::fee_vaults(&state)?;
        Self::new(key, state, vaults, mints, accounts)
    }

    /// The same curve at `state`, a state of its frames over its account:
    /// nothing is read or derived again.
    pub(crate) fn at_state(&self, state: PoolState) -> LaunchLabPool {
        LaunchLabPool {
            state,
            worked: Worked::NONE,
            ..self.clone()
        }
    }

    /// The token programs of its two mints, the coin's first.
    pub(crate) const fn pair_sides(&self) -> (Address, Address) {
        (self.base.token_program, self.quote.token_program)
    }

    fn state_at(key: &Address, accounts: &dyn Accounts) -> Result<PoolState, Refusal> {
        let account = accounts.owned(key, &PROGRAM)?;
        PoolState::decode(&account.data).ok_or(Refusal::Degenerate("the account is not a curve"))
    }

    /// The token accounts the platform's fee and the creator's are paid
    /// into, for the curve's quote mint, and the tries past the first at
    /// each.
    /// The token accounts the platform's fee and the creator's are paid
    /// into, for the curve's quote mint, and the tries past the first the
    /// program takes at their addresses and at those of the bare seeds.
    fn fee_vaults(state: &PoolState) -> Result<FeeVaults, Refusal> {
        let no_address = Refusal::Degenerate("a fee vault of the curve cannot be derived");
        let found = |seeds: &[&[u8]]| -> Result<(Address, u32), Refusal> {
            pda::find(seeds, &PROGRAM)
                .map(|(address, bump)| (address, u32::from(u8::MAX - bump)))
                .ok_or(no_address.clone())
        };
        let (platform, platform_tries) = found(&[
            seed::PLATFORM_FEE_VAULT,
            state.platform_config.as_ref(),
            state.quote_mint.as_ref(),
        ])?;
        let (creator, creator_tries) = found(&[
            seed::CREATOR_FEE_VAULT,
            state.creator.as_ref(),
            state.quote_mint.as_ref(),
        ])?;
        let (_, platform_bare_tries) =
            found(&[state.platform_config.as_ref(), state.quote_mint.as_ref()])?;
        let (_, creator_bare_tries) = found(&[state.creator.as_ref(), state.quote_mint.as_ref()])?;
        Ok(FeeVaults {
            platform,
            creator,
            tries: platform_tries + creator_tries + platform_bare_tries + creator_bare_tries,
        })
    }

    fn new(
        key: Address,
        state: PoolState,
        vaults: FeeVaults,
        mints: Mints,
        accounts: &dyn Accounts,
    ) -> Result<LaunchLabPool, Refusal> {
        if Status::of(state.status).is_none() || MigrateType::of(state.migrate_type).is_none() {
            return Err(Refusal::Unsupported(
                "a curve of a status or a migration this module does not know",
            ));
        }
        if state.base_mint == state.quote_mint {
            return Err(Refusal::Degenerate("the curve's two mints are one"));
        }
        let (global, platform) = Self::configs(&state, accounts)?;
        let side = |mint: Address, token_program: Address| -> Result<Side, Refusal> {
            if !dad_token::address::is_token_program(&token_program) {
                return Err(Refusal::Degenerate("the mint is not a token program's"));
            }
            Ok(Side {
                mint,
                token_program,
                // Both sides are token accounts: SOL is traded wrapped.
                native: false,
            })
        };
        let (base, quote, units, base_watched, quote_watched) = match mints {
            Mints::Read => {
                let base_mint = accounts.account(&state.base_mint)?;
                let quote_mint = accounts.account(&state.quote_mint)?;
                let units = MintUnits::of(
                    (&base_mint.data, &base_mint.owner),
                    (&quote_mint.data, &quote_mint.owner),
                )?;
                (
                    side(state.base_mint, base_mint.owner)?,
                    side(state.quote_mint, quote_mint.owner)?,
                    Some(units),
                    token_mint::watched(&base_mint)?,
                    token_mint::watched(&quote_mint)?,
                )
            }
            Mints::Shown {
                programs,
                base_untaxed,
            } => {
                let (base, quote) = (
                    side(state.base_mint, programs[0])?,
                    side(state.quote_mint, programs[1])?,
                );
                let by_token = programs.map(|p| p == TOKEN_PROGRAM);
                let units = match by_token {
                    [true, true] => Some(MintUnits::of(
                        (&TOKEN_MINT, &TOKEN_PROGRAM),
                        (&TOKEN_MINT, &TOKEN_PROGRAM),
                    )?),
                    _ => None,
                };
                (
                    base,
                    quote,
                    units,
                    !by_token[0] && !base_untaxed,
                    !by_token[1],
                )
            }
        };
        Ok(LaunchLabPool {
            key,
            base,
            quote,
            base_watched,
            quote_watched,
            units,
            state,
            global,
            platform,
            vaults,
            worked: Worked::NONE,
        })
    }

    /// **The curve's two configs as `accounts` hold them now**: the global
    /// one, of a constant product and of the curve's quote, and its
    /// platform's.
    fn configs(
        state: &PoolState,
        accounts: &dyn Accounts,
    ) -> Result<(GlobalConfig, PlatformConfig), Refusal> {
        let global = GlobalConfig::decode(&accounts.owned(&state.global_config, &PROGRAM)?.data)
            .ok_or(Refusal::Degenerate("the curve's global config is not one"))?;
        match CurveType::of(global.curve_type) {
            Some(CurveType::ConstantProduct) => {}
            Some(CurveType::FixedPrice | CurveType::Linear) => {
                return Err(Refusal::Unsupported(
                    "a curve of a fixed price or of a line, which this module does not price",
                ))
            }
            None => {
                return Err(Refusal::Unsupported(
                    "a kind of curve this module does not know",
                ))
            }
        }
        if global.quote_mint != state.quote_mint {
            return Err(Refusal::Degenerate(
                "the curve's global config is of another quote",
            ));
        }
        let platform =
            PlatformConfig::decode(&accounts.owned(&state.platform_config, &PROGRAM)?.data).ok_or(
                Refusal::Degenerate("the curve's platform config is not one"),
            )?;
        Ok((global, platform))
    }

    /// The curve's account, as it was opened.
    pub const fn state(&self) -> &PoolState {
        &self.state
    }

    /// The curve's reserves, as it was opened.
    pub const fn curve(&self) -> Curve {
        Curve::of(&self.state)
    }

    /// The curve's global config and its platform's, as they were when it
    /// was opened.
    pub const fn global(&self) -> &GlobalConfig {
        &self.global
    }

    pub const fn platform(&self) -> &PlatformConfig {
        &self.platform
    }

    /// The token accounts the platform's fee and the creator's are paid
    /// into.
    pub const fn platform_fee_vault(&self) -> Address {
        self.vaults.platform
    }

    pub const fn creator_fee_vault(&self) -> Address {
        self.vaults.creator
    }

    /// **The fee rates a swap is charged now**, from the configs as
    /// `accounts` hold them: the platform's admin and the program's can
    /// change them between two writes of the curve.
    pub fn rates(&self, accounts: &dyn Accounts) -> Result<Rates, Refusal> {
        let (global, platform) = Self::configs(&self.state, accounts)?;
        let rates = Rates {
            protocol: global.trade_fee_rate,
            platform: platform.fee_rate,
            creator: platform.creator_fee_rate,
        };
        rates.total().ok_or(Refusal::Degenerate(
            "the curve's fees are the whole of a swap or more",
        ))?;
        Ok(rates)
    }

    /// **The pool a complete curve migrates into**, and the program it is
    /// of, whether the curve is complete or not, under the config its
    /// platform's config names as it was when the curve was opened
    /// ([`program::migration::successor`]). `None` for a curve whose pool
    /// is of an order-book market the migration names: the curve does not
    /// give it.
    pub fn successor(&self) -> Option<(Address, Address)> {
        program::migration::successor(
            MigrateType::of(self.state.migrate_type)?,
            &self.platform.cpswap_config,
            &self.state.base_mint,
            &self.state.quote_mint,
        )
    }

    /// `true` for a buy: the quote goes in.
    fn buys(&self, input: &Address) -> Result<bool, Refusal> {
        if *input == self.quote.mint {
            Ok(true)
        } else if *input == self.base.mint {
            Ok(false)
        } else {
            Err(Refusal::NotThePool)
        }
    }

    /// The curve's own word on whether it trades.
    fn trades(&self) -> Result<(), Refusal> {
        match Status::of(self.state.status) {
            Some(Status::Fund) => Ok(()),
            Some(Status::Migrate) => Err(Refusal::Inactive(COMPLETE)),
            Some(Status::Trade) => Err(Refusal::Inactive(MIGRATED)),
            None => Err(Refusal::Unsupported(
                "a curve of a status this module does not know",
            )),
        }
    }

    /// [`LaunchLabPool::rates`], as they were worked out or as they read.
    fn rates_at(&self, read: Reading<'_, Read>) -> Result<Rates, Refusal> {
        match read.worked {
            Some(worked) => worked.rates.clone(),
            None => self.rates(read.accounts),
        }
    }

    /// What the mint of the base (`base`) or of the quote withholds on a
    /// transfer, as it was worked out or as it reads
    /// ([`LaunchLabPool::transfer_fee`]).
    fn fee_of(
        &self,
        read: Reading<'_, Read>,
        base: bool,
    ) -> Result<Option<TransferFeeConfig>, Refusal> {
        match read.worked {
            Some(worked) => match &worked.fees {
                Some(fees) => fees[usize::from(!base)].clone(),
                None => Ok(None),
            },
            None if base => Self::transfer_fee(read.accounts, &self.base, self.base_watched),
            None => Self::transfer_fee(read.accounts, &self.quote, self.quote_watched),
        }
    }

    /// What the mint of `side` withholds on a transfer now, where it is
    /// one a quote reads. A mint its issuer has paused does not trade, and
    /// one that calls a program on transfer, or does not transfer, is not
    /// priced.
    fn transfer_fee(
        accounts: &dyn Accounts,
        side: &Side,
        read: bool,
    ) -> Result<Option<TransferFeeConfig>, Refusal> {
        if !read {
            return Ok(None);
        }
        let mint = accounts.owned(&side.mint, &side.token_program)?;
        token_mint::movable_fee(&mint.data, MintOf::Curve)
    }

    /// The swap of `q`, at the trader's boundary.
    fn priced(&self, q: &Query<'_>) -> Result<Answer, Refusal> {
        let answer = self.priced_up_to(q)?;
        if q.mode == Mode::ExactIn && answer.paid != q.amount {
            return Err(Refusal::NoDepth);
        }
        Ok(answer)
    }

    fn priced_up_to(&self, q: &Query<'_>) -> Result<Answer, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let buy = self.buys(&q.input)?;
        self.trades()?;
        let read = self.worked.read(q.accounts);
        let rates = self.rates_at(read)?;
        let fee_in = self.fee_of(read, !buy)?;
        let fee_out = self.fee_of(read, buy)?;
        let epoch = Some(q.clock.epoch);
        // What a mint withholds is taken on the way in, where the curve
        // prices what arrives, and on the way out, where the trader
        // receives what is left.
        let arrives = |fee: &Option<TransferFeeConfig>, amount: u64| match fee {
            Some(fee) => fee.after_fee_at(amount, epoch),
            None => Some(amount),
        };
        let sent_for = |fee: &Option<TransferFeeConfig>, amount: u64| match fee {
            Some(fee) => fee.pre_fee_amount_at(amount, epoch),
            None => Some(amount),
        };
        let curve = self.curve();
        let (priced, paid, received): (Priced, u64, u64) = match q.mode {
            Mode::ExactIn => {
                let arrived = arrives(&fee_in, q.amount)
                    .filter(|arrived| *arrived != 0)
                    .ok_or(Refusal::NoDepth)?;
                let priced = if buy {
                    curve.buy_with_budget(&rates, arrived)
                } else {
                    curve.sell_exact_in(&rates, arrived)
                }
                .ok_or(Refusal::NoDepth)?;
                let received = arrives(&fee_out, priced.sent).ok_or(Refusal::NoDepth)?;
                let paid = if priced.taken == arrived {
                    q.amount
                } else {
                    sent_for(&fee_in, priced.taken).ok_or(Refusal::NoDepth)?
                };
                (priced, paid, received)
            }
            Mode::ExactOut => {
                let sent = sent_for(&fee_out, q.amount).ok_or(Refusal::NoDepth)?;
                let priced = if buy {
                    curve.buy_exact_out(&rates, sent)
                } else {
                    curve.sell_exact_out(&rates, sent)
                }
                .ok_or(Refusal::NoDepth)?;
                let paid = sent_for(&fee_in, priced.taken).ok_or(Refusal::NoDepth)?;
                (priced, paid, q.amount)
            }
        };
        if paid == 0 || received == 0 {
            return Err(Refusal::NoDepth);
        }
        let after = curve.after(buy, &priced).ok_or(Refusal::NoDepth)?;
        let shares = rates.split(priced.fee).ok_or(Refusal::NoDepth)?;
        let completes = buy && after.is_complete();
        Ok(Answer {
            paid,
            received,
            fee: priced.fee,
            after: PoolState {
                real_base: after.real_base,
                real_quote: after.real_quote,
                quote_protocol_fee: self
                    .state
                    .quote_protocol_fee
                    .checked_add(shares.protocol)
                    .ok_or(Refusal::NoDepth)?,
                status: if completes { 1 } else { self.state.status },
                ..self.state
            },
        })
    }

    /// **What a swap on this curve is declared at**, by what moves its
    /// burn: the tries at the fee vaults' addresses, each mint's token
    /// program, extensions and fee, the fees paid into vaults, what is
    /// pinned, the fill in part a buy whose input is pinned can come to,
    /// the fee vaults the swap creates, and the wallets' two accounts at
    /// their costliest. The fees paid into vaults are
    /// counted by their rates, not by the swap's shares: another amount
    /// written into the leg inside a route pays the shares its own size
    /// gives, and the same rule holds it.
    fn compute_units(
        &self,
        buy: bool,
        mode: Mode,
        rates: &Rates,
        rent: &Rent,
        mints: &MintUnits,
    ) -> u32 {
        let quote_2022 = self.quote.token_program != TOKEN_PROGRAM;
        let (from, to) = if buy {
            (mints.quote_own.0, mints.base_own.1)
        } else {
            (mints.base_own.0, mints.quote_own.1)
        };
        let mut units = SWAP_COMPUTE_UNITS
            .saturating_add(TRY_COMPUTE_UNITS.saturating_mul(self.vaults.tries))
            .saturating_add(mints.compute)
            .saturating_add(from)
            .saturating_add(to)
            .saturating_add(WALLETS_READ * compute::OWN_READ_UNITS);
        let fee_transfer = if quote_2022 {
            TOKEN_2022_FEE_TRANSFER_COMPUTE_UNITS
                + if mints.quote_taxed {
                    TAXED_FEE_TRANSFER_COMPUTE_UNITS
                } else {
                    0
                }
        } else {
            FEE_TRANSFER_COMPUTE_UNITS
        };
        let transfers = u32::from(rates.platform != 0) + u32::from(rates.creator != 0);
        units = units.saturating_add(fee_transfer * transfers);
        match (buy, mode) {
            (_, Mode::ExactOut) => {
                units += PINNED_OUTPUT_COMPUTE_UNITS;
                let output_taxed = if buy {
                    mints.base_taxed
                } else {
                    mints.quote_taxed
                };
                if output_taxed {
                    units += PINNED_TAXED_OUTPUT_COMPUTE_UNITS;
                }
            }
            (true, Mode::ExactIn) => {
                units += IN_PART_COMPUTE_UNITS;
                if quote_2022 {
                    units += TOKEN_2022_IN_PART_COMPUTE_UNITS;
                }
            }
            (false, Mode::ExactIn) => {}
        }
        let creation = VAULT_CREATION_COMPUTE_UNITS
            + if quote_2022 {
                TOKEN_2022_VAULT_CREATION_COMPUTE_UNITS
            } else {
                0
            }
            + if mints.quote_taxed {
                TAXED_VAULT_CREATION_COMPUTE_UNITS
            } else {
                0
            };
        units
            .saturating_add(creation.saturating_mul(rent.created))
            .saturating_add(FUNDED_VAULT_CREATION_COMPUTE_UNITS.saturating_mul(rent.funded))
    }

    /// What a swap declares for the two mints: as they were read when the
    /// curve was opened, or, on a curve that did not read them, each mint
    /// under Token-2022 as `accounts` hold it now; one the creation shows
    /// takes no fee that they do not hold, the coin, at the costliest mint
    /// that moves whole ([`ceiling::WHOLE_MINT`]). One a quote reads at
    /// every call is named.
    fn units_now(&self, accounts: &dyn Accounts) -> Result<MintUnits, Refusal> {
        if let Some(units) = self.units {
            return Ok(units);
        }
        let held = |side: &Side, watched: bool| -> Result<MintBytes, Refusal> {
            if side.token_program == TOKEN_PROGRAM {
                return Ok(MintBytes::StandIn(&TOKEN_MINT));
            }
            let stand_in = (!watched).then_some(&ceiling::WHOLE_MINT[..]);
            ceiling::held_or(accounts, &side.mint, &side.token_program, stand_in)
        };
        let (base, quote) = (
            held(&self.base, self.base_watched)?,
            held(&self.quote, self.quote_watched)?,
        );
        MintUnits::of(
            (&base, &self.base.token_program),
            (&quote, &self.quote.token_program),
        )
    }

    /// **What the leg's swap takes as rent**: a fee vault that is not on
    /// chain is created by the swap, with the lamports of the wallet that
    /// signs it, at the rent of a vault of the quote mint. So is one whose
    /// address holds an account of the System program with lamports and
    /// no data, which anyone can send there: the swap takes what those
    /// lamports lack of the rent. Exact where the caller holds both
    /// vaults and the `Rent` sysvar. Where it does not hold one of them,
    /// and the trader pays, the vault is budgeted as missing and the rate
    /// as its ceiling; where another wallet pays, that wallet sends the
    /// trader the rent before the swap, which must be a number and not a
    /// ceiling, and the leg names what it lacks. An address that holds
    /// anything else than a token account of the quote's program or such
    /// lamports is no vault the program creates or pays into: no leg.
    fn rent(&self, accounts: &dyn Accounts, sponsored: bool) -> Result<Rent, Decline> {
        // Each vault to create, with the lamports its address holds.
        let mut missing: [Option<u64>; 2] = [None, None];
        let mut funded = 0;
        for (vault, lacking) in [self.vaults.platform, self.vaults.creator]
            .into_iter()
            .zip(missing.iter_mut())
        {
            *lacking = match accounts.get(&vault) {
                Held::Present(account)
                    if account.owner == self.quote.token_program
                        && dad_token::account::decode(&account.data, &account.owner).is_some() =>
                {
                    None
                }
                Held::Present(account)
                    if account.owner == SYSTEM_PROGRAM && account.data.is_empty() =>
                {
                    funded += 1;
                    Some(account.lamports)
                }
                Held::Present(_) => {
                    return Err(Decline::Layout(
                        "a fee vault's address holds an account that is no vault of the quote",
                    ))
                }
                Held::Absent => Some(0),
                Held::NotHeld if sponsored => return Err(Decline::NotHeld(vault)),
                // Budgeted as missing, and as an address that holds
                // lamports: the costlier creation.
                Held::NotHeld => {
                    funded += 1;
                    Some(0)
                }
            };
        }
        let created = missing.iter().flatten().count() as u32;
        if created == 0 {
            return Ok(Rent {
                lamports: 0,
                created,
                funded,
            });
        }
        let rate = match accounts.get(&RENT_SYSVAR) {
            Held::Present(sysvar) => rent::rate(&sysvar.data)
                .map_err(|_| Decline::Config("the Rent sysvar gives no rate"))?,
            Held::NotHeld if !sponsored => rent::LAMPORTS_PER_BYTE_CEILING,
            Held::NotHeld => return Err(Decline::NotHeld(RENT_SYSVAR)),
            Held::Absent => return Err(Decline::Absent(RENT_SYSVAR)),
        };
        let mint = accounts.owned(&self.quote.mint, &self.quote.token_program)?;
        let len = fee_vault_len(&mint)?.ok_or(Decline::Config(
            "the quote mint has an extension whose accounts' length is not known",
        ))?;
        let exempt = rent::exempt(len, rate);
        Ok(Rent {
            lamports: missing
                .iter()
                .flatten()
                .map(|held| exempt.saturating_sub(*held))
                .fold(0u64, u64::saturating_add),
            created,
            funded,
        })
    }

    /// **An exact-in quote that may spend less than its input**. On a buy
    /// completing the curve, the program takes only what the remaining
    /// tokens cost. The first return value is the amount the trader
    /// actually pays (including any transfer fee); `q.amount` is the cap.
    /// For an exact-out request the cap has no meaning: use [`Pool::quote`].
    pub fn quote_with_budget(&self, q: &Query<'_>) -> Result<(u64, Quoted), Refusal> {
        if q.mode != Mode::ExactIn {
            return Err(Refusal::Unsupported(
                "a budget quote needs an exact-in query",
            ));
        }
        let answer = self.priced_up_to(q)?;
        Ok((
            answer.paid,
            Quoted {
                amount: answer.received,
                fee_amount: answer.fee,
                fee_mint: self.quote.mint,
                walk_steps: None,
            },
        ))
    }

    /// **The quote of `q`, and the curve as that swap leaves it**, as the
    /// program writes it: what [`Pool::quote_after`] answers, as its own
    /// type. The configs and the mints are as they were read when this
    /// curve was opened.
    pub fn after(&self, q: &Query<'_>) -> Result<(Quoted, LaunchLabPool), Refusal> {
        let answer = self.priced(q)?;
        Ok((
            Quoted {
                amount: match q.mode {
                    Mode::ExactIn => answer.received,
                    Mode::ExactOut => answer.paid,
                },
                fee_amount: answer.fee,
                fee_mint: self.quote.mint,
                walk_steps: None,
            },
            LaunchLabPool {
                state: answer.after,
                ..self.clone()
            },
        ))
    }
}

impl Pool for LaunchLabPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// The curve's status says it, and its account what it raised.
    fn moved(&self) -> Moved {
        match Status::of(self.state.status) {
            Some(Status::Migrate) => Moved::Waits,
            Some(Status::Trade) => Moved::Landed {
                raised: self.state.total_quote_fund_raising,
            },
            Some(Status::Fund) | None => Moved::Unsaid,
        }
    }

    /// [`LaunchLabPool::successor`]: the config is the platform's to name,
    /// so no list of configs gives every curve's.
    fn successor(&self) -> Option<(Address, Address)> {
        LaunchLabPool::successor(self)
    }

    /// Kernel 2 with one rate on the swap's quote side (the protocol's,
    /// the platform's and the creator's together): on the input of a buy,
    /// on the output of a sale. The product of `virtual_quote +
    /// real_quote` (offsets 45 and 61 of the pool's account) and
    /// `virtual_base − real_base` (37 and 53); a buy pays at most the
    /// coins the curve has left to sell (`total_base_sell − real_base`, 29
    /// and 53), a sale takes at most the coins it sold (`real_base`). For a
    /// curve that still trades, of two mints of the token program.
    fn jit(&self, input: &Address, accounts: &dyn Accounts, _clock: &Clock) -> Option<JitReads> {
        let buy = self.buys(input).ok()?;
        self.trades().ok()?;
        if self.base.token_program != TOKEN_PROGRAM || self.quote.token_program != TOKEN_PROGRAM {
            return None;
        }
        let rate = u32::try_from(self.rates(accounts).ok()?.total()?).ok()?;
        let at = |off: u16, neg: bool| JitRead {
            account: self.key,
            neg,
            off,
            signed: false,
        };
        let quote = vec![at(45, false), at(61, false)];
        let base = vec![at(37, false), at(53, true)];
        let curve = if buy {
            JitCurve {
                mode: dad_venue::CURVE_IN_PPM,
                rates: [0; 3],
                rate_ppm: rate,
                input: quote,
                in_cap: Vec::new(),
                output: base,
                out_cap: vec![at(29, false), at(53, true)],
            }
        } else {
            JitCurve {
                mode: dad_venue::CURVE_OUT_PPM,
                rates: [0; 3],
                rate_ppm: rate,
                input: base,
                in_cap: vec![at(53, false)],
                output: quote,
                out_cap: Vec::new(),
            }
        };
        Some(JitReads {
            bins: None,
            fee_in_ppm: 0,
            fee_out_ppm: 0,
            input: Vec::new(),
            output: Vec::new(),
            cl: None,
            curve: Some(curve),
        })
    }

    fn key(&self) -> Address {
        self.key
    }

    /// The coin is the base and the curve's quote mint the quote.
    fn pair(&self) -> Pair {
        Pair {
            base: self.base,
            quote: self.quote,
        }
    }

    /// The curve's two configs, whose fee rates can change between two
    /// writes of the curve, each mint that can come to stop or tax a
    /// transfer, the two fee vaults, which a swap creates where they are
    /// missing, and the `Rent` sysvar their rent is read at.
    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let mut keys = Vec::with_capacity(7);
        keys.extend([self.state.global_config, self.state.platform_config]);
        if self.base_watched {
            keys.push(self.base.mint);
        }
        if self.quote_watched {
            keys.push(self.quote.mint);
        }
        keys.extend([self.vaults.platform, self.vaults.creator, RENT_SYSVAR]);
        keys
    }

    /// The two fee vaults: every curve of a platform pays into the one and
    /// every curve of a creator into the other, and no quote reads either.
    /// A leg asks whether each is there, as it is then.
    fn shared(&self, key: &Address) -> bool {
        [self.vaults.platform, self.vaults.creator].contains(key)
    }

    /// The same two.
    fn paid(&self, key: &Address) -> bool {
        self.shared(key)
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        let answer = self.priced(q)?;
        Ok(Quoted {
            amount: match q.mode {
                Mode::ExactIn => answer.received,
                Mode::ExactOut => answer.paid,
            },
            fee_amount: answer.fee,
            fee_mint: self.quote.mint,
            walk_steps: None,
        })
    }

    /// **What an amount is worth at the curve's price before a swap moves
    /// it** ([`dad_venue::spot`]): the rate of [`Curve::at_spot`], the
    /// curve's reserves and the three rates the configs hold now, with
    /// what each mint withholds taken as it is charged at the amount: of
    /// what the trader sends, what arrives is priced, and of what the
    /// curve sends, what is left is the answer; for an amount of the
    /// output, the least the curve sends that leaves it, and the least the
    /// trader sends that leaves the curve its cost. Refused as a quote is
    /// for what the curve and its mints are; `no_depth` where nothing
    /// trades that way at any amount: a curve with nothing left to sell, a
    /// curve that sold nothing to buy back, a mint that leaves nothing of
    /// any transfer.
    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let buy = self.buys(&q.input)?;
        self.trades()?;
        let read = self.worked.read(q.accounts);
        let rates = self.rates_at(read)?;
        let fee_in = self.fee_of(read, !buy)?;
        let fee_out = self.fee_of(read, buy)?;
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
        let moves = |fee: &Option<TransferFeeConfig>| left(fee, u64::MAX) != Some(0);
        if !moves(&fee_in) || !moves(&fee_out) {
            return Err(Refusal::NoDepth);
        }
        let curve = self.curve();
        let at_rate = |amount: u64, exact_in: bool| {
            curve
                .at_spot(&rates, amount, buy, exact_in)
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
                // The least the curve sends for the amount to be left, and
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

    /// The quote, and the curve as the program leaves it
    /// ([`LaunchLabPool::after`]).
    fn quote_after(&self, q: &Query<'_>) -> Option<After> {
        Some(
            self.after(q)
                .map(|(quoted, after)| (quoted, Arc::new(after) as Arc<dyn Pool>)),
        )
    }

    /// The curve as its account is now, with the fee vaults it derived
    /// kept where the account names the same platform, creator and quote.
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        let opened = Self::state_at(&self.key, accounts).and_then(|state| {
            let vaults = if state.platform_config == self.state.platform_config
                && state.creator == self.state.creator
                && state.quote_mint == self.state.quote_mint
            {
                self.vaults
            } else {
                Self::fee_vaults(&state)?
            };
            Self::new(self.key, state, vaults, Mints::Read, accounts)
        });
        Some(opened.map(|pool| Arc::new(pool) as Arc<dyn Pool>))
    }

    /// The rates its two configs hold, and what each mint a quote reads
    /// withholds.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        self.worked = Worked::out(accounts, |accounts| Read {
            rates: self.rates(accounts),
            fees: (self.base_watched || self.quote_watched).then(|| {
                Box::new([
                    Self::transfer_fee(accounts, &self.base, self.base_watched),
                    Self::transfer_fee(accounts, &self.quote, self.quote_watched),
                ])
            }),
        });
    }

    /// What its mints withhold, where a quote reads one.
    fn prepared_bytes(&self) -> u64 {
        let fees = self.worked.value().and_then(|read| read.fees.as_deref());
        fees.map_or(0, |fees| size_of_val(fees) as u64)
    }

    /// A pinned buy of more than the curve has left is filled in part. The
    /// leg is declined where that is so when it is built; others can buy
    /// before it lands.
    fn requires_swap_program(&self, input: &Address, mode: Mode) -> bool {
        mode == Mode::ExactOut && *input == self.quote.mint
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, clock: &Clock) -> Result<Leg, Decline> {
        let buy = if req.input == self.quote.mint && req.output == self.base.mint {
            true
        } else if req.input == self.base.mint && req.output == self.quote.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the curve's"));
        };
        // A swap with no quote has no leg: on a curve that is complete,
        // or migrated.
        self.trades()?;
        // A pinned buy of more than the curve has left is one the program
        // fills in part: it pays what is left, less than the output the
        // trader pinned. Such a buy has no leg. What is left is the
        // curve's own account's; what must leave the vault for the output
        // to arrive, the coin's mint's where it can withhold, and nothing
        // else is read for it.
        if buy && req.mode == Mode::ExactOut {
            let past = Decline::Layout(
                "the curve has less left than the output pinned: the program fills such a buy \
                 in part",
            );
            let left = self.curve().left().ok_or(past.clone())?;
            let fee = Self::transfer_fee(accounts, &self.base, self.base_watched)?;
            let sent = match fee {
                Some(fee) => fee.pre_fee_amount_at(req.amount_out, Some(clock.epoch)),
                None => Some(req.amount_out),
            };
            if sent.is_none_or(|sent| sent > left) {
                return Err(past);
            }
            let query = Query {
                accounts,
                clock,
                input: req.input,
                amount: req.amount_out,
                mode: Mode::ExactOut,
                walk: req.walk,
            };
            if let Err(Refusal::NoDepth) = self.priced(&query) {
                return Err(Decline::Layout(
                    "the curve has less left than the output pinned: the program fills such a \
                     buy in part",
                ));
            }
        }
        let (gives, receives) = if buy {
            (&self.quote, &self.base)
        } else {
            (&self.base, &self.quote)
        };
        // The only addresses a leg derives: the wallets' two token
        // accounts.
        let no_address = Decline::Layout("an address of the swap cannot be derived");
        let source =
            pda::ata(&req.trader, &gives.token_program, &gives.mint).ok_or(no_address.clone())?;
        let destination =
            pda::ata(&req.recipient, &receives.token_program, &receives.mint).ok_or(no_address)?;
        let (base_token_account, quote_token_account) = if buy {
            (destination, source)
        } else {
            (source, destination)
        };
        // The limit is the request's own, zero included: the program takes
        // a minimum of zero.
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
        let swap = trade::swap(
            &trade::Accounts {
                trader: req.trader,
                global_config: self.state.global_config,
                platform_config: self.state.platform_config,
                pool: self.key,
                base_token_account,
                quote_token_account,
                base_vault: self.state.base_vault,
                quote_vault: self.state.quote_vault,
                base_mint: self.base.mint,
                quote_mint: self.quote.mint,
                base_token_program: self.base.token_program,
                quote_token_program: self.quote.token_program,
                platform_fee_vault: self.vaults.platform,
                creator_fee_vault: self.vaults.creator,
            },
            buy,
            amounts,
        );
        // The fees paid into vaults, by the rates the configs hold now, or
        // as they were when the curve was opened where the caller does not
        // hold them.
        let rates = self.rates(accounts).unwrap_or(Rates {
            protocol: self.global.trade_fee_rate,
            platform: self.platform.fee_rate,
            creator: self.platform.creator_fee_rate,
        });
        // What the swap takes as rent is the payer's. The program takes it
        // from the trader, who signs; where another wallet pays, it sends
        // the trader that much first, and the trader gives and receives the
        // swap's amounts and nothing else.
        let sponsored = req.payer != req.trader;
        let rent = self.rent(accounts, sponsored)?;
        let mints = self.units_now(accounts)?;
        let mut compute_units = self.compute_units(buy, req.mode, &rates, &rent, &mints);
        // Paid ahead, all of it, where another wallet pays: the payer's
        // lamports do not move in the swap.
        let mut before = Vec::new();
        let mut rent_ahead = 0;
        if sponsored && rent.lamports != 0 {
            before.push(trade::pay_ahead(&req.payer, &req.trader, rent.lamports));
            compute_units += RENT_TRANSFER_COMPUTE_UNITS;
            rent_ahead = rent.lamports;
        }
        let needs = |address: Address, owner: Address, side: &Side| TokenAccount {
            address,
            owner,
            mint: side.mint,
            token_program: side.token_program,
        };
        Ok(Leg {
            swap,
            // A pinned output goes verbatim: its first amount is the
            // output wanted.
            amount_in_at: match req.mode {
                Mode::ExactIn => Some(trade::FIRST_AMOUNT_AT),
                Mode::ExactOut => None,
            },
            amount_in_mask: None,
            source,
            destination,
            input_token_program: gives.token_program,
            output_token_program: receives.token_program,
            before,
            token_accounts: vec![
                needs(source, req.trader, gives),
                needs(destination, req.recipient, receives),
            ],
            payer_rent: rent.lamports,
            rent_ahead,
            compute_units,
        })
    }
}
