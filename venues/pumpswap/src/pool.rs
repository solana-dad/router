//! **A pool, opened**: what its account said when it was written, and
//! every address of the pool's side of a swap, derived once. A quote reads
//! accounts and derives nothing; a leg derives only what is the wallet's.
//!
//! A quote reads four accounts: the program's config, the pool's two
//! vaults and the fee program's config. It reads a fifth where the tier is
//! picked on the base mint's supply, or where one mint can come to stop or
//! tax a transfer, and six where both mints can. For a state that stands it
//! reads none: they are worked out once ([`Pool::work_out`]), where the
//! supply is read while that stands too.

use std::sync::Arc;

use dad_token::address::{RENT_SYSVAR, TOKEN_PROGRAM, WRAPPED_SOL_MINT};
use dad_token::fee::TransferFeeConfig;
use dad_token::mint::MintOf;
use dad_token::{account as token_account, ceiling, compute, mint as token_mint, pda, rent};
use dad_venue::{
    Accounts, Address, Clock, Decline, Held, Info, JitCurve, JitRead, JitReads, Kept, Leg, LegReq,
    Mode, Pair, Pool, Query, Quoted, Reading, Refusal, Side, TokenAccount, Walk, Worked,
};

use crate::accounts::{FeeClass, FeeConfig, Fees, GlobalConfig, PoolState};
use crate::price::{self, Priced, Reserves, Trade};
use crate::program::{self, FEE_CONFIG, FEE_PROGRAM, GLOBAL_CONFIG, PROGRAM};
use crate::trade::{self, Amounts, FirstFamily};
use crate::INFO;

/// The length of the account the program keeps of a trader's volume.
pub const ACCUMULATOR_LEN: usize = 137;

/// The supply the program computes the market cap of a mayhem pool on,
/// whatever its mint holds.
pub const MAYHEM_SUPPLY: u64 = 1_000_000_000_000_000;

/// **What each address the program derives for a swap burns beyond its
/// first try.** The program finds an address as the chain derives it,
/// from bump 255 down, and the runtime charges it 1,500 units for each
/// one tried: nothing more for the one address in two that is at bump
/// 255, 12,000 more for an address of nine tries. A swap derives several,
/// and a leg counts each from the bump of the derivation that gave the
/// module the address ([`beyond`]).
///
/// The second family derives three: the authority a migration of the
/// base mint signs with, the buyback wallet's token account of the quote,
/// and the account of the trader's volume. The first family derives
/// those and five more: the pool's second address, the coin creator's
/// vault authority and that authority's token account of the quote, the
/// protocol fee recipient's, and the volume account's own. The pool's
/// address and the trader's two token accounts are not derived: they
/// move nothing.
const COMPUTE_UNITS_A_TRY: u32 = 1_500;

/// **What a swap is declared at besides those tries and its
/// transfers**, by its family and its instruction: the program's own
/// units and those of the programs it calls that are not a token
/// program, with every derived address counted at its first try.
///
/// What the program burns moves with the numbers its arithmetic
/// handles, the two vaults, the base mint's supply and the amounts,
/// by some hundreds of units between the smallest and the largest; and
/// with the row of the fee table the pool's market cap picks, which is
/// looked for from the last row down, some fourteen units a row of
/// twenty-five. Each number is the most a swap of the kind burnt in a
/// search made to reach the largest of them, and a hundred units more.
/// On the build deployed at slot 458,921,517 the search drew every
/// recorded pool, written also as a pool of the other family and as a
/// mayhem coin or no more, its vaults, its supply and the size written
/// on a grid from a thousand atoms to the most a balance holds and then
/// drawn by their length in bits, some 168,000 swaps; and it climbed on
/// the pools quoted in a token under Token-2022 and in SOL, each
/// instruction from the closest swaps found so far, one or two of those
/// numbers changed at a time and a state kept where the swap came as
/// close or closer, on states a chain can hold (the base mint's supply
/// at least its vault and what a sale sells, the quote mint's supply
/// the most a balance holds, a vault and a spend in SOL under 2^59
/// lamports), some 158,000 swaps more. The build deployed at slot
/// 471,854,493 burns some 570 to 960 units more at those numbers, and
/// the numbers are its own: on the pool quoted in a token under
/// Token-2022, as recorded, written as the other family, as a mayhem
/// coin and as both, each instruction from the state the climb before
/// ended on, the grid and 400 states drawn, then a climb of 2,500 steps
/// from the closest and of 3,000 more; and on the pool quoted in SOL as
/// recorded and as a mayhem coin, the grid and a climb of 3,000: 82,030
/// swaps, the second climb finding none closer. It is the highest
/// measured, not the highest there is. The proofs of this repository run
/// a part of that search again each time, send the states the climb
/// ended on again, and hold every swap they run to its leg's number.
///
/// The most is a swap of a pool whose two mints are under Token-2022,
/// at numbers near the most a balance holds. A swap of the sizes people
/// trade, on a pool quoted in SOL, burns some five hundred to a
/// thousand units under its number.
///
/// The number is the swap's alone. A transaction carries the creation of
/// each token account the leg names, six for the first family and three
/// for the second, which burns compute also where the account is there:
/// that is the assembler's to count, creation by creation
/// (`dad_tx::budget::Creation`), and none of it is in these.
const SECOND_FAMILY_BUY_EXACT_IN_COMPUTE_UNITS: u32 = 50_567;
const SECOND_FAMILY_BUY_COMPUTE_UNITS: u32 = 48_404;
const SECOND_FAMILY_SELL_COMPUTE_UNITS: u32 = 47_428;
const FIRST_FAMILY_BUY_EXACT_IN_COMPUTE_UNITS: u32 = 80_419;
const FIRST_FAMILY_BUY_COMPUTE_UNITS: u32 = 78_961;
const FIRST_FAMILY_SELL_COMPUTE_UNITS: u32 = 73_979;

/// **The transfers of the quote a swap makes, at the most**, by its
/// family: what the trader pays or is paid, and what the program sends
/// on to the wallets it pays a fee to at once. A swap moves the base
/// once. Each transfer is declared at what its token program burns for
/// the mint moved ([`dad_token::compute::transfer_units`]) and what the
/// runtime charges the program for handing it the mint
/// ([`dad_token::compute::handed_units`]), which the pool reads off its
/// two mints when it is opened: under Token-2022 a transfer burns by
/// the extensions the mint carries, some thousands of units and more
/// for each one, against a hundred under SPL Token.
///
/// A transfer from or to a wallet's account, the trader's or the
/// recipient's, is declared besides at what such an account costs a
/// call of its token program at its costliest ([`compute::own_units`]):
/// under Token-2022 its owner can make room in it for every extension,
/// switch the guard against a program's call and a memo wanted on and
/// off again, in either order, approve itself its delegate and make
/// itself its close authority, and the most is [`compute::OWN_TO_UNITS`]
/// to it and [`compute::OWN_FROM_UNITS`] from it, and
/// [`compute::OWN_EXTENSION_UNITS`] more for each extension of the mint
/// that lets its accounts take a confidential state or confidential
/// fees; under SPL Token its delegate, from it. Once for the
/// account the swap takes from, what the last transfer from it burns
/// more where it spends an allowance of exactly what the swap takes and
/// clears the delegate ([`compute::cleared_units`]). And
/// [`compute::OWN_READ_UNITS`] for each of the two accounts, which the
/// program reads. The leg reads none of the wallets' accounts, so it
/// counts them on every such transfer: a buy moves the base to the
/// recipient and pays every transfer of the quote from the trader's
/// account, a sale moves the base from it and the quote once to the
/// recipient. Measured on the trader's accounts left in each order, as
/// its delegate for nothing, for all or for exactly what the swap takes,
/// with room or not, their owner their close authority or not, at the
/// states that set the program's own numbers: a call to the account
/// burns up to 269 units more and one from it up to 326, and the last
/// from it 334 where it clears the delegate, the declared numbers, the
/// close authority nothing; and the program 36 more at the most for
/// reading the two, under the 58 declared.
const SECOND_FAMILY_QUOTE_TRANSFERS: u32 = 2;
const FIRST_FAMILY_QUOTE_TRANSFERS: u32 = 4;

/// **What a swap of a mayhem coin burns less**: the program moves its
/// quote once less, and does less on the way. A leg of such a pool
/// declares one transfer of the quote less than its family's, and
/// these units less: by family and instruction, the most a swap of a
/// mayhem pool burnt in that search, the drawing and the climb, under
/// the most a swap of the same kind burnt elsewhere, that transfer
/// apart; and the least of those six, a sale of the second family on a
/// quote under Token-2022. On a mayhem pool quoted in SOL, as the
/// recorded ones are, a swap burns some three to six hundred units less
/// still.
const MAYHEM_LESS_COMPUTE_UNITS: u32 = 2_994;

/// **What the program's own look through the quote's mint burns**: at
/// every swap it looks for a transfer fee among the extensions of a
/// quote under Token-2022, 23 units for each one it goes past
/// ([`dad_token::compute::fee_look`]), and where bytes follow the last
/// it stops on them. Where the mint carries a fee the program computes
/// it on the amounts of the swap: with a fee neither schedule of which
/// takes anything, the first number at the most; with a schedule that
/// names a rate, the second, which is a buy's of a pinned spend, a
/// pinned buy and a sale burning some six hundred under it. The module
/// quotes a mint with a rate only while what it takes is nothing, a fee
/// not in force or capped at no atom, and the program computes it all
/// the same. It does not look through the base's mint.
const QUOTE_LOOK_COMPUTE_UNITS: u32 = 23;
const QUOTE_LOOK_PAST_THE_LAST_COMPUTE_UNITS: u32 = 3;
const QUOTE_FEE_COMPUTE_UNITS: u32 = 113;
const QUOTE_FEE_RATE_COMPUTE_UNITS: u32 = 1_265;

/// **What a swap burns more on a pool of an earlier layout**, whose
/// account the swap that finds it short extends to the current length;
/// and what it burns more again where the account's lamports do not
/// cover the rent of the longer one, and the swap moves the difference
/// from the trader. A leg declares each where the pool it was opened
/// from is short, and short of lamports at the rate the leg budgets
/// rent at. Each is the most measured, the same swap sent on a pool as
/// it was recorded and on that pool written whole, and a lamport short
/// of its rent: the extension burns 416 units from 211 bytes, 530 from
/// 245 and 544 from 261, on the recorded pools; and on pools written
/// short at the lengths no recorded pool has, 544 at 269 bytes, 597 at
/// 270 and 624 at 271 and 286, where the account ends in the pool's
/// two flags of its own or in the fees its vault keeps. The extension
/// is declared by the length of the pool it was opened from, the first
/// number up to 269 bytes and the second from 270; moving the rent
/// burns 1,977 or 1,978 at every length.
///
/// Where another wallet pays, the leg declares the same from the pool
/// as it was opened and the payer's transfer of what it lacks besides
/// ([`RENT_TRANSFER_COMPUTE_UNITS`]): the swap then finds the rent
/// there and moves none, and such a leg declares 1,978 units more than
/// it burns.
const EXTENSION_COMPUTE_UNITS: u32 = 544;
const EXTENSION_FROM_THE_FLAGS_COMPUTE_UNITS: u32 = 624;
const EXTENSION_FROM_THE_FLAGS_LEN: usize = 270;
const EXTENSION_RENT_COMPUTE_UNITS: u32 = 1_978;

/// **What the creation of the trader's volume account is declared at
/// besides the tries of its address**, which the program derives once
/// more for it: where nothing is at the address, and where lamports are
/// that somebody sent there, which the program then tops up, allocates
/// and assigns in three calls for one.
///
/// Measured on the program's own instruction, at the top level: 15,315
/// units where the trader pays for it and 15,497 where another wallet
/// does; with lamports at the address 18,869 and 19,051 where they are
/// short of the account's rent, and 16,891 and 17,073 where they cover
/// it. Each number is the highest of its kind. The second is also what a
/// leg declares where the caller does not hold the account: where the
/// trader pays, the swap then creates it itself if it is missing, which
/// burns less than either; where another wallet pays, the leg carries the
/// instruction all the same. On an account that is there the instruction
/// changes nothing and burns 12,551 at the most. Sent in the swap whose
/// leg the contract's check builds over the address holding lamports
/// alone, at each amount it probes (`check::funded`), the creation burns
/// 3 units under its number where another wallet pays and 182 where the
/// trader does (`conformance/tests/pumpswap.rs`).
const ACCUMULATOR_CREATION_COMPUTE_UNITS: u32 = 15_497;
const ACCUMULATOR_CREATION_FUNDED_COMPUTE_UNITS: u32 = 19_051;

/// **How many addresses a program tries beyond the first on its way to
/// one of `bump`**: none at bump 255, eight at 247.
const fn beyond(bump: u8) -> u8 {
    255 - bump
}

/// What the System program's transfer is declared at, where the payer
/// sends the pool what its account lacks of its rent: it burns 150.
const RENT_TRANSFER_COMPUTE_UNITS: u32 = 150;

/// A wallet a swap pays a fee to, and its token account of the pool's
/// quote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Recipient {
    wallet: Address,
    quote_account: Address,
    /// The tries of the token account's address beyond the first.
    beyond: u8,
}

impl Recipient {
    fn of(wallet: Address, quote: &Side) -> Option<Recipient> {
        let (quote_account, bump) = pda::ata_with_bump(&wallet, &quote.token_program, &quote.mint)?;
        Some(Recipient {
            wallet,
            quote_account,
            beyond: beyond(bump),
        })
    }

    /// **`wallet` as a recipient**: the one kept where it is that
    /// wallet's, another one, derived, where it is another's or none was
    /// kept.
    fn at(kept: Option<Recipient>, wallet: Address, quote: &Side) -> Result<Recipient, Refusal> {
        match kept {
            Some(kept) if kept.wallet == wallet => Ok(kept),
            _ => Recipient::of(wallet, quote).ok_or(NO_ADDRESS),
        }
    }

    /// **The recipient the program's config names now** ([`Recipient::at`]);
    /// `Ok(None)` where it names none.
    fn current(
        kept: Option<Recipient>,
        named: Option<Address>,
        quote: &Side,
    ) -> Result<Option<Recipient>, Refusal> {
        named
            .map(|wallet| Recipient::at(kept, wallet, quote))
            .transpose()
    }
}

const NO_ADDRESS: Refusal = Refusal::Degenerate("an address of the pool cannot be derived");
const SWITCHED_OFF: &str = "the program's swaps are switched off";

/// The pool's side of a swap of the first family: what those instructions
/// name on top of the second family's, wallets apart.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FirstFamilySide {
    /// Who is paid the protocol fee, as the config named it when the pool
    /// was opened.
    protocol_fee: Option<Recipient>,
    /// The coin creator's vault: who owns it, and its token account.
    creator_vault: Recipient,
    /// The tries of the vault authority's own address beyond the first.
    creator_vault_beyond: u8,
    /// The second address of the pool, which those instructions name on a
    /// pool with a coin creator.
    pool_v2: Address,
    pool_v2_beyond: u8,
}

/// A pool, opened.
///
/// # What a pool keeps across its states
///
/// A pool opened again from the one before ([`Pool::reopen`]) reads the
/// same accounts as one opened from nothing, and carries over each address
/// that was derived for it, where what it was derived from is still what
/// the accounts say:
///
/// - the authority Pump.fun's curve program signs a migration with, and
///   the pool's second address: from the base mint. A pool's mints are
///   seeds of its own address, so the program writes no state of it with
///   another; kept while the account names the same base mint;
/// - the coin creator's vault and its token account: from the coin
///   creator, which the program can change, and the quote; kept while the
///   account names the same coin creator;
/// - the token accounts of the buyback wallet and of the protocol fee
///   recipient: from the wallet `GlobalConfig` names and the quote; kept
///   while the config names the same wallet.
///
/// Each is compared, not assumed: an account that came to name another
/// mint, creator or wallet gets the address derived from it. Nothing else
/// of the state before is read: every number is the new account's.
#[derive(Debug, Clone)]
pub struct PumpSwapPool {
    key: Address,
    /// The mint the pool was found from, where it was
    /// ([`dad_venue::Candidate`]): opened again, it is held to it again.
    found_from: Option<Address>,
    /// The authority a migration of the base mint signs with: the creator
    /// of the pool that migration makes.
    authority: Address,
    /// The tries of its address beyond the first: the program derives it
    /// at every swap, to tell a pool a migration made.
    authority_beyond: u8,
    base: Side,
    quote: Side,
    /// The pool's two vaults.
    base_vault: Address,
    quote_vault: Address,
    /// Which part of the fee config the pool is charged from. `None` on a
    /// pool the module does not price.
    class: Option<FeeClass>,
    /// The zero key on a pool with no coin creator.
    coin_creator: Address,
    cashback: bool,
    mayhem: bool,
    /// What the price adds to the quote vault's balance.
    virtual_quote: i128,
    /// The pool's own creator rate, or what its last swap was charged.
    creator_rate: CreatorRate,
    /// The fees the quote vault holds until they are swept.
    held_fees: u64,
    /// The account as it was opened: its lamports and its length.
    layout: Layout,
    /// The reserves a pool opened from its frames was given: its quotes
    /// read no vault. `None` on a pool opened from its account.
    stated: Option<Reserves>,
    /// Whether a quote reads the mint of each side again: one that can
    /// come to stop or to tax a transfer.
    base_watched: bool,
    quote_watched: bool,
    /// What the two mints make a swap burn, from the two mints as they
    /// were when the pool was opened. `None` on a pool opened without
    /// them ([`PumpSwapPool::created`]): a leg reads them, or declares
    /// each it does not hold at its ceiling (`units_now`).
    units: Option<MintUnits>,
    /// The most the base mint's supply can be, where the caller states
    /// it ([`crate::frame::Created`]): a quote that does not hold the
    /// mint is charged the fee row of every market cap up to it, where
    /// that is one row.
    supply_ceiling: Option<u64>,
    /// The buyback wallet a swap on this pool names, as the config listed
    /// it when the pool was opened.
    buyback: Option<Recipient>,
    /// The rest of the pool's side of a swap of the first family, on a
    /// pool that trades with it.
    first_family: Option<FirstFamilySide>,
    /// What its quotes read, where the caller's accounts stand.
    worked: Worked<Read>,
}

/// **The pool's own creator rate**, as the caller has it.
///
/// A pool can charge a creator rate of its own in place of the fee
/// program's row, where the program's config lets one stand: its account
/// says it (`creator_fee_bps`), and its frames do not. A caller that opens
/// a pool from its frames says where it has the rate from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreatorRate {
    /// The pool's own rate as its account says it, in basis points: 0
    /// for none, and the row's creator rate is charged.
    Known(u64),
    /// What the pool's last swap was charged for its creator, the coin
    /// creator's rate and the cashback together, and the market cap its
    /// row was picked on ([`crate::frame::Fees::creator_rate`]). A rate
    /// that is not that row's creator rate is the pool's own; one that is
    /// the row's is taken as no rate of its own, which charges the same
    /// at that row and the row's rate at any other: a pool whose own rate
    /// is the row's at its last swap is quoted at the next row's past a
    /// tier.
    Charged { creator_bps: u64, market_cap: u64 },
}

/// The account's lamports and length, as the pool knows them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    /// As the account was when the pool was opened.
    Opened { lamports: u64, data_len: usize },
    /// Not known: a pool opened from its frames, whose leg reads them off
    /// the caller's copy of the account.
    Read,
}

/// Who created the pool, which decides the part of the fee config it is
/// charged from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Creator {
    /// As the pool's account names it.
    Named(Address),
    /// As the pool's address says it: the pool a coin's migration makes
    /// is at the address of index 0 its pool authority derives, and the
    /// only pools that authority creates are those.
    OfTheAddress,
}

/// What a pool is opened from: its account, or its frames.
pub(crate) struct Opening {
    pub(crate) key: Address,
    pub(crate) found_from: Option<Address>,
    pub(crate) base_mint: Address,
    pub(crate) quote_mint: Address,
    pub(crate) base_vault: Address,
    pub(crate) quote_vault: Address,
    pub(crate) creator: Creator,
    pub(crate) coin_creator: Address,
    pub(crate) cashback: bool,
    pub(crate) mayhem: bool,
    pub(crate) virtual_quote: i128,
    pub(crate) creator_rate: CreatorRate,
    pub(crate) held_fees: u64,
    pub(crate) layout: Layout,
    pub(crate) stated: Option<Reserves>,
    pub(crate) mints: Mints,
    pub(crate) supply_ceiling: Option<u64>,
}

/// Where a pool's two mints are known from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mints {
    /// From their accounts, as the caller holds them, read when the pool
    /// is opened.
    Read,
    /// Not read: their token programs as a transaction names them, and
    /// whether it moved each whole into the pool. A quote reads a mint
    /// under Token-2022 that was not, and a leg reads both.
    Shown {
        base_token_program: Address,
        quote_token_program: Address,
        base_whole: bool,
        quote_whole: bool,
    },
}

/// The trader's volume accumulator, as the caller knows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Accumulator {
    /// The program owns an account there.
    Exists,
    /// No account of the program is there: the address holds nothing, or
    /// only the lamports somebody sent it. The leg creates the account
    /// first, and the creation pays what the rent lacks.
    Create { funded: u64 },
    /// Not held. The leg creates it first all the same, at the payer's
    /// cost: the program's creation leaves an account that is there as it
    /// is, and takes nothing. A caller that builds for a wallet reads it
    /// ([`Pool::trader_reads`]).
    Unknown,
}

/// **The addresses a leg derives from the wallets of its request**, and
/// the only ones it derives: the trader's and the recipient's token
/// accounts, and the account the program keeps of the trader's volume.
struct Wallets {
    /// The trader's token account of the input.
    source: Address,
    /// The recipient's token account of the output.
    destination: Address,
    accumulator: Address,
    /// The tries of the accumulator's address beyond the first.
    accumulator_beyond: u8,
    /// The accumulator's token account of the quote, on a pool of a coin
    /// that pays cashback, and the tries of its address beyond the first.
    accumulator_quote: Option<Address>,
    accumulator_quote_beyond: u8,
}

/// What a quote reads of the program's config.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Switches {
    buys_off: bool,
    sales_off: bool,
    creator_fee_configurable: bool,
}

impl Switches {
    /// Whether the admin switched a side off.
    const fn off(self, buy: bool) -> bool {
        if buy {
            self.buys_off
        } else {
            self.sales_off
        }
    }
}

/// What a mint says of the transfers of a swap, each as it is refused.
#[derive(Debug, Clone)]
struct Moves {
    fee: Result<Option<TransferFeeConfig>, Refusal>,
    guards: Result<(), Refusal>,
}

impl Moves {
    /// A mint that no quote reads: it moves whole.
    const WHOLE: Moves = Moves {
        fee: Ok(None),
        guards: Ok(()),
    };

    /// The mint of `side` as `accounts` hold it.
    fn of(accounts: &dyn Accounts, side: &Side) -> Moves {
        let mint = match accounts.owned(&side.mint, &side.token_program) {
            Ok(mint) => mint,
            Err(refusal) => {
                return Moves {
                    fee: Err(refusal.clone()),
                    guards: Err(refusal),
                }
            }
        };
        Moves {
            fee: token_mint::transfer_fee_config(&mint.data).map_err(Refusal::from),
            guards: token_mint::refuse_unmovable(&mint.data, MintOf::Pool),
        }
    }

    /// Whether a swap at `epoch` can move the mint whole.
    fn moves(&self, epoch: u64) -> Result<(), Refusal> {
        let fee = self.fee.as_ref().map_err(Refusal::clone)?;
        if fee.is_some_and(|config| config.charges(Some(epoch))) {
            return Err(Refusal::Unsupported("a transfer fee on a mint of the pool"));
        }
        self.guards.clone()
    }
}

/// **What the two mints make a swap burn**: what a transfer of each
/// side burns, in its token program and for the mint handed to it, and
/// what the program's own look through the quote's mint burns; and what
/// a transfer of each side to a wallet's account and from one is
/// declared at more, for what an owner can give its own account of the
/// mint ([`dad_token::compute::own_units`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct MintUnits {
    base_transfer: u32,
    quote_transfer: u32,
    quote_look: u32,
    base_to_a_wallet: u32,
    base_from_a_wallet: u32,
    quote_to_a_wallet: u32,
    quote_from_a_wallet: u32,
}

impl MintUnits {
    /// The units of `base` and `quote`, from their mints' accounts.
    fn of(
        base: &Side,
        base_mint: &[u8],
        quote: &Side,
        quote_mint: &[u8],
    ) -> Result<MintUnits, Refusal> {
        Ok(MintUnits {
            base_transfer: transfer_of(base, base_mint)?,
            quote_transfer: transfer_of(quote, quote_mint)?,
            quote_look: look_through(quote, quote_mint)?,
            base_to_a_wallet: wallets_of(base, base_mint, false)?,
            base_from_a_wallet: wallets_of(base, base_mint, true)?,
            quote_to_a_wallet: wallets_of(quote, quote_mint, false)?,
            quote_from_a_wallet: wallets_of(quote, quote_mint, true)?,
        })
    }
}

/// **What a pool's quotes read**, each as it is refused.
#[derive(Debug, Clone)]
struct Read {
    switches: Result<Switches, Refusal>,
    reserves: Result<Reserves, Refusal>,
    fees: Result<Fees, Refusal>,
    /// Where a quote reads a mint: the base's, then the quote's.
    mints: Option<Box<[Moves; 2]>>,
}

/// What a transfer of `side` is declared at: what its token program
/// burns for the mint, and what the runtime charges the program for
/// handing the mint to it.
fn transfer_of(side: &Side, mint: &[u8]) -> Result<u32, Refusal> {
    let burnt = compute::transfer_units(&side.mint, mint, &side.token_program)?;
    Ok(burnt.saturating_add(compute::handed_units(mint.len())))
}

/// **What a transfer of `side` from a wallet's account (`from`) or to one
/// is declared at more**, for what an owner can give its own account of
/// the mint ([`compute::own_units`]).
fn wallets_of(side: &Side, mint: &[u8], from: bool) -> Result<u32, Refusal> {
    Ok(compute::own_units(mint, &side.token_program, from)?)
}

/// What the program's own look through the mint of the quote is
/// declared at ([`QUOTE_LOOK_COMPUTE_UNITS`]).
fn look_through(quote: &Side, mint: &[u8]) -> Result<u32, Refusal> {
    let look = compute::fee_look(mint, &quote.token_program)?;
    let mut units = QUOTE_LOOK_COMPUTE_UNITS.saturating_mul(look.entries);
    if look.past_the_last {
        units = units.saturating_add(QUOTE_LOOK_PAST_THE_LAST_COMPUTE_UNITS);
    }
    if !look.found {
        return Ok(units);
    }
    if let Some(fee) = token_mint::transfer_fee_config(mint)? {
        let names_a_rate =
            fee.older.transfer_fee_basis_points != 0 || fee.newer.transfer_fee_basis_points != 0;
        units = units.saturating_add(if names_a_rate {
            QUOTE_FEE_RATE_COMPUTE_UNITS
        } else {
            QUOTE_FEE_COMPUTE_UNITS
        });
    }
    Ok(units)
}

impl PumpSwapPool {
    /// **The pool at `key`, from what `accounts` hold of it**: its account,
    /// its two mints and the program's config. `found_from` is the mint of
    /// the candidate, where it had one: a pool found from a mint is that
    /// mint's.
    ///
    /// `kept` is the pool as it was opened before, where the caller has
    /// it. Each address derived for it is carried over where what it was
    /// derived from is unchanged, and derived now where it is not or where
    /// there is no pool before: everything of the pool's side that a swap
    /// names is derived once.
    ///
    /// A field the account's bytes do not reach is one the pool predates,
    /// and its absence has one meaning: a pool from before coin creators
    /// has none, one from before mayhem and cashback is neither, one from
    /// before the virtual reserve prices on its vault alone, one from
    /// before a rate of its own is charged the fee program's, and one from
    /// before fees were kept in the vault holds none.
    pub(crate) fn open(
        key: Address,
        found_from: Option<Address>,
        accounts: &dyn Accounts,
        kept: Option<&PumpSwapPool>,
    ) -> Result<PumpSwapPool, Refusal> {
        let account = accounts.owned(&key, &PROGRAM)?;
        let state = PoolState::decode(&account.data)
            .ok_or(Refusal::Degenerate("the account is not a pool"))?;
        if found_from.is_some_and(|mint| mint != state.base_mint) {
            return Err(Refusal::Degenerate("the pool is not this mint's"));
        }
        PumpSwapPool::opened(
            Opening {
                key,
                found_from,
                base_mint: state.base_mint,
                quote_mint: state.quote_mint,
                base_vault: state.pool_base_token_account,
                quote_vault: state.pool_quote_token_account,
                creator: Creator::Named(state.creator),
                coin_creator: state.coin_creator.unwrap_or_default(),
                cashback: state.is_cashback_coin.unwrap_or(false),
                mayhem: state.is_mayhem_mode.unwrap_or(false),
                virtual_quote: state.virtual_quote_reserves.unwrap_or(0),
                creator_rate: CreatorRate::Known(state.creator_fee_bps.unwrap_or(0)),
                held_fees: state
                    .protocol_fees
                    .unwrap_or(0)
                    .saturating_add(state.creator_fees.unwrap_or(0)),
                layout: Layout::Opened {
                    lamports: account.lamports,
                    data_len: account.data.len(),
                },
                stated: None,
                mints: Mints::Read,
                supply_ceiling: None,
            },
            accounts,
            kept,
        )
    }

    /// The pool `at` says, with the mints and the program's config as
    /// `accounts` hold them.
    pub(crate) fn opened(
        at: Opening,
        accounts: &dyn Accounts,
        kept: Option<&PumpSwapPool>,
    ) -> Result<PumpSwapPool, Refusal> {
        let Opening { key, .. } = at;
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
        let (base, quote, base_watched, quote_watched, units) = match at.mints {
            Mints::Read => {
                let base_mint = accounts.account(&at.base_mint)?;
                let quote_mint = accounts.account(&at.quote_mint)?;
                let base = side(at.base_mint, base_mint.owner)?;
                let quote = side(at.quote_mint, quote_mint.owner)?;
                let units = MintUnits::of(&base, &base_mint.data, &quote, &quote_mint.data)?;
                (
                    base,
                    quote,
                    token_mint::watched(&base_mint)?,
                    token_mint::watched(&quote_mint)?,
                    Some(units),
                )
            }
            // A mint of SPL Token can neither tax nor stop a transfer; one
            // of Token-2022 that the transaction moved whole is taken as
            // moving whole, and any other is read at every quote.
            Mints::Shown {
                base_token_program,
                quote_token_program,
                base_whole,
                quote_whole,
            } => (
                side(at.base_mint, base_token_program)?,
                side(at.quote_mint, quote_token_program)?,
                base_token_program != TOKEN_PROGRAM && !base_whole,
                quote_token_program != TOKEN_PROGRAM && !quote_whole,
                None,
            ),
        };
        let global = accounts.owned(&GLOBAL_CONFIG, &PROGRAM)?;
        let global = GlobalConfig::decode(&global.data).ok_or(Refusal::Degenerate(
            "the GlobalConfig account does not read",
        ))?;
        if at.base_mint == at.quote_mint {
            return Err(Refusal::Degenerate("the pool's two mints are one"));
        }
        // What was derived from the base mint, and what was derived for a
        // token account of the quote: each holds while its own is the same.
        let of_base = kept.filter(|kept| kept.base.mint == base.mint);
        let of_quote = kept.filter(|kept| kept.quote == quote);
        let (authority, authority_beyond) = match of_base {
            Some(kept) => (kept.authority, kept.authority_beyond),
            None => program::pool_authority_with_bump(&base.mint)
                .map(|(authority, bump)| (authority, beyond(bump)))
                .ok_or(NO_ADDRESS)?,
        };
        let canonical = match at.creator {
            Creator::Named(creator) => creator == authority,
            Creator::OfTheAddress => {
                program::pool(
                    program::CANONICAL_POOL_INDEX,
                    &authority,
                    &base.mint,
                    &quote.mint,
                )
                .ok_or(NO_ADDRESS)?
                    == key
            }
        };
        let Opening {
            coin_creator,
            cashback,
            mayhem,
            ..
        } = at;
        // The creator share of such a coin's fee is its traders' cashback.
        // Without a creator the program takes neither the second family
        // nor the first family's list for a coin that pays cashback: no
        // pool on chain was found in that state, and none is opened.
        if cashback && coin_creator == Address::default() {
            return Err(Refusal::Unsupported(
                "a coin that pays cashback with no coin creator",
            ));
        }
        // A pool of a coin that pays cashback trades with the first
        // family, which names more of the pool's side.
        let first_family = if cashback {
            let named = if mayhem {
                global.reserved_fee_recipient()
            } else {
                global.protocol_fee_recipient()
            };
            let before = |kept: Option<&PumpSwapPool>| kept.and_then(|kept| kept.first_family);
            // The vault's authority follows the coin creator, and its
            // token account the authority and the quote.
            let (vault_authority, creator_vault_beyond) =
                match before(kept.filter(|kept| kept.coin_creator == coin_creator)) {
                    Some(side) => (side.creator_vault.wallet, side.creator_vault_beyond),
                    None => program::creator_vault_authority_with_bump(&coin_creator)
                        .map(|(authority, bump)| (authority, beyond(bump)))
                        .ok_or(NO_ADDRESS)?,
                };
            let creator_vault = Recipient::at(
                before(of_quote).map(|side| side.creator_vault),
                vault_authority,
                &quote,
            )?;
            let (pool_v2, pool_v2_beyond) = match before(of_base) {
                Some(side) => (side.pool_v2, side.pool_v2_beyond),
                None => program::pool_v2_with_bump(&base.mint)
                    .map(|(address, bump)| (address, beyond(bump)))
                    .ok_or(NO_ADDRESS)?,
            };
            let protocol_fee = before(of_quote).and_then(|side| side.protocol_fee);
            Some(FirstFamilySide {
                protocol_fee: Recipient::current(protocol_fee, named, &quote)?,
                creator_vault,
                creator_vault_beyond,
                pool_v2,
                pool_v2_beyond,
            })
        } else {
            None
        };
        let buyback = Recipient::current(
            of_quote.and_then(|kept| kept.buyback),
            global.buyback_recipient(&key),
            &quote,
        )?;
        Ok(PumpSwapPool {
            key,
            found_from: at.found_from,
            authority,
            authority_beyond,
            base,
            quote,
            base_vault: at.base_vault,
            quote_vault: at.quote_vault,
            class: FeeClass::of(canonical, &at.quote_mint),
            coin_creator,
            cashback,
            mayhem,
            virtual_quote: at.virtual_quote,
            creator_rate: at.creator_rate,
            held_fees: at.held_fees,
            layout: at.layout,
            stated: at.stated,
            base_watched,
            quote_watched,
            units,
            supply_ceiling: at.supply_ceiling,
            buyback,
            first_family,
            worked: Worked::NONE,
        })
    }

    /// The same pool on `stated`, its frames' reserves, with what its
    /// last frames say of its virtual reserve and its creator rate.
    pub(crate) fn with_stated(
        &self,
        stated: Reserves,
        virtual_quote: i128,
        creator_rate: CreatorRate,
    ) -> PumpSwapPool {
        PumpSwapPool {
            stated: Some(stated),
            virtual_quote,
            creator_rate,
            worked: Worked::NONE,
            ..self.clone()
        }
    }

    /// The same pool with its account's lamports and length as the
    /// caller's copy has them: what a pool opened from its frames is not
    /// told.
    fn laid_out(&self, accounts: &dyn Accounts) -> Result<PumpSwapPool, Decline> {
        match self.layout {
            Layout::Opened { .. } => Ok(self.clone()),
            Layout::Read => match accounts.get(&self.key) {
                Held::Present(account) if account.owner == PROGRAM => Ok(PumpSwapPool {
                    layout: Layout::Opened {
                        lamports: account.lamports,
                        data_len: account.data.len(),
                    },
                    ..self.clone()
                }),
                Held::Present(_) => Err(Decline::Layout("the pool's account is another program's")),
                Held::NotHeld => Err(Decline::NotHeld(self.key)),
                Held::Absent => Err(Decline::Absent(self.key)),
            },
        }
    }

    /// The account's lamports and length, as the pool was opened.
    const fn lamports_and_len(&self) -> (u64, usize) {
        match self.layout {
            Layout::Opened { lamports, data_len } => (lamports, data_len),
            // Only a pool laid out is asked ([`PumpSwapPool::laid_out`]).
            Layout::Read => (u64::MAX, PoolState::LEN),
        }
    }

    /// **What a swap takes from the trader to bring the pool's account to
    /// its current length**, at `rate` lamports a byte. A pool of an
    /// earlier layout is extended by the swap that finds it short, and its
    /// lamports must then cover the rent of the longer account: what is
    /// missing, the trader pays, unless the account was sent it first.
    ///
    /// It is never more than the rent of the account at its whole length
    /// at `rate`, whatever the caller's copy says the account holds: a
    /// pool's account owes nothing but its rent.
    fn extension_at(&self, rate: u64) -> u64 {
        let (lamports, data_len) = self.lamports_and_len();
        if data_len >= PoolState::LEN {
            return 0;
        }
        rent::exempt(PoolState::LEN, rate).saturating_sub(lamports)
    }

    /// **The rate of the `Rent` sysvar a caller holds, from its bytes, or
    /// the decline of a leg that has none.** The reader gives no rate
    /// ([`rent::rate`]) to bytes that are not the sysvar's, to a
    /// threshold the runtime needs floating point for, and to a rate
    /// above the highest mainnet has charged
    /// ([`rent::LAMPORTS_PER_BYTE_CEILING`]): a copy that says more is
    /// not mainnet's sysvar, and lamports are sent at this rate
    /// ([`PumpSwapPool::extension_lacking`]). A leg's rent is budgeted at
    /// it too, so there is no leg without it, whoever pays.
    ///
    /// Every leg reads the rate here, and the decline says which of the
    /// three it was, in the reader's own words ([`rent::NoRate::reason`]):
    /// a copy to read again, a threshold to follow, or a wrong copy and a
    /// ceiling to raise.
    fn rate_held(sysvar: &[u8]) -> Result<u64, Decline> {
        rent::rate(sysvar).map_err(|why| Decline::Config(why.reason()))
    }

    /// **What the pool's account lacks of the rent of its whole length,
    /// to the lamport**: the number a wallet that is not the trader's
    /// sends the pool ahead of the swap ([`trade::pay_the_pools_rent`]).
    /// It is sent, not allowed for, so it is never a ceiling: a lamport
    /// too many would stay on the pool. A pool of an earlier layout needs
    /// the chain's own rate: `rate` is the one of the `Rent` sysvar the
    /// caller holds, or the decline that names the sysvar where the caller
    /// does not hold it. A pool at its whole length lacks nothing, and
    /// needs no rate.
    ///
    /// The number is counted on the caller's copies: the account's
    /// lamports and length as the pool was opened, at the rate of its
    /// `Rent` sysvar. A copy of the account behind the chain, and a copy
    /// of the sysvar above the chain's rate, have the payer send what the
    /// pool does not lack, which the program keeps on the pool: at most
    /// the rent of the account at its whole length
    /// ([`PumpSwapPool::extension_at`]) at the highest rate the sysvar is
    /// read at ([`rent::LAMPORTS_PER_BYTE_CEILING`]). A copy of the sysvar
    /// above that rate gives none, and there is no leg.
    fn extension_lacking(&self, rate: Result<u64, Decline>) -> Result<u64, Decline> {
        if self.lamports_and_len().1 >= PoolState::LEN {
            return Ok(0);
        }
        Ok(self.extension_at(rate?))
    }

    fn trade_of(&self, input: &Address, amount: u64, mode: Mode) -> Result<Trade, Refusal> {
        let buy = if *input == self.quote.mint {
            true
        } else if *input == self.base.mint {
            false
        } else {
            return Err(Refusal::NotThePool);
        };
        match (buy, mode) {
            (true, Mode::ExactIn) => Ok(Trade::BuyExactIn(amount)),
            (true, Mode::ExactOut) => Ok(Trade::BuyExactOut(amount)),
            (false, Mode::ExactIn) => Ok(Trade::Sell(amount)),
            (false, Mode::ExactOut) => Err(Refusal::Unsupported(
                "no instruction pins the output of a sale",
            )),
        }
    }

    /// The balance of a vault of the pool, which must be a token account
    /// of `side`'s mint that can move.
    fn vault(accounts: &dyn Accounts, vault: &Address, side: &Side) -> Result<u64, Refusal> {
        let account = token_account::read(accounts, vault)?;
        if account.mint != side.mint {
            return Err(Refusal::Degenerate(
                "a vault of the pool is of another mint",
            ));
        }
        if account.frozen {
            return Err(Refusal::Inactive("a vault of the pool is frozen"));
        }
        Ok(account.amount)
    }

    /// The pool's reserves, from its two vaults as the caller holds them.
    fn reserves(&self, accounts: &dyn Accounts) -> Result<Reserves, Refusal> {
        if let Some(stated) = self.stated {
            return Ok(stated);
        }
        let base = Self::vault(accounts, &self.base_vault, &self.base)?;
        let held = Self::vault(accounts, &self.quote_vault, &self.quote)?;
        let quote = i128::from(held)
            .checked_add(self.virtual_quote)
            .and_then(|quote| u64::try_from(quote).ok())
            .ok_or(Refusal::Degenerate(
                "the pool's effective quote reserve is not an amount",
            ))?;
        Ok(Reserves {
            base,
            quote,
            payable: held.saturating_sub(self.held_fees),
            vault: held,
        })
    }

    /// A mint of the pool must be one a swap can move whole. A Token-2022
    /// mint can withhold a fee on every transfer, be paused by its issuer,
    /// call a program, or not transfer at all: one that can is read at
    /// every quote, and one that cannot was looked at when the pool was
    /// opened. A fee is the one of `epoch`: a mint whose fee has ended, or
    /// has not started, withholds nothing, and the program pays the whole
    /// quote.
    fn mints_move(&self, read: Reading<'_, Read>, epoch: u64) -> Result<(), Refusal> {
        for (at, (side, watched)) in self.watched_sides().into_iter().enumerate() {
            if !watched {
                continue;
            }
            match read.worked.and_then(|worked| worked.mints.as_deref()) {
                Some(mints) => mints[at].moves(epoch)?,
                // One read of the mint, for all it can say.
                None => Moves::of(read.accounts, side).moves(epoch)?,
            }
        }
        Ok(())
    }

    /// The two sides, and whether a quote reads the mint of each.
    fn watched_sides(&self) -> [(&Side, bool); 2] {
        [
            (&self.base, self.base_watched),
            (&self.quote, self.quote_watched),
        ]
    }

    /// Whether a quote reads the base mint's supply: where a market cap
    /// picks the fee tier, and the pool is not a mayhem one.
    fn reads_supply(&self) -> bool {
        self.class.is_some_and(FeeClass::tiered) && !self.mayhem
    }

    /// The supply the pool's market cap is computed on: the base mint's as
    /// the caller holds it, or [`MAYHEM_SUPPLY`] on a mayhem pool.
    fn supply(&self, accounts: &dyn Accounts) -> Result<u64, Refusal> {
        if self.mayhem {
            return Ok(MAYHEM_SUPPLY);
        }
        let mint = accounts.owned(&self.base.mint, &self.base.token_program)?;
        Ok(token_mint::supply(&mint.data)?)
    }

    /// **What the two mints make a swap burn, read now**, on a pool
    /// opened without them ([`PumpSwapPool::created`]): each mint as the
    /// caller holds it, or, where it does not, at the costliest the
    /// transaction lets it be ([`ceiling`]). A mint of SPL Token is one
    /// number whatever its bytes; a mint of Token-2022 the creation moved
    /// whole is the costliest mint that moves whole, and the coin of a
    /// pool a coin's migration made the costliest coin the launchpad
    /// makes, its metadata in its mint and immutable. A mint a quote reads
    /// at every call, the caller does not hold, is named.
    fn units_now(&self, accounts: &dyn Accounts) -> Result<MintUnits, Refusal> {
        let migrated = !matches!(self.class, Some(FeeClass::Flat));
        let stand_in = |side: &Side, watched: bool, coin: bool| -> Option<&'static [u8]> {
            if side.token_program == TOKEN_PROGRAM {
                Some(&ceiling::TOKEN_MINT)
            } else if watched {
                None
            } else if coin {
                Some(&ceiling::METADATA_COIN)
            } else {
                Some(&ceiling::WHOLE_MINT)
            }
        };
        let base = ceiling::held_or(
            accounts,
            &self.base.mint,
            &self.base.token_program,
            stand_in(&self.base, self.base_watched, migrated),
        )?;
        let quote = ceiling::held_or(
            accounts,
            &self.quote.mint,
            &self.quote.token_program,
            stand_in(&self.quote, self.quote_watched, false),
        )?;
        MintUnits::of(&self.base, &base, &self.quote, &quote)
    }

    /// The program's config as the caller holds it now: every quote reads
    /// it, for the admin's switches and for whether a pool's own creator
    /// rate stands.
    fn switches(accounts: &dyn Accounts) -> Result<Switches, Refusal> {
        let global = accounts.owned(&GLOBAL_CONFIG, &PROGRAM)?;
        let global = GlobalConfig::decode(&global.data).ok_or(Refusal::Degenerate(
            "the GlobalConfig account does not read",
        ))?;
        Ok(Switches {
            buys_off: global.disabled(true),
            sales_off: global.disabled(false),
            creator_fee_configurable: global.creator_fee_configurable(),
        })
    }

    /// The same, as it was worked out or as it reads.
    fn switches_at(read: Reading<'_, Read>) -> Result<Switches, Refusal> {
        match read.worked {
            Some(worked) => worked.switches.clone(),
            None => Self::switches(read.accounts),
        }
    }

    /// The fees a swap on this pool is charged: the fee program's row for
    /// the pool's class and market cap, with the pool's own creator rate
    /// where the program's config lets it stand, and no creator share on a
    /// pool without a coin creator.
    fn fees(
        &self,
        accounts: &dyn Accounts,
        reserves: &Reserves,
        switches: Switches,
    ) -> Result<Fees, Refusal> {
        let class = self.class.ok_or(Refusal::Unsupported(
            "a migrated pool quoted in the Token-2022 wrapped SOL",
        ))?;
        let config = accounts.owned(&FEE_CONFIG, &FEE_PROGRAM)?;
        let config = FeeConfig::decode(&config.data)
            .ok_or(Refusal::Degenerate("the fee config does not read"))?;
        let no_row = Refusal::Degenerate("the fee config has no row for the pool");
        let row = if class.tiered() {
            match (self.supply(accounts), self.supply_ceiling) {
                (Ok(supply), _) => {
                    let market_cap = price::market_cap(reserves, supply).ok_or(Refusal::NoDepth)?;
                    config.row(class, market_cap).ok_or(no_row)?
                }
                // The mint not held, and its supply at most the ceiling:
                // the row of every market cap up to the ceiling's, where
                // that is one row, and the mint named where it is not.
                (Err(Refusal::NotHeld(mint)), Some(ceiling)) => {
                    let most = price::market_cap(reserves, ceiling).ok_or(Refusal::NoDepth)?;
                    config
                        .row_up_to(class, most)
                        .ok_or(Refusal::NotHeld(mint))?
                }
                (Err(refusal), _) => return Err(refusal),
            }
        } else {
            config.row(class, 0).ok_or(no_row)?
        };
        let own = match self.creator_rate {
            CreatorRate::Known(bps) => bps,
            // A rate charged that is not the row's at the market cap it
            // was charged at is the pool's own.
            CreatorRate::Charged {
                creator_bps,
                market_cap,
            } => {
                let then = if class.tiered() { market_cap } else { 0 };
                let row = config
                    .row(class, u128::from(then))
                    .ok_or(Refusal::Degenerate(
                        "the fee config has no row for the pool",
                    ))?;
                if creator_bps == row.creator {
                    0
                } else {
                    creator_bps
                }
            }
        };
        let creator = if self.coin_creator == Address::default() {
            0
        } else if own != 0 && switches.creator_fee_configurable {
            own
        } else {
            row.creator
        };
        Ok(Fees { creator, ..row })
    }

    /// What a quote reads before it prices: the reserves, and the fees
    /// charged on them. The pool must have both sides, and mints a swap
    /// can move whole.
    fn state(
        &self,
        read: Reading<'_, Read>,
        switches: Switches,
        epoch: u64,
    ) -> Result<(Reserves, Fees), Refusal> {
        let reserves = match read.worked {
            Some(worked) => worked.reserves.clone()?,
            None => self.reserves(read.accounts)?,
        };
        if reserves.base == 0 || reserves.quote == 0 {
            return Err(Refusal::NoDepth);
        }
        self.mints_move(read, epoch)?;
        let fees = match read.worked {
            Some(worked) => worked.fees.clone()?,
            None => self.fees(read.accounts, &reserves, switches)?,
        };
        Ok((reserves, fees))
    }

    /// A buy needs a quote vault that holds at least the fees the pool
    /// keeps in it: under them the program refuses every buy with its
    /// arithmetic's error (6023), and sales still run. No pool on chain is
    /// in that state, the fees being inside the vault.
    fn buyable(&self, reserves: &Reserves) -> Result<(), Refusal> {
        if reserves.vault < self.held_fees {
            return Err(Refusal::Degenerate(
                "the quote vault holds less than the fees the pool keeps in it",
            ));
        }
        Ok(())
    }

    fn priced(&self, q: &Query<'_>) -> Result<Priced, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        // What the descriptor says, before any account is read.
        let trade = self.trade_of(&q.input, q.amount, q.mode)?;
        // The program's admin switches buys and sales off for every pool
        // at once: a side that is off does not trade now.
        let read = self.worked.read(q.accounts);
        let switches = Self::switches_at(read)?;
        if switches.off(!matches!(trade, Trade::Sell(_))) {
            return Err(Refusal::Inactive(SWITCHED_OFF));
        }
        let (reserves, fees) = self.state(read, switches, q.clock.epoch)?;
        if !matches!(trade, Trade::Sell(_)) {
            self.buyable(&reserves)?;
        }
        price::price(&reserves, fees, trade)
    }

    /// **What `q.amount` is worth at the pool's price before a swap moves
    /// it** ([`Pool::at_spot`]): the reserves a swap is priced on and the
    /// fees the fee program picks for them as they are, as
    /// [`price::at_spot`] applies them.
    ///
    /// It reads what a quote of that direction reads, in a quote's order,
    /// and is refused as one is for the pool's state: a side switched
    /// off, a vault that is not the pool's or is frozen, a mint that does
    /// not move whole, a fee table with no row. A sale is answered both
    /// ways, though the program pins no output of one.
    fn spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        if q.amount == 0 {
            return Err(Refusal::Degenerate("zero amount"));
        }
        let buy = if q.input == self.quote.mint {
            true
        } else if q.input == self.base.mint {
            false
        } else {
            return Err(Refusal::NotThePool);
        };
        let read = self.worked.read(q.accounts);
        let switches = Self::switches_at(read)?;
        if switches.off(buy) {
            return Err(Refusal::Inactive(SWITCHED_OFF));
        }
        let (reserves, fees) = self.state(read, switches, q.clock.epoch)?;
        if buy {
            self.buyable(&reserves)?;
        }
        price::at_spot(&reserves, fees, buy, q.amount, q.mode == Mode::ExactIn)
    }

    /// **The pool at `key`, from what `accounts` hold of it**: what
    /// [`dad_venue::Venue::open`] opens, as its own type, for a caller that
    /// asks it what the contract does not.
    pub fn at(key: Address, accounts: &dyn Accounts) -> Result<PumpSwapPool, Refusal> {
        PumpSwapPool::open(key, None, accounts, None)
    }

    /// **The reserves a swap is priced on now**, from the pool's two
    /// vaults as the caller holds them: the base vault, the effective
    /// quote reserve (the quote vault and the pool's signed virtual
    /// reserve), what a sale can be paid out of (the quote vault less the
    /// fees it holds), and the quote vault itself. Not the vaults'
    /// balances: the effective reserve is above or below the quote
    /// vault's.
    pub fn tracked_reserves(&self, accounts: &dyn Accounts) -> Result<Reserves, Refusal> {
        self.reserves(accounts)
    }

    /// **The whole fee a swap is charged now, in basis points**: the
    /// liquidity providers', the protocol's and the creator's shares
    /// together, as the fee program picks them for the pool's reserves as
    /// they are. It is charged on the quote the pool moves, on top of what
    /// prices a buy and out of what a sale pays, each share rounded up on
    /// its own; it is the same whichever mint goes in and whatever the
    /// amount, so the answer is always `Some` for a mint of the pool.
    ///
    /// A refusal is the one a quote would give at `clock` for the pool's
    /// state: an account not held, an empty side, a mint that does not
    /// move.
    pub fn fee_bps(
        &self,
        input: &Address,
        accounts: &dyn Accounts,
        clock: &Clock,
    ) -> Result<Option<u64>, Refusal> {
        if *input != self.base.mint && *input != self.quote.mint {
            return Err(Refusal::NotThePool);
        }
        let read = self.worked.read(accounts);
        let (_, fees) = self.state(read, Self::switches_at(read)?, clock.epoch)?;
        Ok(Some(fees.total()))
    }

    /// What `req` derives from its wallets, and nothing of the pool's.
    fn wallets(&self, req: &LegReq, buy: bool) -> Option<Wallets> {
        let (gives, receives) = if buy {
            (&self.quote, &self.base)
        } else {
            (&self.base, &self.quote)
        };
        let (accumulator, bump) = program::user_volume_accumulator_with_bump(&req.trader)?;
        let accumulator_quote = if self.cashback {
            Some(pda::ata_with_bump(
                &accumulator,
                &self.quote.token_program,
                &self.quote.mint,
            )?)
        } else {
            None
        };
        Some(Wallets {
            source: pda::ata(&req.trader, &gives.token_program, &gives.mint)?,
            destination: pda::ata(&req.recipient, &receives.token_program, &receives.mint)?,
            accumulator,
            accumulator_beyond: beyond(bump),
            accumulator_quote: accumulator_quote.map(|(address, _)| address),
            accumulator_quote_beyond: accumulator_quote.map_or(0, |(_, bump)| beyond(bump)),
        })
    }
}

impl Pool for PumpSwapPool {
    fn info(&self) -> &'static Info {
        &INFO
    }

    /// Kernel 2: a buy spends its quote with the three shares of the fee on
    /// top and is priced one atom short; a sale pays the product less each
    /// share. The base vault, and the effective quote reserve (the quote
    /// vault and the pool's signed virtual reserve, offset 245, read as an
    /// `i64`); the fee the program charges the pool now. A fee tier the
    /// market cap crosses between the quote and the landing is not seen,
    /// nor a sale past what the quote vault can pay.
    fn jit(&self, input: &Address, accounts: &dyn Accounts, clock: &Clock) -> Option<JitReads> {
        let buy = match self.trade_of(input, 1, Mode::ExactIn).ok()? {
            Trade::BuyExactIn(_) => true,
            Trade::Sell(_) => false,
            Trade::BuyExactOut(_) => return None,
        };
        let read = self.worked.read(accounts);
        let (_, fees) = self
            .state(read, Self::switches_at(read).ok()?, clock.epoch)
            .ok()?;
        let rate = |b: u64| u16::try_from(b).ok();
        let rates = [rate(fees.lp)?, rate(fees.protocol)?, rate(fees.creator)?];
        let term = |account: Address, off: u16, signed: bool| JitRead {
            account,
            neg: false,
            off,
            signed,
        };
        let base = vec![term(self.base_vault, 64, false)];
        let mut quote = vec![term(self.quote_vault, 64, false)];
        // The program reads the virtual reserve where the account reaches
        // it: the caller's copy says, on a pool opened from its frames.
        let data_len = match self.layout {
            Layout::Opened { data_len, .. } => data_len,
            Layout::Read => match accounts.get(&self.key) {
                Held::Present(account) => account.data.len(),
                Held::NotHeld | Held::Absent => return None,
            },
        };
        if data_len >= 261 {
            quote.push(term(self.key, 245, true));
        }
        let (mode, input, output) = if buy {
            (dad_venue::CURVE_BUY, quote, base)
        } else {
            (dad_venue::CURVE_SELL, base, quote)
        };
        Some(JitReads {
            bins: None,
            fee_in_ppm: 0,
            fee_out_ppm: 0,
            input: Vec::new(),
            output: Vec::new(),
            cl: None,
            curve: Some(JitCurve {
                mode,
                rates,
                rate_ppm: 0,
                input,
                in_cap: Vec::new(),
                output,
                out_cap: Vec::new(),
            }),
        })
    }

    fn key(&self) -> Address {
        self.key
    }

    fn pair(&self) -> Pair {
        Pair {
            base: self.base,
            quote: self.quote,
        }
    }

    /// The program's `GlobalConfig`, which every quote and every leg
    /// reads; the pool's two vaults and the fee program's config; the base
    /// mint where its supply picks the fee tier; each mint that can come
    /// to stop or tax a transfer; then the `Rent` sysvar, for a leg. A leg
    /// also reads the trader's volume accumulator, which is the request's
    /// and not the pool's: not held, it is created first, never refused.
    /// A pool opened from its frames reads neither vault, and its leg
    /// reads the pool's account, for its lamports and its length.
    /// The trader's volume accumulator.
    fn trader_reads(&self, trader: &Address) -> Vec<Address> {
        program::user_volume_accumulator(trader)
            .into_iter()
            .collect()
    }

    fn reads(&self, _input: &Address, _walk: Walk, _accounts: &dyn Accounts) -> Vec<Address> {
        let mut keys = Vec::with_capacity(7);
        keys.push(GLOBAL_CONFIG);
        // A pool opened from its frames reads no vault, and its leg reads
        // its account, for its lamports and its length.
        match self.layout {
            Layout::Opened { .. } if self.stated.is_none() => {
                keys.extend([self.base_vault, self.quote_vault]);
            }
            Layout::Opened { .. } => {}
            Layout::Read => keys.push(self.key),
        }
        let tiered = self.reads_supply();
        if self.base_watched {
            keys.push(self.base.mint);
        }
        if self.quote_watched {
            keys.push(self.quote.mint);
        }
        keys.push(FEE_CONFIG);
        if tiered && !self.base_watched {
            keys.push(self.base.mint);
        }
        keys.push(RENT_SYSVAR);
        keys
    }

    /// The pool at the state its account has now, with the addresses that
    /// were derived for it and that the accounts still answer for
    /// ([`PumpSwapPool`]).
    fn reopen(&self, accounts: &dyn Accounts) -> Option<Result<Arc<dyn Pool>, Refusal>> {
        Some(
            PumpSwapPool::open(self.key, self.found_from, accounts, Some(self))
                .map(|pool| Arc::new(pool) as Arc<dyn Pool>),
        )
    }

    /// The config's switches, the reserves, what each mint a quote reads
    /// says, and the fees, which depend on the base mint's supply where a
    /// market cap picks them.
    fn work_out(&mut self, accounts: &dyn Accounts) {
        let work = |accounts: &dyn Accounts| {
            let (switches, reserves) = (Self::switches(accounts), self.reserves(accounts));
            Read {
                // A quote refused before its fees does not come to them.
                fees: match (&switches, &reserves) {
                    (Ok(switches), Ok(reserves)) => self.fees(accounts, reserves, *switches),
                    (Err(refusal), _) | (_, Err(refusal)) => Err(refusal.clone()),
                },
                switches,
                reserves,
                mints: (self.base_watched || self.quote_watched).then(|| {
                    let sides = self.watched_sides();
                    Box::new(sides.map(|(side, watched)| match watched {
                        true => Moves::of(accounts, side),
                        false => Moves::WHOLE,
                    }))
                }),
            }
        };
        self.worked = if self.reads_supply() {
            Worked::out_with_supply(accounts, work)
        } else {
            Worked::out(accounts, work)
        };
    }

    /// What its mints say, where a quote reads one.
    fn prepared_bytes(&self) -> u64 {
        let mints = self.worked.value().and_then(|read| read.mints.as_deref());
        mints.map_or(0, |mints| size_of_val(mints) as u64)
    }

    fn touch(&self, _base_in: bool, _amount: u64) -> u64 {
        let worked = self.worked.value().map_or(0, |worked| {
            u64::from(worked.switches.is_ok())
                ^ u64::from(worked.reserves.is_ok())
                ^ u64::from(worked.fees.is_ok())
                ^ u64::from(worked.mints.is_some())
        });
        worked
            ^ (self.virtual_quote as u64)
            ^ match self.creator_rate {
                CreatorRate::Known(bps) => bps,
                CreatorRate::Charged { creator_bps, .. } => creator_bps,
            }
            ^ u64::from(self.cashback)
            ^ u64::from(self.base.mint.as_array()[0])
            ^ u64::from(self.base.mint.as_array()[31])
            ^ u64::from(self.quote.mint.as_array()[0])
            ^ u64::from(self.quote.mint.as_array()[31])
    }

    fn quote(&self, q: &Query<'_>) -> Result<Quoted, Refusal> {
        self.priced(q).map(|priced| Quoted {
            amount: priced.amount,
            fee_amount: priced.fee,
            fee_mint: self.quote.mint,
            walk_steps: None,
        })
    }

    /// The atom a buy's net and fees may round away from its spend; of a
    /// buy with no answer, dust too.
    fn keeps_input(&self, q: &Query<'_>) -> Kept {
        if q.input != self.quote.mint || q.mode == Mode::ExactOut {
            return Kept::Nothing;
        }
        match self.priced(q) {
            Ok(priced) if priced.quote.saturating_add(priced.fee) >= q.amount => Kept::Nothing,
            _ => Kept::Dust,
        }
    }

    fn at_spot(&self, q: &Query<'_>) -> Result<u64, Refusal> {
        self.spot(q)
    }

    fn leg(&self, req: &LegReq, accounts: &dyn Accounts, _clock: &Clock) -> Result<Leg, Decline> {
        // A pool opened from its frames reads its account's lamports and
        // length off the caller's copy first.
        if matches!(self.layout, Layout::Read) {
            return self.laid_out(accounts)?.leg(req, accounts, _clock);
        }
        let buy = if req.input == self.quote.mint && req.output == self.base.mint {
            true
        } else if req.input == self.base.mint && req.output == self.quote.mint {
            false
        } else {
            return Err(Decline::Layout("the mints are not the pool's"));
        };
        // What the program cannot do, from the descriptor, before anything
        // is read.
        let pair = self.pair();
        if req.pays_another_wallet() && !INFO.pays_another_wallet(&pair, &req.input) {
            return Err(Decline::Recipient(
                "the swap pays only the wallet that signs",
            ));
        }
        if req.mode == Mode::ExactOut && !INFO.pins(&pair, &req.input) {
            return Err(Decline::ExactOutShape(
                "no instruction pins the output of a sale",
            ));
        }

        let global = accounts.owned(&GLOBAL_CONFIG, &PROGRAM)?;
        let global = GlobalConfig::decode(&global.data)
            .ok_or(Decline::Config("the GlobalConfig account does not read"))?;
        if global.disabled(buy) {
            return Err(Decline::Layout(SWITCHED_OFF));
        }
        let buyback = Recipient::current(
            self.buyback,
            global.buyback_recipient(&self.key),
            &self.quote,
        )?
        .ok_or(Decline::Config(
            "the GlobalConfig account lists no buyback recipient",
        ))?;
        let wallets = self
            .wallets(req, buy)
            .ok_or(Decline::Layout("an address of the swap cannot be derived"))?;
        // The account is the trader's accumulator only where the program
        // owns it: an address somebody sent lamports to is not one yet.
        let accumulator_is = match accounts.get(&wallets.accumulator) {
            Held::Present(account) if account.owner == PROGRAM => Accumulator::Exists,
            Held::Present(account) => Accumulator::Create {
                funded: account.lamports,
            },
            Held::Absent => Accumulator::Create { funded: 0 },
            Held::NotHeld => Accumulator::Unknown,
        };

        // The limit is the request's own. The program refuses a buy that
        // asks for no coin at all, and a buy asks one atom at least; it
        // takes a sale with a minimum of zero, and a sale carries it.
        let amounts = match (buy, req.mode) {
            (true, Mode::ExactIn) => Amounts::BuyExactIn {
                quote: req.amount_in,
                min_base: req.min_out().max(1),
            },
            (true, Mode::ExactOut) => Amounts::BuyExactOut {
                base: req.amount_out,
                max_quote: req.max_in(),
            },
            (false, _) => Amounts::Sell {
                base: req.amount_in,
                min_quote: req.min_out(),
            },
        };

        // The trader gives, the recipient receives.
        let (user_base, user_quote) = if buy {
            (wallets.destination, wallets.source)
        } else {
            (wallets.source, wallets.destination)
        };
        let named = trade::Accounts {
            pool: self.key,
            trader: req.trader,
            base_mint: self.base.mint,
            quote_mint: self.quote.mint,
            base_token_program: self.base.token_program,
            quote_token_program: self.quote.token_program,
            user_base,
            user_quote,
            pool_base: self.base_vault,
            pool_quote: self.quote_vault,
            user_volume_accumulator: wallets.accumulator,
            buyback_quote: buyback.quote_account,
        };

        // The token accounts the swap needs to exist, whoever owns them:
        // the program creates none of them for the second family, and the
        // ones it would create for the first it creates at the trader's
        // cost inside the swap.
        //
        // Not the wrapped-SOL accounts of the wallets `GlobalConfig` lists
        // (the buyback wallets and the protocol fee recipient): each of
        // them holds one on chain, and a pool quoted in wrapped SOL pays
        // them there. Asking for their creation would cost a transaction
        // a key (the wallet) and a creation's compute, declared at the
        // most it burns, for an account that is there. On any other quote
        // most of them hold none, and they are asked for.
        let needs = |address: Address, owner: Address, side: &Side| {
            trade::token_account(address, owner, side.mint, side.token_program)
        };
        let listed_hold_it =
            self.quote.mint == WRAPPED_SOL_MINT && self.quote.token_program == TOKEN_PROGRAM;
        let user_base_owner = if buy { req.recipient } else { req.trader };
        let user_quote_owner = if buy { req.trader } else { req.recipient };
        let mut token_accounts: Vec<TokenAccount> = Vec::with_capacity(6);
        token_accounts.extend([
            needs(user_base, user_base_owner, &self.base),
            needs(user_quote, user_quote_owner, &self.quote),
        ]);
        if !listed_hold_it {
            token_accounts.push(needs(buyback.quote_account, buyback.wallet, &self.quote));
        }
        // The addresses the program derives for the swap, each counted by
        // its tries beyond the first: the three of every swap, and the
        // first family's five more.
        let mut tries_beyond = u32::from(self.authority_beyond)
            + u32::from(buyback.beyond)
            + u32::from(wallets.accumulator_beyond);
        let swap = match &self.first_family {
            None => trade::second_family(&named, amounts),
            Some(side) => {
                let named_now = if self.mayhem {
                    global.reserved_fee_recipient()
                } else {
                    global.protocol_fee_recipient()
                };
                let protocol_fee = Recipient::current(side.protocol_fee, named_now, &self.quote)?
                    .ok_or(Decline::Config(
                    "the GlobalConfig account names no fee recipient",
                ))?;
                let more = FirstFamily {
                    protocol_fee_recipient: protocol_fee.wallet,
                    protocol_fee_recipient_quote: protocol_fee.quote_account,
                    creator_vault_authority: side.creator_vault.wallet,
                    creator_vault_quote: side.creator_vault.quote_account,
                    buyback_wallet: buyback.wallet,
                    accumulator_quote: wallets.accumulator_quote,
                    pool_v2: Some(side.pool_v2),
                };
                if !listed_hold_it {
                    token_accounts.push(needs(
                        protocol_fee.quote_account,
                        protocol_fee.wallet,
                        &self.quote,
                    ));
                }
                token_accounts.push(needs(
                    side.creator_vault.quote_account,
                    side.creator_vault.wallet,
                    &self.quote,
                ));
                if let Some(accumulator_quote) = wallets.accumulator_quote {
                    token_accounts.push(needs(accumulator_quote, wallets.accumulator, &self.quote));
                }
                tries_beyond += u32::from(protocol_fee.beyond)
                    + u32::from(side.creator_vault_beyond)
                    + u32::from(side.creator_vault.beyond)
                    + u32::from(side.pool_v2_beyond)
                    + u32::from(wallets.accumulator_quote_beyond);
                trade::first_family(&named, &more, amounts)
            }
        };

        // What the leg's instructions take as rent, at most: the
        // accumulator, and what the pool's account lacks to be extended.
        // Both are the payer's. The program takes them from the trader's
        // lamports inside the swap, which is the payer's own where the
        // trader pays. Where another wallet pays, the payer pays each
        // ahead of the swap and the swap finds nothing to take: the
        // program's own creation of the accumulator, which the payer
        // funds, and a transfer to the pool of what its account lacks.
        let sponsored = req.payer != req.trader;
        // The rate of the caller's `Rent` sysvar, read once. A sysvar
        // that gives no rate gives no leg; one the caller does not hold
        // gives no number to send a pool, and its address instead.
        let held = match accounts.get(&RENT_SYSVAR) {
            Held::Present(sysvar) => Ok(Self::rate_held(&sysvar.data)?),
            Held::NotHeld => Err(Decline::NotHeld(RENT_SYSVAR)),
            Held::Absent => Err(Decline::Absent(RENT_SYSVAR)),
        };
        // Budgeted at that rate, or at the ceiling where the caller does
        // not hold the sysvar.
        let rate = held
            .as_ref()
            .map_or(rent::LAMPORTS_PER_BYTE_CEILING, |rate| *rate);
        let accumulator_rent = rent::exempt(ACCUMULATOR_LEN, rate);
        let (own_units, quote_transfers) = match (&self.first_family, amounts) {
            (None, Amounts::BuyExactIn { .. }) => (
                SECOND_FAMILY_BUY_EXACT_IN_COMPUTE_UNITS,
                SECOND_FAMILY_QUOTE_TRANSFERS,
            ),
            (None, Amounts::BuyExactOut { .. }) => (
                SECOND_FAMILY_BUY_COMPUTE_UNITS,
                SECOND_FAMILY_QUOTE_TRANSFERS,
            ),
            (None, Amounts::Sell { .. }) => (
                SECOND_FAMILY_SELL_COMPUTE_UNITS,
                SECOND_FAMILY_QUOTE_TRANSFERS,
            ),
            (Some(_), Amounts::BuyExactIn { .. }) => (
                FIRST_FAMILY_BUY_EXACT_IN_COMPUTE_UNITS,
                FIRST_FAMILY_QUOTE_TRANSFERS,
            ),
            (Some(_), Amounts::BuyExactOut { .. }) => {
                (FIRST_FAMILY_BUY_COMPUTE_UNITS, FIRST_FAMILY_QUOTE_TRANSFERS)
            }
            (Some(_), Amounts::Sell { .. }) => (
                FIRST_FAMILY_SELL_COMPUTE_UNITS,
                FIRST_FAMILY_QUOTE_TRANSFERS,
            ),
        };
        // The swap: the program's own units and its look through the
        // quote's mint, the base moved once and the quote as many times
        // as the family moves it, each at what its token program burns
        // for the mint, and the tries of the addresses the program
        // derives. A pool of an earlier layout is declared by what the
        // pool it was opened from lacks, whoever pays: where another
        // wallet sends it that ahead of the swap, the leg declares the
        // transfer besides.
        let data_len = self.lamports_and_len().1;
        let extension_units = if data_len >= PoolState::LEN {
            0
        } else {
            let extending = if data_len < EXTENSION_FROM_THE_FLAGS_LEN {
                EXTENSION_COMPUTE_UNITS
            } else {
                EXTENSION_FROM_THE_FLAGS_COMPUTE_UNITS
            };
            if self.extension_at(rate) == 0 {
                extending
            } else {
                extending + EXTENSION_RENT_COMPUTE_UNITS
            }
        };
        // A mayhem coin's swap moves the quote once less.
        let (own_units, quote_transfers) = if self.mayhem {
            (
                own_units.saturating_sub(MAYHEM_LESS_COMPUTE_UNITS),
                quote_transfers.saturating_sub(1),
            )
        } else {
            (own_units, quote_transfers)
        };
        // The transfers from and to the wallets' accounts, the trader's
        // and the recipient's, each declared at what such an account
        // costs at its costliest besides: a buy moves the base to the
        // recipient and every transfer of the quote from the trader, a
        // sale the base from the trader and the quote once to the
        // recipient; the last transfer from the trader's account clearing
        // its delegate, once. And what the program reads more of the two.
        let units = match self.units {
            Some(units) => units,
            None => self.units_now(accounts)?,
        };
        let wallets_units = if buy {
            units
                .base_to_a_wallet
                .saturating_add(quote_transfers.saturating_mul(units.quote_from_a_wallet))
                .saturating_add(compute::cleared_units(&self.quote.token_program))
        } else {
            units
                .base_from_a_wallet
                .saturating_add(units.quote_to_a_wallet)
                .saturating_add(compute::cleared_units(&self.base.token_program))
        }
        .saturating_add(2 * compute::OWN_READ_UNITS);
        let swap_units = own_units
            .saturating_add(extension_units)
            .saturating_add(units.quote_look)
            .saturating_add(units.base_transfer)
            .saturating_add(quote_transfers.saturating_mul(units.quote_transfer))
            .saturating_add(wallets_units)
            .saturating_add(COMPUTE_UNITS_A_TRY * tries_beyond);
        // The swap and the creation of the accumulator, which derives the
        // accumulator's address once more: where nothing is at the
        // address, and where lamports are or the caller does not hold it.
        let with_creation = |funded: bool| {
            let creation = if funded {
                ACCUMULATOR_CREATION_FUNDED_COMPUTE_UNITS
            } else {
                ACCUMULATOR_CREATION_COMPUTE_UNITS
            };
            swap_units
                .saturating_add(creation)
                .saturating_add(COMPUTE_UNITS_A_TRY * u32::from(wallets.accumulator_beyond))
        };
        let create =
            || trade::init_user_volume_accumulator(&req.payer, &req.trader, &wallets.accumulator);
        let (mut before, accumulator_cost, mut compute_units) = match accumulator_is {
            Accumulator::Exists => (Vec::new(), 0, swap_units),
            // Created first, at the top level, by the payer.
            Accumulator::Create { funded } => (
                vec![create()],
                accumulator_rent.saturating_sub(funded),
                with_creation(funded > 0),
            ),
            // Not known: created first all the same, by the payer, which
            // creates nothing where the account is there. Its rent is
            // declared ahead, and taken only where the account is
            // missing; its compute at the most a creation burns. Never
            // left to the swap: rent the swap may take lowers a floor in
            // the payer's lamports, and where the account is there that
            // is room anyone who moves the price can take.
            Accumulator::Unknown => (vec![create()], accumulator_rent, with_creation(true)),
        };
        // What of it is paid ahead, in `before`: the accumulator where it
        // is created there, and the pool's extension where another wallet
        // pays. The rest the swap takes.
        let mut rent_ahead = if before.is_empty() {
            0
        } else {
            accumulator_cost
        };
        // What is sent is a number, never a ceiling: a lamport too many
        // would stay on the pool.
        let extension = if sponsored {
            let lacking = self.extension_lacking(held)?;
            if lacking > 0 {
                before.insert(0, trade::pay_the_pools_rent(&req.payer, &self.key, lacking));
                compute_units += RENT_TRANSFER_COMPUTE_UNITS;
            }
            rent_ahead += lacking;
            lacking
        } else {
            self.extension_at(rate)
        };

        let (gives, receives) = if buy {
            (&self.quote, &self.base)
        } else {
            (&self.base, &self.quote)
        };
        Ok(Leg {
            swap,
            // A pinned output goes verbatim: its first amount is the base
            // wanted.
            amount_in_at: match req.mode {
                Mode::ExactIn => Some(trade::FIRST_AMOUNT_AT),
                Mode::ExactOut => None,
            },
            amount_in_mask: None,
            source: wallets.source,
            destination: wallets.destination,
            input_token_program: gives.token_program,
            output_token_program: receives.token_program,
            before,
            token_accounts,
            payer_rent: extension.saturating_add(accumulator_cost),
            rent_ahead,
            compute_units,
        })
    }
}
